# Source this file. It keeps every toolchain, cache and build output on the external build volume.
B=/Volumes/BacktestBuild
if ! mount | grep -q " on $B "; then echo "Build volume is not mounted; this file is optional, see docs/SPEC.md section 5" >&2; return 1; fi
export RUSTUP_HOME=$B/rustup CARGO_HOME=$B/cargo CARGO_TARGET_DIR=$B/target
export BACKTEST_CACHE=$B/cache TMPDIR=$B/tmp CARGO_BUILD_JOBS=2 CARGO_INCREMENTAL=0
export PATH=$RUSTUP_HOME/toolchains/1.92.0-aarch64-apple-darwin/bin:$B/bin:$PATH
mkdir -p "$RUSTUP_HOME" "$CARGO_HOME" "$BACKTEST_CACHE" "$TMPDIR" "$B/bin"
export BUN_INSTALL_CACHE_DIR=$B/bun-cache PLAYWRIGHT_BROWSERS_PATH=$B/playwright
