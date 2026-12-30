#![windows_subsystem = "windows"]

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{exit, Command};

#[cfg(windows)]
use std::os::windows::io::AsRawHandle;

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn SetProcessAffinityMask(hProcess: *mut std::ffi::c_void, dwProcessAffinityMask: usize) -> i32;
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

fn show_error(message: &str) {
    #[cfg(windows)]
    unsafe {
        let mut text: Vec<u16> = message.encode_utf16().collect();
        text.push(0);
        let mut caption: Vec<u16> = "Fast-Chromium".encode_utf16().collect();
        caption.push(0);
        MessageBoxW(
            std::ptr::null_mut(),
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

fn read_chrome_bin_from_ini(ini_path: &Path) -> Option<PathBuf> {
    let content = fs::read_to_string(ini_path).ok()?;
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("chrome_bin=") {
            let val = rest.trim().trim_matches('"');
            if !val.is_empty() {
                return Some(PathBuf::from(val));
            }
        }
    }
    None
}

fn find_chrome_bin(explicit: Option<PathBuf>, exe_dir: &Path) -> Option<PathBuf> {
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
    let ini = exe_dir.join("fast-chromium.ini");
    if let Some(p) = read_chrome_bin_from_ini(&ini) {
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

fn parse_affinity_mask(raw: &str) -> Option<usize> {
    let s = raw.trim();
    if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        usize::from_str_radix(hex, 16).ok()
    } else {
        usize::from_str_radix(s, 16).ok().or_else(|| s.parse::<usize>().ok())
    }
}

fn main() {
    let mut turbo = false;
    let mut ultra_light = false;
    let mut explicit_chrome: Option<PathBuf> = None;
    let mut affinity_mask: Option<usize> = env::var("FAST_CHROMIUM_AFFINITY_MASK")
        .ok()
        .and_then(|v| parse_affinity_mask(&v));
    let mut passthrough: Vec<String> = Vec::new();

    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--turbo" => turbo = true,
            "--ultra-light" => {
                turbo = true;
                ultra_light = true;
            }
            "--chrome" => {
                if let Some(p) = args.next() {
                    explicit_chrome = Some(PathBuf::from(p));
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

    let exe_dir = env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."));

    let chrome_bin = match find_chrome_bin(explicit_chrome, &exe_dir) {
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

    let mut cmd = Command::new(&chrome_bin);

    if let Some(cfg_root) = config_root() {
        let _ = fs::create_dir_all(&cfg_root);
        seed_allow_js(&exe_dir, &cfg_root);
        let user_data = cfg_root.join("user-data");
        cmd.arg(format!("--user-data-dir={}", user_data.to_string_lossy()));
    }

    if turbo {
        cmd.env("FAST_CHROMIUM_TURBO", "1");
    }

    if ultra_light {
        cmd.args([
            "--process-per-site",
            "--renderer-process-limit=4",
            "--js-flags=--max-old-space-size=256 --max-semi-space-size=8",
            "--disable-smooth-scrolling",
            "--blink-settings=lazyFrameLoading=true,lazyImageLoading=true",
        ]);
    } else {
        cmd.args([
            "--renderer-process-limit=10",
            "--js-flags=--max-semi-space-size=16",
        ]);
    }

    cmd.args([
        "--disk-cache-size=1073741824",
        "--media-cache-size=268435456",
        "--enable-gpu-rasterization",
        "--ignore-gpu-blocklist",
        "--enable-features=CanvasOopRasterization,HighEfficiencyModeAvailable,MemorySaverModeAggressiveness",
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

    match cmd.spawn() {
        Ok(child) => {
            #[cfg(windows)]
            if let Some(mask) = affinity_mask {
                if mask != 0 {
                    unsafe {
                        SetProcessAffinityMask(child.as_raw_handle() as *mut std::ffi::c_void, mask);
                    }
                }
            }
            let _ = child;
        }
        Err(err) => {
            show_error(&format!(
                "chrome.exe の起動に失敗しました:\n{}\n\nエラー: {}",
                chrome_bin.to_string_lossy(),
                err
            ));
            exit(1);
        }
    }
}
