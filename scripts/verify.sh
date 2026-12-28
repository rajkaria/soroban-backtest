#!/usr/bin/env bash
# The full local gate: format, lints and tests.
set -euo pipefail
cd "$(dirname "$0")/.."
if [ -d /Volumes/BacktestBuild ]; then source scripts/dev-env.sh; fi
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
