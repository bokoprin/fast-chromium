#![windows_subsystem = "windows"]

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{exit, Command};

#[cfg(windows)]
use std::fs::File;
#[cfg(windows)]
use std::os::windows::io::AsRawHandle;
#[cfg(windows)]
use std::ptr;

#[cfg(windows)]
#[repr(C)]
struct Win32MemoryRangeEntry {
    virtual_address: *mut std::ffi::c_void,
    number_of_bytes: usize,
}

#[cfg(windows)]
#[repr(C)]
#[derive(Default)]
struct IoCounters {
    read_operation_count: u64,
    write_operation_count: u64,
    other_operation_count: u64,
    read_transfer_count: u64,
    write_transfer_count: u64,
    other_transfer_count: u64,
}

#[cfg(windows)]
#[repr(C)]
#[derive(Default)]
struct JobObjectBasicLimitInformation {
    per_process_user_time_limit: i64,
    per_job_user_time_limit: i64,
    limit_flags: u32,
    minimum_working_set_size: usize,
    maximum_working_set_size: usize,
    active_process_limit: u32,
    affinity: usize,
    priority_class: u32,
    scheduling_class: u32,
}

#[cfg(windows)]
#[repr(C)]
#[derive(Default)]
struct JobObjectExtendedLimitInformation {
    basic_limit_information: JobObjectBasicLimitInformation,
    io_info: IoCounters,
    process_memory_limit: usize,
    job_memory_limit: usize,
    peak_process_memory_used: usize,
    peak_job_memory_used: usize,
}

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn GetCurrentProcess() -> *mut std::ffi::c_void;
    fn GetProcessAffinityMask(
        hProcess: *mut std::ffi::c_void,
        lpProcessAffinityMask: *mut usize,
        lpSystemAffinityMask: *mut usize,
    ) -> i32;
    fn SetProcessAffinityMask(hProcess: *mut std::ffi::c_void, dwProcessAffinityMask: usize) -> i32;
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
    fn PrefetchVirtualMemory(
        hProcess: *mut std::ffi::c_void,
        NumberOfEntries: usize,
        VirtualAddresses: *const Win32MemoryRangeEntry,
        Flags: u32,
    ) -> i32;
    fn CreateJobObjectW(
        lpJobAttributes: *mut std::ffi::c_void,
        lpName: *const u16,
    ) -> *mut std::ffi::c_void;
    fn SetInformationJobObject(
        hJob: *mut std::ffi::c_void,
        JobObjectInformationClass: u32,
        lpJobObjectInformation: *const std::ffi::c_void,
        cbJobObjectInformationLength: u32,
    ) -> i32;
    fn AssignProcessToJobObject(
        hJob: *mut std::ffi::c_void,
        hProcess: *mut std::ffi::c_void,
    ) -> i32;
    fn CloseHandle(hObject: *mut std::ffi::c_void) -> i32;
}

#[cfg(windows)]
#[link(name = "user32")]
extern "system" {
    fn MessageBoxW(
        hWnd: *mut std::ffi::c_void,
        lpText: *const u16,
        lpCaption: *const u16,
        uType: u32,
    ) -> i32;
}

#[cfg(windows)]
const MB_OK: u32 = 0x0000_0000;
#[cfg(windows)]
const MB_ICONERROR: u32 = 0x0000_0010;
#[cfg(windows)]
const PAGE_READONLY: u32 = 0x02;
#[cfg(windows)]
const FILE_MAP_READ: u32 = 0x0004;
#[cfg(windows)]
const JOB_OBJECT_LIMIT_AFFINITY: u32 = 0x0000_0010;
#[cfg(windows)]
const JOB_OBJECT_LIMIT_BREAKAWAY_OK: u32 = 0x0000_0800;
#[cfg(windows)]
const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS: u32 = 9;

#[derive(Default)]
struct IniConfig {
    chrome_bin: Option<PathBuf>,
    ram_cache_dir: Option<PathBuf>,
    default_mode: Option<String>,
    affinity_mask: Option<usize>,
}

fn show_error(message: &str) {
    #[cfg(windows)]
    unsafe {
        let mut text: Vec<u16> = message.encode_utf16().collect();
        text.push(0);
        let mut caption: Vec<u16> = "Fast-Chromium".encode_utf16().collect();
        caption.push(0);
        MessageBoxW(
            ptr::null_mut(),
            text.as_ptr(),
            caption.as_ptr(),
            MB_OK | MB_ICONERROR,
        );
    }
    #[cfg(not(windows))]
    {
        eprintln!("[Fast-Chromium] {message}");
    }
}

