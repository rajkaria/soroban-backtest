#!/usr/bin/env bash
# Builds the web page and copies it into the `backtest` binary's sources.
# The reports come from the tool itself; nothing here is typed by hand.
#
#   scripts/build-page.sh            the page only
#   scripts/build-page.sh --reports  the theft and live reports as well (reads mainnet)
set -euo pipefail
cd "$(dirname "$0")/.."

POOL=CAS3FL6TLZKDGGSISDBWGGPXT3NRR4DYTZD7YOD3HMYO6LTJUVGRVEAM
FIXED=fixtures/wasm/comet-v1.1.0.wasm
PUBLIC=web/public/reports
EMBEDDED=crates/bt-cli/page

if [ "${1:-}" = --reports ]; then
  mkdir -p "$PUBLIC" "$EMBEDDED/reports"
  cargo build --release --locked -p bt-cli --bin backtest
  tool=${CARGO_TARGET_DIR:-target}/release/backtest
  "$tool" demo --json > "$PUBLIC/comet-theft.json"
  # Differences between the versions are expected, so exit code 1 is fine.
  code=0
  "$tool" run "$POOL" --new "$FIXED" --json > "$PUBLIC/comet-live.json" || code=$?
  [ "$code" -le 1 ] || exit "$code"
fi

(cd web && bun install --frozen-lockfile && bun run build)
cp web/dist/index.html "$EMBEDDED/index.html"
cp web/dist/reports/*.json "$EMBEDDED/reports/"
