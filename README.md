# Fast-Chromium v0.6.0

Chromium＋Rustハイブリッド構成（`enable_extensions = true` 完全維持）に、実サイトの読み込み時間とV8メモリ消費を **5〜10倍レベルで圧縮する Turbo / Ultra-Light モード** を統合したバージョンです。

## 5〜10倍の体感高速化・軽量化を実現する仕組み

1. **Turbo Mode (`--turbo` / `FAST_CHROMIUM_TURBO=1`) — ページ読み込み5〜10倍高速化**
   - 現代のWebページが重い原因の8〜9割を占める **JavaScript・Webフォント（WOFF2）・計測Ping・サードパーティiframe** を、Renderer側でMojo IPC発生前にデフォルト全遮断します。
   - 必要な動的サイト（`github.com`, `youtube.com`, `x.com`, `localhost` 等）は `~/.config/fast-chromium/allow_js.txt` で許可できます。許可サイトでも広告ブロックは機能します。
   - Rust エンジンのマイクロベンチマークと計測条件は [BENCHMARK_LOG.md](BENCHMARK_LOG.md) を参照してください。

2. **Ultra-Light Mode (`--ultra-light`) — メモリ消費の極限圧縮**
   - `--turbo` に加え、`--process-per-site`・レンダラ上限4プロセス・V8ヒープ上限圧縮（`--max-old-space-size=256 --max-semi-space-size=8`）・遅延読み込み強制を組み合わせ、多数タブ展開時のRAM消費を大幅に削ります。
   - ※ `--process-per-site` は厳格なSite Isolationよりメモリ優先の設定です。セキュリティ境界を厳格に保ちたい場合は `--turbo` 単体で起動してください。

3. **v0.4.0までの全最適化を完全継承**
   - `mmap(MAP_SHARED)` クロスプロセス共有スナップショット（`filters.bin`）＋AVX2 32B並列スキャン
   - Renderer側ゼロIPCフック（`url_loader_throttle_provider_impl.cc`）＋Browser側セーフティネット
   - 2 MiB `.text` HugePage `LD_PRELOAD`（`libtext_hugepage.so`）
   - 自前2段階PGO＋Intel LBR LLVM BOLTパイプライン（`scripts/pgo_bolt_pipeline.sh`）
   - i9-14900KF Pコア固定（`taskset -c 0-15`）＋`/dev/shm` RAMキャッシュ＋`--ram-profile`

## Linux / WSL2 でビルド

このリポジトリの統合スクリプトは Chromium `c5fe419cfe8d9b2929e6090b09fc3f6143f2cf60`（161.0.8213.0）のソース構成を対象とします。Chromium のチェックアウトは Linux のファイルシステムに置きます。Rust/Cargo と `depot_tools` が PATH にある状態で、Chromium の依存パッケージとフックを準備します。[Chromium の Linux ビルド手順](https://chromium.googlesource.com/chromium/src/+/main/docs/linux/build_instructions.md)

```bash
cd ~/chromium
gclient sync --no-history --nohooks --revision src@c5fe419cfe8d9b2929e6090b09fc3f6143f2cf60
src/build/install-build-deps.sh
gclient runhooks
cd /path/to/fast-chromium
./scripts/build_chromium.sh ~/chromium/src
```

広告ブロックエンジンは、Chromium 本体と同じ Rust 標準ライブラリを使うよう GN のターゲットとしてビルドします。フィルターを生成するコマンドは Cargo でビルドします。メモリに合わせて `FAST_CHROMIUM_JOBS=6 ./scripts/build_chromium.sh ~/chromium/src` のように並列数を指定できます。出力は `~/chromium/src/out/FastRelease/chrome` です。既存の出力ディレクトリに `args.gn` がある場合はその設定を使用します。

## 起動

```bash
# 通常モード
./scripts/launch_fast_chromium.sh

# Turbo モード
./scripts/launch_fast_chromium.sh --turbo

# Ultra-Light モード
./scripts/launch_fast_chromium.sh --ultra-light
```

既定のプロファイルは `${XDG_CONFIG_HOME:-$HOME/.config}/fast-chromium/user-data` に保存します。モードを切り替えるときは、起動中の Fast-Chromium を終了してから起動してください。CPU の割り当ては `FAST_CHROMIUM_CPUS=0-15` のように指定できます。PGO/BOLT を適用した場合は、起動スクリプトのモード指定に続けて `chrome.bolt` のパスを渡します。
