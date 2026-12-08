# Fast-Chromium v0.4.0 (フルスタック物理限界エディション)

Chromiumをベースに、**拡張機能基盤（`enable_extensions = true`）を完全維持**したまま、AVX2 SIMD・`mmap`共有スナップショット・Renderer側ゼロIPC遮断・2MiB `.text` HugePage化・自前PGO＋LLVM BOLT・Pコア固定・RAMプロファイルの全レイヤーを実装した完全版です。

## 実装済みの全最適化レイヤー

1. **AVX2 SIMD + `mmap(MAP_SHARED)` ゼロコピー広告ブロックエンジン (`rust/fast_adblock/` v0.4.0)**
   - **事前コンパイラ (`fast_adblock_compiler`)**: `update_filters.sh` で EasyList / EasyPrivacy / 280blocker を `~/.config/fast-chromium/filters.bin` へ事前コンパイル。
   - **クロスプロセス物理RAM共有**: Browser・全Rendererプロセスが `mmap(MAP_SHARED, PROT_READ)` で同一物理ページを共有（起動ロード実測 **3.22 ms** / 50,003ルール、純粋ドメイン表はゼロデシリアライズ）。
   - **x86_64 AVX2 32バイト並列スキャン＆小文字化 (`src/simd.rs`)**: 64B超のURLはAVX2 `_mm256_movemask_epi8` + `tzcnt` で区切り文字を並列ジャンプ、短URLは256B LUT単一パス、非ブロック時はヒープ確保ゼロ・`LOCK XADD`ゼロ。
   - **実測ベンチ（50,003ルール・例外含む × 200,000リクエスト）**: **189.1 ns/req（約529万 req/s）**（例外ルール無し時 **126.4 ns/req / 791万 req/s**）。

2. **Renderer側ゼロIPC遮断 (`chrome/renderer/url_loader_throttle_provider_impl.cc`)**
   - サブリソース広告リクエストを **Rendererプロセス内でMojo IPC生成前に即座にキャンセル**。Browser側の `ChromeContentBrowserClient` フックもセーフティネットとして併用。

3. **2 MiB `.text` HugePage `LD_PRELOAD` (`native/text_hugepage/libtext_hugepage.c`)**
   - `dl_iterate_phdr` で `chrome` の実行コード領域（`PT_LOAD | PF_X`）を検出し、`madvise(MADV_HUGEPAGE)` で2MiBページ化。100MB超バイナリの **iTLBミス** を大幅削減（`launch_fast_chromium.sh` が自動ビルド・自動適用）。

4. **自前ワークロード2段階PGO ＋ Intel LBR LLVM BOLT (`scripts/pgo_bolt_pipeline.sh`)**
   - `chrome_pgo_phase = 1` ビルド → 普段のブラウジング計測 → `llvm-profdata merge` → `phase = 2` + ThinLTO + `--emit-relocs` + `--raptorlake` → `perf` LBR + `llvm-bolt` まで1コマンドで完走。

5. **Pコア固定 ＋ プロファイル丸ごとRAM実行 (`scripts/launch_fast_chromium.sh`)**
   - `taskset -c 0-15` でi9-14900KFの8Pコアへ固定、`--ram-profile` でSQLite（履歴・Cookie・拡張機能ストレージ）ごと `/dev/shm` tmpfs 上で実行（終了時SSDへ自動 `rsync` 書き戻し）。

## クイックスタート（Ubuntu 24.04）

```bash
chmod +x scripts/*.sh

# [通常ビルド] パッチ適用＋ビルド
./scripts/apply_patches.sh ~/chromium/src --raptorlake
./scripts/build_chromium.sh ~/chromium/src FastRelease

# [極限ビルド] 自前PGO(phase1->2)＋LLVM BOLTまで一気通貫
./scripts/pgo_bolt_pipeline.sh ~/chromium/src

# 起動（2MiB .text HugePage + Pコア固定 + RAMプロファイル + Vulkan/Wayland）
./scripts/launch_fast_chromium.sh --ram-profile ~/chromium/src/out/FastReleaseBOLT/chrome.bolt
```