fn config_root() -> Option<PathBuf> {
    if let Ok(local) = env::var("LOCALAPPDATA") {
        if !local.is_empty() {
            return Some(PathBuf::from(local).join("fast-chromium"));
        }
    }
    if let Ok(home) = env::var("USERPROFILE") {
        if !home.is_empty() {
            return Some(PathBuf::from(home).join(".config").join("fast-chromium"));
        }
    }
    None
}

fn seed_allow_js(exe_dir: &Path, cfg_root: &Path) {
    let dst = cfg_root.join("allow_js.txt");
    if dst.exists() {
        return;
    }
    let candidates = [
        exe_dir.join("allow_js.txt"),
        exe_dir.join("config").join("allow_js.txt"),
        exe_dir.join("..").join("config").join("allow_js.txt"),
        exe_dir
            .join("..")
            .join("..")
            .join("..")
            .join("config")
            .join("allow_js.txt"),
    ];
    for src in candidates {
        if src.is_file() {
            let _ = fs::copy(&src, &dst);
            break;
        }
    }
}

fn read_ini_config(ini_path: &Path) -> IniConfig {
    let mut cfg = IniConfig::default();
    let Ok(content) = fs::read_to_string(ini_path) else {
        return cfg;
    };
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
            continue;
        }
        let Some((key, raw_val)) = trimmed.split_once('=') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let val = raw_val.trim().trim_matches('"');
        if val.is_empty() {
            continue;
        }
        match key.as_str() {
            "chrome_bin" => cfg.chrome_bin = Some(PathBuf::from(val)),
            "ram_cache_dir" => cfg.ram_cache_dir = Some(PathBuf::from(val)),
            "default_mode" => cfg.default_mode = Some(val.to_ascii_lowercase()),
            "affinity_mask" => cfg.affinity_mask = parse_affinity_mask(val),
            _ => {}
        }
    }
    cfg
}

fn find_chrome_bin(
    explicit: Option<PathBuf>,
    exe_dir: &Path,
    ini_cfg: &IniConfig,
) -> Option<PathBuf> {
    if let Some(p) = explicit {
        if p.is_file() {
            return Some(p);
        }
        return None;
    }
    if let Ok(val) = env::var("FAST_CHROMIUM_BIN") {
        let p = PathBuf::from(val);
        if p.is_file() {
            return Some(p);
        }
    }
    let sibling = exe_dir.join("chrome.exe");
    if sibling.is_file() {
        return Some(sibling);
    }
    if let Some(ref p) = ini_cfg.chrome_bin {
        if p.is_file() {
            return Some(p.clone());
        }
    }
    None
}

fn find_chrome_dll(chrome_bin: &Path) -> Option<PathBuf> {
    let dir = chrome_bin.parent()?;
    let direct = dir.join("chrome.dll");
    if direct.is_file() {
        return Some(direct);
    }
    let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let p = entry.path().join("chrome.dll");
            if p.is_file() {
                let mtime = p
                    .metadata()
                    .and_then(|m| m.modified())
                    .unwrap_or(std::time::UNIX_EPOCH);
                if best.as_ref().map_or(true, |(t, _)| mtime > *t) {
                    best = Some((mtime, p));
                }
            }
        }
    }
    best.map(|(_, p)| p)
}

#[cfg(windows)]
fn prefetch_file_into_os_cache(path: &Path) {
    const MAX_PREFETCH_BYTES: usize = 1024 * 1024 * 1024;
    let Ok(file) = File::open(path) else {
        return;
    };
    let Ok(meta) = file.metadata() else {
        return;
    };
    let Ok(len) = usize::try_from(meta.len()) else {
        return;
    };
    if len == 0 || len > MAX_PREFETCH_BYTES {
        return;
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
            return;
        }
        let mapped = MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, len);
        CloseHandle(mapping);
        drop(file);
        if mapped.is_null() {
            return;
        }
        let entry = Win32MemoryRangeEntry {
            virtual_address: mapped,
            number_of_bytes: len,
        };
        let _ = PrefetchVirtualMemory(GetCurrentProcess(), 1, &entry, 0);
        UnmapViewOfFile(mapped as *const std::ffi::c_void);
    }
}

#[cfg(not(windows))]
fn prefetch_file_into_os_cache(_path: &Path) {}

