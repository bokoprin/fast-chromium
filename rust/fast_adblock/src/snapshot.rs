/// Zero-copy POSIX `mmap(MAP_SHARED, PROT_READ)` binary snapshot format (`filters.bin`).
/// Allows all Chromium Renderer processes + Browser process to share the exact same
/// physical RAM pages for the compiled pure-domain Bloom filter and flat hash table,
/// cutting startup filter load time down to <0.1ms for pure-domain tables.
use std::fs::File;
use std::io::{self, Write};
use std::path::Path;
use std::ptr;
use std::slice;

#[cfg(unix)]
use std::os::unix::io::AsRawFd;

const MAGIC: &[u8; 8] = b"FADB0004";
const BLOOM_WORDS: usize = 2048; // 16 KiB
const HEADER_SIZE: usize = 64;   // 64-byte cache-line aligned header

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

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MmapDomainSlot {
    pub fxhash: u64,
    pub fnv32: u32,
    pub _pad: u32,
}

pub struct MmapSnapshot {
    ptr: *const u8,
    len: usize,
    pure_slot_count: usize,
    pure_mask: usize,
    pub total_rule_count: u64,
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
    }
}

impl MmapSnapshot {
    pub fn write_to_file(
        path: &Path,
        bloom_words: &[u64; BLOOM_WORDS],
        pure_slots: &[(u64, u32)],
        total_rule_count: u64,
        extra_rules_text: &str,
    ) -> io::Result<()> {
        let mut f = File::create(path)?;
        let slot_count = pure_slots.len() as u64;
        let extra_bytes = extra_rules_text.as_bytes();
        let extra_offset = (HEADER_SIZE + BLOOM_WORDS * 8 + pure_slots.len() * 16) as u64;

        let mut header = [0u8; HEADER_SIZE];
        header[0..8].copy_from_slice(MAGIC);
        header[8..16].copy_from_slice(&slot_count.to_le_bytes());
        header[16..24].copy_from_slice(&total_rule_count.to_le_bytes());
        header[24..32].copy_from_slice(&extra_offset.to_le_bytes());
        header[32..40].copy_from_slice(&(extra_bytes.len() as u64).to_le_bytes());
        f.write_all(&header)?;

        let bloom_bytes = unsafe {
            slice::from_raw_parts(bloom_words.as_ptr() as *const u8, BLOOM_WORDS * 8)
        };
        f.write_all(bloom_bytes)?;

        for &(h, fp) in pure_slots {
            let slot = MmapDomainSlot {
                fxhash: h,
                fnv32: fp,
                _pad: 0,
            };
            let sb = unsafe { slice::from_raw_parts(&slot as *const _ as *const u8, 16) };
            f.write_all(sb)?;
        }

        f.write_all(extra_bytes)?;
        f.flush()?;
        Ok(())
    }

    #[cfg(unix)]
    pub fn open_mmap(path: &str) -> io::Result<Self> {
        let file = File::open(path)?;
        let len = file.metadata()?.len() as usize;
        if len < HEADER_SIZE + BLOOM_WORDS * 8 {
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

            let base = mapped as *const u8;
            let hdr = slice::from_raw_parts(base, HEADER_SIZE);
            if &hdr[0..8] != MAGIC {
                munmap(mapped, len);
                return Err(io::Error::new(io::ErrorKind::InvalidData, "bad magic"));
            }

            let pure_slot_count = u64::from_le_bytes(hdr[8..16].try_into().unwrap()) as usize;
            let total_rule_count = u64::from_le_bytes(hdr[16..24].try_into().unwrap());
            let extra_text_offset = u64::from_le_bytes(hdr[24..32].try_into().unwrap()) as usize;
            let extra_text_len = u64::from_le_bytes(hdr[32..40].try_into().unwrap()) as usize;

            let expected_end = extra_text_offset.saturating_add(extra_text_len);
            if expected_end > len || (pure_slot_count > 0 && !pure_slot_count.is_power_of_two()) {
                munmap(mapped, len);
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
                extra_text_offset,
                extra_text_len,
            })
        }
    }

    #[inline(always)]
    pub fn might_contain_pure_domain(&self, h: u64) -> bool {
        if self.pure_slot_count == 0 {
            return false;
        }
        unsafe {
            let bloom = self.ptr.add(HEADER_SIZE) as *const u64;
            let word_idx = (h as usize) & 2047;
            let b1 = ((h >> 11) as u32) & 63;
            let b2 = ((h >> 17) as u32) & 63;
            let b3 = ((h >> 23) as u32) & 63;
            let mask = (1u64 << b1) | (1u64 << b2) | (1u64 << b3);
            (*bloom.add(word_idx) & mask) == mask
        }
    }

    #[inline(always)]
    pub fn contains_pure_domain_exact(&self, mut h: u64, fp: u32) -> bool {
        unsafe {
            if h == 0 {
                h = 1;
            }
            let slots = self.ptr.add(HEADER_SIZE + BLOOM_WORDS * 8) as *const MmapDomainSlot;
            let mut idx = (h as usize) & self.pure_mask;
            loop {
                let s = *slots.add(idx);
                if s.fxhash == 0 {
                    return false;
                }
                if s.fxhash == h && s.fnv32 == fp {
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
