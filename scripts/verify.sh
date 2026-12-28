#!/usr/bin/env bash
# The full local gate: format, lints and tests. Release mode, because replaying
# contracts in a debug build is many times slower.
set -euo pipefail
cd "$(dirname "$0")/.."
if [ -d /Volumes/BacktestBuild ]; then source scripts/dev-env.sh; fi
cargo fmt --all --check
cargo clippy --release --workspace --all-targets --locked -- -D warnings
cargo test --release --workspace --locked
