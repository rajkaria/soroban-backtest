#!/usr/bin/env bash
# Shows the upgrade gate on testnet, from first deployment to accepted upgrade,
# and writes what happened to docs/TESTNET.md.
#
# Two throwaway testnet accounts are created on the build volume. They hold no
# real money, never enter this repository and must never be used on mainnet.
set -euo pipefail
cd "$(dirname "$0")/.."
source scripts/dev-env.sh

CONFIG=$B/testnet-keys
WASM=$B/testnet-wasm
WORK=$(mktemp -d)
NET=(--network testnet --config-dir "$CONFIG")
EXPLORER=https://stellar.expert/explorer/testnet
# Testnet is busy at times; the default fee of 100 stroops can wait until it times out.
export STELLAR_INCLUSION_FEE=100000
mkdir -p "$CONFIG" "$WASM/v1" "$WASM/v2"

account() { # account NAME: creates and funds it once, prints its address
  stellar keys address "$1" --config-dir "$CONFIG" 2>/dev/null || {
    stellar keys generate "$1" "${NET[@]}" --fund >&2
    stellar keys address "$1" --config-dir "$CONFIG"
  }
}

last_tx() { # the last transaction linked in a log of the Stellar CLI
  grep -oE 'testnet/tx/[0-9a-f]{64}' "$1" | tail -1 | cut -d/ -f3
}

call() { # call CONTRACT FUNCTION ARGUMENTS...: signs as the admin and sends
  local contract=$1
  shift
  stellar contract invoke "${NET[@]}" --source admin --id "$contract" --send yes -- "$@"
}

echo "== build"
export CARGO_BUILD_JOBS=2
stellar contract build --manifest-path contracts/Cargo.toml --package registry --out-dir "$WASM/v1"
stellar contract build --manifest-path contracts/Cargo.toml --package gated-example --out-dir "$WASM/v1"
stellar contract build --manifest-path contracts/Cargo.toml --package gated-example --features v2 --out-dir "$WASM/v2"
cargo build --release --locked -p bt-cli --bin backtest

echo "== deploy"
ADMIN=$(account admin)
REPORTER=$(account reporter)
REGISTRY=$(stellar contract deploy "${NET[@]}" --source admin --wasm "$WASM/v1/registry.wasm" -- --reporter "$REPORTER")
VAULT=$(stellar contract deploy "${NET[@]}" --source admin --wasm "$WASM/v1/gated_example.wasm" -- --admin "$ADMIN" --registry "$REGISTRY")
OLD=$(shasum -a 256 "$WASM/v1/gated_example.wasm" | cut -d' ' -f1)
NEW=$(stellar contract upload "${NET[@]}" --source admin --wasm "$WASM/v2/gated_example.wasm")
START=$(stellar ledger latest --network testnet --output json | python3 -c 'import json,sys; print(json.load(sys.stdin)["sequence"])')

echo "== ten calls on version 1"
for amount in 100000 250000 40000 75000 9000; do
  call "$VAULT" deposit --from "$ADMIN" --amount "$amount" >/dev/null
done
# A fee of 0.3% on 10,000 is exact. The other four leave a fraction to round.
for amount in 10000 333 12345 999 77777; do
  call "$VAULT" withdraw --from "$ADMIN" --amount "$amount" >/dev/null
done

echo "== upgrade without a report"
if call "$VAULT" upgrade --new_wasm "$NEW" >"$WORK/refused" 2>&1; then
  echo "the contract accepted an upgrade with no report" >&2
  exit 1
fi
REFUSED=$(grep -oE 'Error\(Contract, #1\)' "$WORK/refused" | head -1)
[ -n "$REFUSED" ] || { cat "$WORK/refused" >&2; exit 1; }

echo "== replay on version 2"
# The example emits no events, so an event search would find nothing: read every
# ledger since deployment instead.
code=0
"$CARGO_TARGET_DIR/release/backtest" run "$VAULT" --new "$WASM/v2/gated_example.wasm" \
  --network testnet --from "$START" --scan --json >"$WORK/report.json" || code=$?
[ "$code" -le 1 ] || exit "$code"
cp "$WORK/report.json" docs/testnet-report.json
ID=$(shasum -a 256 docs/testnet-report.json | cut -d' ' -f1)
read -r TOTAL MATCHED CHANGED FAILING UNKNOWN < <(python3 -c '
import json, sys
c = json.load(open(sys.argv[1]))["counts"]
print(c["total"], c["matched"], c["changed"], c["newly_failing"], c["unknown"])' docs/testnet-report.json)

echo "== publish, then upgrade"
URI=https://github.com/rajkaria/soroban-backtest/blob/main/docs/testnet-report.json
REPORT="{\"id\":\"$ID\",\"old_wasm\":\"$OLD\",\"matched\":$MATCHED,\"changed\":$CHANGED,\"newly_failing\":$FAILING,\"unknown\":$UNKNOWN,\"uri\":\"$URI\"}"
stellar contract invoke "${NET[@]}" --source reporter --id "$REGISTRY" --send yes -- \
  publish --target "$VAULT" --new_wasm "$NEW" --report "$REPORT" 2>&1 | tee "$WORK/publish"
call "$VAULT" upgrade --new_wasm "$NEW" 2>&1 | tee "$WORK/upgrade"
PUBLISHED=$(last_tx "$WORK/publish")
UPGRADED=$(last_tx "$WORK/upgrade")
VERSION=$(call "$VAULT" version)
[ "$VERSION" = 2 ] || { echo "the contract reports version $VERSION after the upgrade" >&2; exit 1; }

cat >docs/TESTNET.md <<EOF
# The upgrade gate on testnet

Written by \`scripts/testnet.sh\` on $(date -u +%Y-%m-%d). Run it again for your own copy.

\`gated-example\` upgrades itself only when \`registry\` holds a report for this
contract and exactly the code it is about to run.

| What | Value |
|---|---|
| Registry | [\`$REGISTRY\`]($EXPLORER/contract/$REGISTRY) |
| Gated example | [\`$VAULT\`]($EXPLORER/contract/$VAULT) |
| Reporter | \`$REPORTER\` |
| Version 1 code | \`$OLD\` |
| Version 2 code | \`$NEW\` |
| Report | [\`testnet-report.json\`](testnet-report.json) |
| Report ID (sha256 of the file) | \`$ID\` |
| Transaction that published it | [\`$PUBLISHED\`]($EXPLORER/tx/$PUBLISHED) |
| Transaction that upgraded | [\`$UPGRADED\`]($EXPLORER/tx/$UPGRADED) |

What happened, in order:

1. Version 1 was deployed and called ten times: five deposits, five withdrawals.
2. \`upgrade\` to version 2 was refused with \`$REFUSED\`, which is \`NoReport\`.
3. \`backtest run\` replayed $TOTAL transactions on version 2: $MATCHED the same, $CHANGED changed,
   $FAILING newly failing, $UNKNOWN not judged. Version 2 rounds the withdrawal fee up.
   A transaction not judged here is the deployment itself, which is not a call.
4. The reporter published the report ID, and the same \`upgrade\` call went through.

## What the registry proves

It proves that the named reporter published a report with this ID for this
contract and this code. It does not prove that the report is right, and it does
not require a clean one: the gate makes the evidence public, people judge it.
Anyone can check it:

\`\`\`bash
shasum -a 256 docs/testnet-report.json
\`\`\`

Testnet is reset from time to time. After a reset these addresses are gone.
EOF
echo "== wrote docs/TESTNET.md"
