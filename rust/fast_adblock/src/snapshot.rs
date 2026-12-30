/// Zero-copy POSIX `mmap(MAP_SHARED, PROT_READ)` binary snapshot format (`filters.bin`).
/// Allows all Chromium Renderer processes + Browser process to share the exact same
/// physical RAM pages for the compiled pure-domain Bloom filter, flat hash table,
/// and secondary rule Bloom filters — enabling <0.05ms cold startup with lazy extra parsing.
use std::fs::File;
use std::io::{self, Write};
use std::path::Path;
use std::ptr;
use std::slice;

#[cfg(unix)]
use std::os::unix::io::AsRawFd;

#[cfg(windows)]
use std::os::windows::io::AsRawHandle;

const MAGIC: &[u8; 8] = b"FADB0007";
pub const PURE_BLOOM_WORDS: usize = 4096; // 32 KiB
pub const PATH_BLOOM_WORDS: usize = 2048; // 16 KiB
pub const SMALL_BLOOM_WORDS: usize = 512; // 4 KiB
const HEADER_SIZE: usize = 64;            // 64-byte cache-line aligned header

const PURE_BLOOM_OFF: usize = HEADER_SIZE;
const PATH_BLOOM_OFF: usize = PURE_BLOOM_OFF + PURE_BLOOM_WORDS * 8;
const DOMAIN_BLOOM_OFF: usize = PATH_BLOOM_OFF + PATH_BLOOM_WORDS * 8;
const ANY_BLOOM_OFF: usize = DOMAIN_BLOOM_OFF + SMALL_BLOOM_WORDS * 8;
const SLOTS_OFF: usize = ANY_BLOOM_OFF + SMALL_BLOOM_WORDS * 8;

pub const FLAG_HAS_DOMAIN_RULES: u64 = 1 << 0;
pub const FLAG_HAS_PATH_TOKENS: u64 = 1 << 1;
pub const FLAG_HAS_ANY_TOKENS: u64 = 1 << 2;
pub const FLAG_HAS_FALLBACK: u64 = 1 << 3;
pub const FLAG_HAS_EXCEPTIONS: u64 = 1 << 4;
pub const FLAG_HAS_COSMETICS: u64 = 1 << 5;

#[cfg(unix)]
extern "C" {
    fn mmap(
        addr: *mut std::ffi::c_void,
        length: usize,
        prot: std::os::raw::c_int,
        flags: std::os::raw::c_int,
        fd: std::os::raw::c_int,
        offset: isize,
    ) -> *mut std::ffi::c_void;
    fn munmap(addr: *mut std::ffi::c_void, length: usize) -> std::os::raw::c_int;
}

#[cfg(unix)]
const PROT_READ: std::os::raw::c_int = 1;
#[cfg(unix)]
const MAP_SHARED: std::os::raw::c_int = 1;

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn CreateFileMappingW(
        hFile: *mut std::ffi::c_void,
        lpFileMappingAttributes: *mut std::ffi::c_void,
        flProtect: u32,
        dwMaximumSizeHigh: u32,
        dwMaximumSizeLow: u32,
        lpName: *const u16,
    ) -> *mut std::ffi::c_void;
    fn MapViewOfFile(
        hFileMappingObject: *mut std::ffi::c_void,
        dwDesiredAccess: u32,
        dwFileOffsetHigh: u32,
        dwFileOffsetLow: u32,
        dwNumberOfBytesToMap: usize,
    ) -> *mut std::ffi::c_void;
    fn UnmapViewOfFile(lpBaseAddress: *const std::ffi::c_void) -> i32;
    fn CloseHandle(hObject: *mut std::ffi::c_void) -> i32;
}

#[cfg(windows)]
const PAGE_READONLY: u32 = 0x02;
#[cfg(windows)]
const FILE_MAP_READ: u32 = 0x0004;

pub struct MmapSnapshot {
    ptr: *const u8,
    len: usize,
    pure_slot_count: usize,
    pure_mask: usize,
    pub total_rule_count: u64,
    pub extra_flags: u64,
    extra_text_offset: usize,
    extra_text_len: usize,
}

unsafe impl Send for MmapSnapshot {}
unsafe impl Sync for MmapSnapshot {}

impl Drop for MmapSnapshot {
    fn drop(&mut self) {
        #[cfg(unix)]
        if !self.ptr.is_null() && self.len > 0 {
            unsafe {
                munmap(self.ptr as *mut std::ffi::c_void, self.len);
            }
        }
        #[cfg(windows)]
        if !self.ptr.is_null() && self.len > 0 {
            unsafe {
                UnmapViewOfFile(self.ptr as *const std::ffi::c_void);
            }
        }
    }
}

