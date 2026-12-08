use std::env;
use std::fs;
use std::path::Path;
use std::process;
use std::time::Instant;

use fast_adblock::engine::AdblockEngine;

fn main() {
    let args: Vec<String> = env::args().collect();
    if args.len() < 3 {
        eprintln!("Usage: fast_adblock_compiler <output_filters.bin> <filter1.txt> [filter2.txt ...]");
        process::exit(1);
    }

    let t0 = Instant::now();
    let out_path = Path::new(&args[1]);
    let mut engine = AdblockEngine::new();
    let mut extra_lines = String::new();
    let mut total_loaded = 0usize;

    for input in &args[2..] {
        match fs::read_to_string(input) {
            Ok(text) => {
                total_loaded += engine.load_filter_text_collecting_extra(&text, &mut extra_lines);
            }
            Err(e) => {
                eprintln!("[WARN] Failed to read {input}: {e}");
            }
        }
    }

    engine.compile();
    if let Err(e) = engine.export_snapshot(out_path, &extra_lines) {
        eprintln!("[ERROR] Failed to write {}: {e}", out_path.display());
        process::exit(1);
    }

    let size = fs::metadata(out_path).map(|m| m.len()).unwrap_or(0);
    println!(
        "[fast_adblock_compiler] Compiled {} rules -> {} ({:.2} MiB) in {:?}",
        total_loaded,
        out_path.display(),
        size as f64 / (1024.0 * 1024.0),
        t0.elapsed()
    );
}
