use std::hint::black_box;
use std::time::Instant;

use fast_adblock::engine::{
    AdblockEngine, TURBO_BLOCK_3P_FRAMES, TURBO_BLOCK_FONTS, TURBO_BLOCK_PINGS, TURBO_BLOCK_SCRIPTS,
};

fn build_realistic_filters() -> String {
    let mut bulk = String::with_capacity(2_500_000);
    // 40,000 pure domain rules (EasyList + 280blocker style)
    for i in 0..40_000 {
        bulk.push_str(&format!("||adserver{i}.trackers.example^\n"));
    }
    // 10,000 path/token rules
    for i in 0..10_000 {
        bulk.push_str(&format!("/promo_banner_{i}/script.js$script\n"));
    }
    bulk.push_str("||doubleclick.net^\n");
    bulk.push_str("||googlesyndication.com^$third-party\n");
    bulk.push_str("@@||doubleclick.net/allowed/pixel.gif\n");
    bulk.push_str("example.co.jp##.ad-sidebar\n");
    bulk
}

fn bench_workload(name: &str, engine: &AdblockEngine, urls: &[(&str, &str, u32)], iters: usize) -> f64 {
    // Warmup
    for i in 0..10_000 {
        let (u, s, rt) = urls[i % urls.len()];
        black_box(engine.should_block(black_box(u), black_box(s), black_box(rt)));
    }
    let t0 = Instant::now();
    let mut blocked = 0usize;
    for i in 0..iters {
        let (u, s, rt) = urls[i % urls.len()];
        if engine.should_block(black_box(u), black_box(s), black_box(rt)) {
            blocked += 1;
        }
    }
    let dt = t0.elapsed();
    let ns = dt.as_nanos() as f64 / iters as f64;
    println!(
        "  {:<26} {:>7.1} ns/req  ({:>6.2} M req/s)  blocked={}",
        name,
        ns,
        1000.0 / ns,
        blocked
    );
    ns
}

fn main() {
    let filters = build_realistic_filters();
    let mut builder = AdblockEngine::new();
    let mut extra = String::new();
    let loaded = builder.load_filter_text_collecting_extra(&filters, &mut extra);
    builder.compile();

    let snap_path = std::env::temp_dir().join("fast_adblock_bench.bin");
    builder.export_snapshot(&snap_path, &extra).unwrap();
    let snap_bytes = std::fs::metadata(&snap_path).unwrap().len();

    // Measure mmap cold load
    let t_mmap = Instant::now();
    let mut std_engine = AdblockEngine::new();
    std_engine.load_mmap_snapshot(snap_path.to_str().unwrap()).unwrap();
    std_engine.compile();
    let mmap_us = t_mmap.elapsed().as_micros();

    // Turbo engine
    let mut turbo_engine = AdblockEngine::new();
    turbo_engine.load_mmap_snapshot(snap_path.to_str().unwrap()).unwrap();
    turbo_engine.set_turbo_mode(
        TURBO_BLOCK_SCRIPTS | TURBO_BLOCK_FONTS | TURBO_BLOCK_PINGS | TURBO_BLOCK_3P_FRAMES,
    );
    turbo_engine.add_js_allow_domain("github.com");
    turbo_engine.compile();

    let _ = std::fs::remove_file(&snap_path);

    let mixed_urls = [
        ("https://github.com/torvalds/linux/blob/master/README", "https://github.com/", 5),
        ("https://cdn.jsdelivr.net/npm/react@19/umd/react.production.min.js", "https://heavy-blog.jp/", 3),
        ("https://pubads.g.doubleclick.net/gampad/ads?sz=300x250", "https://news.yahoo.co.jp/", 3),
        ("https://static.news.yahoo.co.jp/images/hero_2026.webp", "https://news.yahoo.co.jp/", 5),
    ];
    let clean_urls = [
        ("https://github.com/torvalds/linux/blob/master/README", "https://github.com/", 5),
        ("https://doc.rust-lang.org/std/vec/struct.Vec.html", "https://doc.rust-lang.org/", 5),
        ("https://static.news.yahoo.co.jp/images/hero_2026.webp", "https://news.yahoo.co.jp/", 5),
        ("https://en.wikipedia.org/wiki/Chromium_(web_browser)", "https://en.wikipedia.org/", 5),
    ];
    let long_urls = [
        ("https://cdn.example-shop.co.jp/assets/v2026/bundles/chunk-8a9b0c1d2e3f/product_detail_gallery_highres_image_viewer_20261210.webp?width=1920&quality=85&format=auto", "https://www.example-shop.co.jp/item/12345", 5),
        ("https://api.service.example.org/v3/projects/998877/issues/search?q=performance+optimization+chromium+rust&sort=updated&order=desc&per_page=100", "https://service.example.org/dashboard", 7),
    ];

    println!("=== Fast-Chromium Adblock Benchmark (rules={}, filters.bin={} KiB, mmap_load={} us) ===",
             loaded, snap_bytes / 1024, mmap_us);
    let w1 = bench_workload("W1 Mixed (Standard)", &std_engine, &mixed_urls, 400_000);
    let w2 = bench_workload("W2 Mixed (Turbo Mode)", &turbo_engine, &mixed_urls, 400_000);
    let w3 = bench_workload("W3 Clean Allow (100% miss)", &std_engine, &clean_urls, 400_000);
    let w4 = bench_workload("W4 Long URL (150B+)", &std_engine, &long_urls, 400_000);
    println!("SUMMARY: mmap_us={} bin_kib={} W1={:.1} W2={:.1} W3={:.1} W4={:.1}",
             mmap_us, snap_bytes / 1024, w1, w2, w3, w4);
}