impl MmapSnapshot {
    #[allow(clippy::too_many_arguments)]
    pub fn write_to_file(
        path: &Path,
        pure_bloom: &[u64; PURE_BLOOM_WORDS],
        path_bloom: &[u64; PATH_BLOOM_WORDS],
        domain_bloom: &[u64; SMALL_BLOOM_WORDS],
        any_bloom: &[u64; SMALL_BLOOM_WORDS],
        pure_slots: &[u64],
        total_rule_count: u64,
        extra_flags: u64,
        extra_rules_text: &str,
    ) -> io::Result<()> {
        let mut f = File::create(path)?;
        let slot_count = pure_slots.len() as u64;
        let extra_bytes = extra_rules_text.as_bytes();
        let extra_offset = (SLOTS_OFF + pure_slots.len() * 8) as u64;

        let mut header = [0u8; HEADER_SIZE];
        header[0..8].copy_from_slice(MAGIC);
        header[8..16].copy_from_slice(&slot_count.to_le_bytes());
        header[16..24].copy_from_slice(&total_rule_count.to_le_bytes());
        header[24..32].copy_from_slice(&extra_offset.to_le_bytes());
        header[32..40].copy_from_slice(&(extra_bytes.len() as u64).to_le_bytes());
        header[40..48].copy_from_slice(&extra_flags.to_le_bytes());
        f.write_all(&header)?;

        unsafe {
            f.write_all(slice::from_raw_parts(
                pure_bloom.as_ptr() as *const u8,
                PURE_BLOOM_WORDS * 8,
            ))?;
            f.write_all(slice::from_raw_parts(
                path_bloom.as_ptr() as *const u8,
                PATH_BLOOM_WORDS * 8,
            ))?;
            f.write_all(slice::from_raw_parts(
                domain_bloom.as_ptr() as *const u8,
                SMALL_BLOOM_WORDS * 8,
            ))?;
            f.write_all(slice::from_raw_parts(
                any_bloom.as_ptr() as *const u8,
                SMALL_BLOOM_WORDS * 8,
            ))?;
            f.write_all(slice::from_raw_parts(
                pure_slots.as_ptr() as *const u8,
                pure_slots.len() * 8,
            ))?;
        }

        f.write_all(extra_bytes)?;
        f.flush()?;
        Ok(())
    }