fn prewarm_files(chrome_bin: Option<&Path>, cfg_root: Option<&Path>) {
    if let Some(bin) = chrome_bin {
        if let Some(dll) = find_chrome_dll(bin) {
            prefetch_file_into_os_cache(&dll);
        }
    }
    if let Some(root) = cfg_root {
        let filters_bin = root.join("filters.bin");
        if filters_bin.is_file() {
            prefetch_file_into_os_cache(&filters_bin);
        }
    }
}

fn parse_affinity_mask(raw: &str) -> Option<usize> {
    let s = raw.trim();
    if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        usize::from_str_radix(hex, 16).ok()
    } else {
        s.parse::<usize>().ok()
    }
}

#[cfg(windows)]
fn create_affinity_job(mask: usize) -> *mut std::ffi::c_void {
    unsafe {
        let job = CreateJobObjectW(ptr::null_mut(), ptr::null());
        if job.is_null() {
            return ptr::null_mut();
        }
        let mut info = JobObjectExtendedLimitInformation::default();
        // Do NOT set JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE so Chrome stays alive after launcher exits.
        // Allow breakaway so Chromium crashpad/sandbox helpers are not blocked.
        info.basic_limit_information.limit_flags =
            JOB_OBJECT_LIMIT_AFFINITY | JOB_OBJECT_LIMIT_BREAKAWAY_OK;
        info.basic_limit_information.affinity = mask;
        let ok = SetInformationJobObject(
            job,
            JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS,
            &info as *const _ as *const std::ffi::c_void,
            std::mem::size_of::<JobObjectExtendedLimitInformation>() as u32,
        );
        if ok == 0 {
            CloseHandle(job);
            return ptr::null_mut();
        }
        job
    }
}