    #[cfg(any(unix, windows))]
    unsafe fn from_mapped_ptr(base: *const u8, len: usize) -> io::Result<Self> {
        let hdr = slice::from_raw_parts(base, HEADER_SIZE);
        if &hdr[0..8] != MAGIC {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "bad magic"));
        }

        let pure_slot_count = u64::from_le_bytes(hdr[8..16].try_into().unwrap()) as usize;
        let total_rule_count = u64::from_le_bytes(hdr[16..24].try_into().unwrap());
        let extra_text_offset = u64::from_le_bytes(hdr[24..32].try_into().unwrap()) as usize;
        let extra_text_len = u64::from_le_bytes(hdr[32..40].try_into().unwrap()) as usize;
        let extra_flags = u64::from_le_bytes(hdr[40..48].try_into().unwrap());

        let expected_end = extra_text_offset.saturating_add(extra_text_len);
        if expected_end > len || (pure_slot_count > 0 && !pure_slot_count.is_power_of_two()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "corrupt snapshot header",
            ));
        }

        Ok(Self {
            ptr: base,
            len,
            pure_slot_count,
            pure_mask: pure_slot_count.saturating_sub(1),
            total_rule_count,
            extra_flags,
            extra_text_offset,
            extra_text_len,
        })
    }

    #[cfg(unix)]
    pub fn open_mmap(path: &str) -> io::Result<Self> {
        let file = File::open(path)?;
        let len = file.metadata()?.len() as usize;
        if len < SLOTS_OFF {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "snapshot file too small",
            ));
        }

        unsafe {
            let mapped = mmap(ptr::null_mut(), len, PROT_READ, MAP_SHARED, file.as_raw_fd(), 0);
            drop(file);
            if mapped == (!0usize as *mut std::ffi::c_void) {
                return Err(io::Error::last_os_error());
            }

            match Self::from_mapped_ptr(mapped as *const u8, len) {
                Ok(snap) => Ok(snap),
                Err(err) => {
                    munmap(mapped, len);
                    Err(err)
                }
            }
        }
    }

    #[cfg(windows)]
    pub fn open_mmap(path: &str) -> io::Result<Self> {
        let file = File::open(path)?;
        let len = file.metadata()?.len() as usize;
        if len < SLOTS_OFF {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "snapshot file too small",
            ));
        }

        unsafe {
            let mapping = CreateFileMappingW(
                file.as_raw_handle() as *mut std::ffi::c_void,
                ptr::null_mut(),
                PAGE_READONLY,
                0,
                0,
                ptr::null(),
            );
            if mapping.is_null() {
                return Err(io::Error::last_os_error());
            }

            let mapped = MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, len);
            CloseHandle(mapping);
            drop(file);
            if mapped.is_null() {
                return Err(io::Error::last_os_error());
            }

            match Self::from_mapped_ptr(mapped as *const u8, len) {
                Ok(snap) => Ok(snap),
                Err(err) => {
                    UnmapViewOfFile(mapped as *const std::ffi::c_void);
                    Err(err)
                }
            }
        }
    }

    #[inline(always)]
    pub fn has_domain_rules(&self) -> bool {
        (self.extra_flags & FLAG_HAS_DOMAIN_RULES) != 0
    }
    #[inline(always)]
    pub fn has_path_tokens(&self) -> bool {
        (self.extra_flags & FLAG_HAS_PATH_TOKENS) != 0
    }
    #[inline(always)]
    pub fn has_any_tokens(&self) -> bool {
        (self.extra_flags & FLAG_HAS_ANY_TOKENS) != 0
    }
    #[inline(always)]
    pub fn has_fallback(&self) -> bool {
        (self.extra_flags & FLAG_HAS_FALLBACK) != 0
    }
    #[inline(always)]
    pub fn has_exceptions(&self) -> bool {
        (self.extra_flags & FLAG_HAS_EXCEPTIONS) != 0
    }
    #[inline(always)]
    pub fn has_cosmetics(&self) -> bool {
        (self.extra_flags & FLAG_HAS_COSMETICS) != 0
    }

    #[inline(always)]
    pub fn might_contain_pure_domain(&self, h: u64) -> bool {
        if self.pure_slot_count == 0 {
            return false;
        }
        unsafe {
            let bloom = self.ptr.add(PURE_BLOOM_OFF) as *const u64;
            let word_idx = (h as usize) & 4095;
            let b1 = ((h >> 12) as u32) & 63;
            let b2 = ((h >> 18) as u32) & 63;
            let b3 = ((h >> 24) as u32) & 63;
            let mask = (1u64 << b1) | (1u64 << b2) | (1u64 << b3);
            (*bloom.add(word_idx) & mask) == mask
        }
    }

    #[inline(always)]
    pub fn might_contain_path_token(&self, h: u64) -> bool {
        unsafe {
            let bloom = self.ptr.add(PATH_BLOOM_OFF) as *const u64;
            let word_idx = (h as usize) & 2047;
            let b1 = ((h >> 11) as u32) & 63;
            let b2 = ((h >> 17) as u32) & 63;
            let b3 = ((h >> 23) as u32) & 63;
            let mask = (1u64 << b1) | (1u64 << b2) | (1u64 << b3);
            (*bloom.add(word_idx) & mask) == mask
        }
    }

    #[inline(always)]
    pub fn might_contain_domain_rule(&self, h: u64) -> bool {
        unsafe {
            let bloom = self.ptr.add(DOMAIN_BLOOM_OFF) as *const u64;
            let word_idx = (h as usize) & 511;
            let b1 = ((h >> 9) as u32) & 63;
            let b2 = ((h >> 15) as u32) & 63;
            let b3 = ((h >> 21) as u32) & 63;
            let mask = (1u64 << b1) | (1u64 << b2) | (1u64 << b3);
            (*bloom.add(word_idx) & mask) == mask
        }
    }

    #[inline(always)]
    pub fn might_contain_any_token(&self, h: u64) -> bool {
        unsafe {
            let bloom = self.ptr.add(ANY_BLOOM_OFF) as *const u64;
            let word_idx = (h as usize) & 511;
            let b1 = ((h >> 9) as u32) & 63;
            let b2 = ((h >> 15) as u32) & 63;
            let b3 = ((h >> 21) as u32) & 63;
            let mask = (1u64 << b1) | (1u64 << b2) | (1u64 << b3);
            (*bloom.add(word_idx) & mask) == mask
        }
    }

    #[inline(always)]
    pub fn contains_pure_domain_exact(&self, mut h: u64) -> bool {
        unsafe {
            if h == 0 {
                h = 1;
            }
            let slots = self.ptr.add(SLOTS_OFF) as *const u64;
            let mut idx = (h as usize) & self.pure_mask;
            loop {
                let s = *slots.add(idx);
                if s == 0 {
                    return false;
                }
                if s == h {
                    return true;
                }
                idx = (idx + 1) & self.pure_mask;
            }
        }
    }

    pub fn extra_rules_str(&self) -> &str {
        if self.extra_text_len == 0 {
            return "";
        }
        unsafe {
            let bytes =
                slice::from_raw_parts(self.ptr.add(self.extra_text_offset), self.extra_text_len);
            std::str::from_utf8(bytes).unwrap_or("")
        }
    }
}