fn main() {
    let exe_dir = env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."));
    let ini_cfg = read_ini_config(&exe_dir.join("fast-chromium.ini"));

    let mut turbo = false;
    let mut ultra_light = false;
    let mut image_lite = false;
    let mut prewarm_only = false;
    // Default off on normal launch so mapping/prefetch never stalls warm starts.
    let mut do_prefetch = false;
    let mut explicit_chrome: Option<PathBuf> = None;
    let mut ram_cache_dir: Option<PathBuf> = ini_cfg.ram_cache_dir.clone();
    #[cfg_attr(not(windows), allow(unused_variables))]
    let mut affinity_mask: Option<usize> = env::var("FAST_CHROMIUM_AFFINITY_MASK")
        .ok()
        .and_then(|v| parse_affinity_mask(&v))
        .or(ini_cfg.affinity_mask);
    let mut passthrough: Vec<String> = Vec::new();

    if let Some(ref mode) = ini_cfg.default_mode {
        match mode.as_str() {
            "turbo" => turbo = true,
            "ultra-light" | "ultra_light" => {
                turbo = true;
                ultra_light = true;
            }
            "image-lite" | "image_lite" => {
                turbo = true;
                image_lite = true;
            }
            _ => {}
        }
    }

    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--normal" | "--no-turbo" => {
                turbo = false;
                ultra_light = false;
                image_lite = false;
            }
            "--turbo" => turbo = true,
            "--ultra-light" => {
                turbo = true;
                ultra_light = true;
            }
            "--image-lite" => {
                turbo = true;
                image_lite = true;
            }
            "--prewarm" => prewarm_only = true,
            "--prefetch" => do_prefetch = true,
            "--no-prefetch" => do_prefetch = false,
            "--chrome" => {
                if let Some(p) = args.next() {
                    explicit_chrome = Some(PathBuf::from(p));
                }
            }
            "--ram-cache" => {
                if let Some(p) = args.next() {
                    ram_cache_dir = Some(PathBuf::from(p));
                }
            }
            "--p-cores" => {
                if let Some(m) = args.next() {
                    affinity_mask = parse_affinity_mask(&m);
                }
            }
            _ => passthrough.push(arg),
        }
    }

    let cfg_root = config_root();
    let chrome_bin = find_chrome_bin(explicit_chrome, &exe_dir, &ini_cfg);

    if prewarm_only {
        prewarm_files(chrome_bin.as_deref(), cfg_root.as_deref());
        return;
    }

    let chrome_bin = match chrome_bin {
        Some(p) => p,
        None => {
            show_error(
                "chrome.exe が見つかりませんでした。\n\
                 fast-chromium.exe と同じフォルダに chrome.exe を配置するか、\n\
                 --chrome <path> または fast-chromium.ini の chrome_bin=... で指定してください。",
            );
            exit(1);
        }
    };

    if do_prefetch {
        prewarm_files(Some(&chrome_bin), cfg_root.as_deref());
    }

    let mut cmd = Command::new(&chrome_bin);

    if let Some(ref root) = cfg_root {
        let _ = fs::create_dir_all(root);
        seed_allow_js(&exe_dir, root);
        let user_data = root.join("user-data");
        cmd.arg(format!("--user-data-dir={}", user_data.to_string_lossy()));
    }

    if turbo {
        cmd.env("FAST_CHROMIUM_TURBO", "1");
    }
    if image_lite {
        cmd.env("FAST_CHROMIUM_IMAGE_LITE", "1");
    }

    if let Some(ref cache_dir) = ram_cache_dir {
        let _ = fs::create_dir_all(cache_dir);
        cmd.arg(format!("--disk-cache-dir={}", cache_dir.to_string_lossy()));
    }

    if ultra_light {
        cmd.args([
            "--process-per-site",
            "--renderer-process-limit=4",
            "--js-flags=--max-old-space-size=256 --max-semi-space-size=8",
            "--disable-smooth-scrolling",
            "--blink-settings=lazyFrameLoading=true,lazyImageLoading=true",
            "--disk-cache-size=134217728",
            "--enable-features=QuickIntensiveWakeUpThrottlingAfterLoading,StopInBackground,HighEfficiencyModeAvailable,MemorySaverModeAggressiveness,UseEcoQoSForBackgroundProcess",
        ]);
    } else {
        cmd.args([
            "--renderer-process-limit=10",
            "--js-flags=--max-semi-space-size=16",
            "--disk-cache-size=1073741824",
            "--enable-features=CanvasOopRasterization,HighEfficiencyModeAvailable,MemorySaverModeAggressiveness,UseEcoQoSForBackgroundProcess",
        ]);
    }

    cmd.args([
        "--media-cache-size=268435456",
        "--enable-gpu-rasterization",
        "--ignore-gpu-blocklist",
        "--disable-features=MediaRouter,OptimizationHints,OptimizationGuideModelDownloading,InterestFeedContentSuggestions,Translate,AutofillServerCommunication,HeavyAdIntervention,PrivacySandboxSettings4,Prerender2,SpeculationRulesPrefetchFuture,PreloadMediaEngagementData",
        "--disable-background-networking",
        "--disable-component-update",
        "--disable-domain-reliability",
        "--disable-sync",
        "--metrics-recording-only",
        "--no-first-run",
        "--no-default-browser-check",
    ]);

    cmd.args(passthrough);

    // Apply affinity mask to parent BEFORE spawn() so Windows inherits it immediately without race.
    #[cfg(windows)]
    let job_handle = if let Some(requested_mask) = affinity_mask.filter(|&m| m != 0) {
        unsafe {
            let current = GetCurrentProcess();
            let mut proc_mask: usize = 0;
            let mut sys_mask: usize = 0;
            let effective_mask =
                if GetProcessAffinityMask(current, &mut proc_mask, &mut sys_mask) != 0 {
                    requested_mask & proc_mask
                } else {
                    requested_mask
                };
            if effective_mask != 0 {
                let _ = SetProcessAffinityMask(current, effective_mask);
                create_affinity_job(effective_mask)
            } else {
                ptr::null_mut()
            }
        }
    } else {
        ptr::null_mut()
    };

    match cmd.spawn() {
        Ok(child) => {
            #[cfg(windows)]
            if !job_handle.is_null() {
                unsafe {
                    AssignProcessToJobObject(
                        job_handle,
                        child.as_raw_handle() as *mut std::ffi::c_void,
                    );
                    CloseHandle(job_handle);
                }
            }
            let _ = child;
        }
        Err(err) => {
            #[cfg(windows)]
            if !job_handle.is_null() {
                unsafe {
                    CloseHandle(job_handle);
                }
            }
            show_error(&format!(
                "chrome.exe の起動に失敗しました:\n{}\n\nエラー: {}",
                chrome_bin.to_string_lossy(),
                err
            ));
            exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::parse_affinity_mask;

    #[test]
    fn test_parse_affinity_mask_hex_and_decimal() {
        assert_eq!(parse_affinity_mask("0xFFFF"), Some(0xFFFF));
        assert_eq!(parse_affinity_mask("0Xff"), Some(0xFF));
        assert_eq!(parse_affinity_mask("65535"), Some(65535));
        assert_eq!(parse_affinity_mask(" 255 "), Some(255));
        assert_eq!(parse_affinity_mask("not_a_number"), None);
    }
}
