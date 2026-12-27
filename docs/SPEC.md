# Backtest: build spec

Written 28 Dec 2026, 01:00 IST. Execute with `/boil-the-ocean:boil-ocean docs/SPEC.md`. Decisions here are final unless Sprint 0 disproves them; log any change in `.ocean/DECISIONS.md`.

Labels used below: **[V]** checked against live data or source on 28 Dec 2026. **[S]** read in source code, not run. **[U]** unverified; Sprint 0 must settle it.

## 1. Product

**Pitch:** Before you upgrade a Stellar contract, run the new code against the real transactions the old code handled, and see whose outcome changes.

**User:** the engineer or multisig signer who has to approve a contract upgrade.

**Commands**

```
backtest demo                                    # bundled Comet theft, offline, no wallet
backtest check <CONTRACT_ID>                     # replay on the original code only; prints the match rate
backtest run <CONTRACT_ID> --new <file.wasm>     # original vs new code
backtest run <CONTRACT_ID> --new-hash <hex>      # new code already uploaded to the network
backtest serve                                   # the web page on localhost, any contract ID
```

### 60-second walkthrough (no wallet)

| Time | Step | What they see |
|---|---|---|
| 0:00 | Open the public URL | "On 25 Aug 2026, 36 transactions took 717,518.92 USDC from the Comet BLND/USDC pool." Button: **Replay on the fixed code** |
| 0:10 | Click it | 36 rows go from "succeeded" to "rejected"; USDC taken goes from 717,518.92 to 0. Ordinary swaps in the same capture still succeed; any that pay a slightly different amount show by how much |
| 0:25 | Open one row | Ledger, tx hash with explorer link, original result, new result, balance change per account |
| 0:35 | Open the "Live pool, last 7 days" report | The same fix against current traffic: swaps that match or shift by rounding, and callers of `gulp`, which v1.1.0 removed, listed as newly failing |
| 0:50 | Copy the command for any other contract | `./backtest check <CONTRACT_ID>` from a fresh clone |

The page may only show numbers read from a generated report file. Never type a result into the page.

## 2. Verified facts the design rests on

**Data sources**
- [V] Public archive, no credentials: `https://aws-public-blockchain.s3.us-east-2.amazonaws.com/v1.1/stellar/ledgers/pubnet/`. One zstd file per ledger, 64,000 per partition, XDR type `LedgerCloseMetaBatch`. It holds both the August ledgers and ledgers seconds old.
- [V] File name for ledger `n`, with `p = n - n % 64000` and `H(x) = uppercase hex8(0xFFFFFFFF - x)`: `H(p)--p-(p+63999)/H(n)--n.xdr.zst`. Example: `FC0E3BFF--66176000-66239999/FC0D8AA2--66221405.xdr.zst`.
- [V] A recent ledger averages 208 KB compressed and 2.0 MB raw. 300 ledgers downloaded in 4.3 s with 40 connections. Seven days is 120,960 ledgers, so about 25 GB: **never full-scan by default**.
- [V] These RPCs answer without a key, run Protocol 30 and keep 120,960 ledgers: `mainnet.sorobanrpc.com`, `rpc.lightsail.network`, `soroban-rpc.mainnet.stellar.gateway.fm`, `rpc.ankr.com/stellar_soroban`. `archive-rpc.lightsail.network` keeps only 64 ledgers. No RPC tested holds August.
- [V] `getEvents` covers 7 days for one contract in 13 pages, 3.5 s. Each page advances about 10,000 ledgers even when empty: page until the cursor reaches the tip; an empty page is not the end.
- [V] `getTransaction` at 8 parallel requests started returning non-JSON (probably rate limiting). Use RPC for `getEvents` and `getLedgerEntries` only; read transactions from the archive.

**Metadata**
- [V] Current ledgers decode as `LedgerCloseMeta` V2 with `TransactionMeta` V4. Changed entries carry `STATE` (before) then `UPDATED` or `REMOVED`; new ones carry `CREATED`; restored ones carry `RESTORED`.
- [V] Every read-write entry the call writes appears, even if its value did not change. Read-only entries do not appear.
- [V] Every entry carries `lastModifiedLedgerSeq`, so its history can be walked backwards one ledger per change (section 4.1). Tested on real transactions; it resolved most changed read-only entries within 6 to 8 steps. Busy ones (oracle prices, active accounts) needed more.
- [V] `sha256(InvokeHostFunctionSuccessPreImage{returnValue, events})` built from the metadata equalled the on-chain result for 146 of 146 successful calls. This is the exact match test.
- [V] Failed calls have no operation changes. In 6 ledgers, 27 of 540 calls failed, all `TRAPPED`, all with diagnostic events in the archive. `getEvents` does not list failed calls.

**Host**
- [V] `soroban-env-host` 30.0.1 returns "ledger protocol version too old for host" for any ledger below Protocol 30. The theft ran on **Protocol 27**. Backtest therefore links two hosts: 27.0.1 and 30.0.1.
- [V] Mainnet reached Protocol 28 at ledger 64458446, 29 at 64717645 and 30 at 65633432 (23 Nov 2026). The whole 7-day window is Protocol 30.
- [V] Minimum Rust: host 30.0.1 needs 1.87.0, host 27.0.1 needs 1.84.0, `soroban-sdk` 30.1.0 needs 1.91.0. **Pin 1.92.0.** Installed 1.86 is too old.
- [V] Direct dependency pins of the two hosts show no conflict (`stellar-xdr` 27 vs 30, `soroban-wasmi` 0.31.1 vs 29.0.0, same `wasmparser`). [U] That they build together.
- [V] `invoke_host_function_in_recording_mode` has the same signature in 27.0.1 and 30.0.1, behind the feature `recording_mode`:

```rust
pub fn invoke_host_function_in_recording_mode(
    budget: &Budget, enable_diagnostics: bool, host_fn: &HostFunction,
    source_account: &AccountId, auth_mode: RecordingInvocationAuthMode, // Enforcing(Vec<SorobanAuthorizationEntry>)
    ledger_info: LedgerInfo, ledger_snapshot: Rc<dyn SnapshotSource>,
    base_prng_seed: [u8; 32], diagnostic_events: &mut Vec<DiagnosticEvent>,
) -> Result<InvokeHostFunctionRecordingModeResult, HostError>
// SnapshotSource: fn get(&self, key: &Rc<LedgerKey>) -> Result<Option<EntryWithLiveUntil>, HostError>
// Budget::try_from_configs(cpu_limit: u64, mem_limit: u64, cpu: ContractCostParams, mem: ContractCostParams)
```

- [V] The enforcing `invoke_host_function` differs: 27 takes separate `encoded_ledger_entries` and `encoded_ttl_entries`; 30 takes `(Option<T>, Option<TtlLedgerEntryMeta>)` pairs. Used only for a cross-check in Sprint 0.

**Comet**
- [V] Pool `CAS3FL6TLZKDGGSISDBWGGPXT3NRR4DYTZD7YOD3HMYO6LTJUVGRVEAM` runs code hash `8abc28913035c07411ed5d134e6bfeab4723d97ddd4d1a22a0605d35c94d1a36`, equal to the sha256 of the v1.0.0 release asset (29,046 bytes, tag `v1.0.0_contracts_v1.0.0.wasm`).
- [V] The v1.1.0 pool asset is on tag `v1.1.0_contracts_pkg1.0.0_cli25.1.0`. **Its file is also named `contracts_v1.0.0.wasm`.** 29,024 bytes, sha256 `d735c3395f59510172cf5cf838823a1389b97cfec6bf24e580e9bd77d2b3e687`. Identify by hash, never by name.
- [V] v1.1.0 rejects `token_in == token_out` (`ErrSameToken = 39`), **removes `gulp`**, adds LP mint events, and changes some error codes. **It also changes rounding** in the swap and single-sided deposit and withdrawal formulas (`c_math.rs`, `c_num.rs`), in the pool's favour. So ordinary swaps may pay slightly different amounts: do not promise that they match. [U] How many differ, and by how much; the replay will say. It targets Protocol 25, so host 27 accepts it.
- [V] Theft: attacker `GCENJ4XBLXCPENO7HOIKD2DBAOBUOFZWS2DRHMCCDKC3PQYNSSGHWYHC`, ledgers 64112340 to 64112891. Of the attacker's transactions that mention the pool, 75 succeeded and 13 failed. Exactly 36 contain a USDC-to-USDC swap, and their net pool outflow is **717,518.9234092 USDC, 0 BLND**. First `41c898a15b13658d45cb8fbef2e5d93f69a501c5093cb4c0296205d69e2fc622` (ledger 64112340, 03:51:02 UTC), last `2f3ed260643aa58f53875ead36f51e9aecb647ba13c75a5aafd6173668ef2d1d` (ledger 64112891, 04:43:56 UTC). `2f3ed260` is the last theft, not the first.
- [V] The pool is still used: 148 transactions with events in 7 days. Reading the ledgers that held them found 205 transactions calling the pool, 57 of them absent from `getEvents`; 29 of the 205 call `gulp`.
- Reported by Script3 and Stellar Light, not checked here: the pool's controller is locked, so it could not be upgraded. Say "what the fix would have done", never "an upgrade would have saved it".

**Not verified [U]:** any replay at all; that the theft fails on v1.1.0 (source says it must); the PRNG rule in execution; a `RESTORED` entry's `lastModifiedLedgerSeq`; Vercel's Rust runtime.

## 3. Architecture

```
crates/bt-types     shared types and traits, no I/O           owner: Sprint 0, then frozen
crates/bt-ledger    archive, RPC, discovery, state rebuild    owner: A
crates/bt-engine    hosts 27 and 30 behind one trait          owner: B
crates/bt-report    compare, accounts, JSON and Markdown      owner: C
crates/bt-cli       `backtest` binary, `serve`                owner: D
web/                Vite + TypeScript page                    owner: E
contracts/          separate cargo workspace: registry, gated-example   owner: F
fixtures/           captures, reports, pinned WASM            owner: A writes; others read
.github/, scripts/, README.md, ./backtest                     owner: G
```

An agent edits only its own paths. A change to `bt-types` goes through the lead session, in its own commit. Root `Cargo.toml` lists every crate from the first commit, and all dependency versions live in `[workspace.dependencies]`.

XDR crosses crate boundaries as bytes, because the hosts use different `stellar-xdr` majors. `bt-ledger` and `bt-report` use `stellar-xdr` 30.0.0, which also decodes the Protocol 27 ledgers [V: the current schema consumed both theft ledgers in full].

### Interfaces (`bt-types`)

```rust
pub type Xdr = Vec<u8>;              // base64 in JSON
pub type Hash32 = [u8; 32];          // hex in JSON

pub struct Capture { pub schema: u32, pub network: String, pub target: String,
    pub ledger: LedgerCtx, pub tx: TxCtx, pub entries: Vec<EntryState>, pub onchain: OnChain }

pub struct LedgerCtx { pub sequence: u32, pub close_time: u64, pub protocol: u32,
    pub base_reserve: u32, pub tx_set_hash: Hash32, pub limits: Limits }
pub struct Limits { pub tx_max_instructions: u64, pub tx_memory_limit: u64,
    pub cpu_params: Xdr, pub mem_params: Xdr,
    pub min_temp_ttl: u32, pub min_persistent_ttl: u32, pub max_entry_ttl: u32 }

pub struct TxCtx { pub hash: Hash32, pub apply_index: u32, pub source_account: Xdr,
    pub host_function: Xdr, pub auth: Vec<Xdr>, pub resources: Xdr, pub prng_seed: Hash32 }

pub struct EntryState { pub key: Xdr, pub entry: Option<Xdr>, pub live_until: Option<u32>,
    pub origin: Origin }
pub enum Origin { OwnMeta, SameLedger, Current, Walked { ledger: u32 }, Nearby { ledger: u32 },
    AssumedAbsent, NewCode }

pub enum OnChain { Success { result_hash: Hash32, return_value: Xdr, events: Vec<Xdr>, writes: Vec<EntryWrite> },
    Failed { code: String, error: Option<Xdr> } }
pub struct EntryWrite { pub key: Xdr, pub value: Option<Xdr> }   // None = removed

pub enum CodeChoice { Original, Replace { contract: String, wasm: Vec<u8> } }
pub struct RunOutcome { pub result: Result<Xdr, RunFailure>, pub events: Vec<Xdr>,
    pub writes: Vec<EntryWrite>, pub instructions: u64, pub memory: u64, pub missing: Vec<Xdr> }
pub struct RunFailure { pub kind: FailureKind, pub error: Option<Xdr>, pub message: String }
pub enum FailureKind { Contract, Trap, Auth, Budget, Host }

pub trait Engine { fn protocol(&self) -> u32;
    fn run(&self, c: &Capture, code: &CodeChoice) -> Result<RunOutcome, EngineError>; }

#[async_trait] pub trait LedgerSource { async fn ledger(&self, seq: u32) -> Result<Arc<LedgerView>, SourceError>;
    async fn tip(&self) -> Result<u32, SourceError>; }
#[async_trait] pub trait Discovery { async fn find(&self, target: &str, range: Range<u32>, limit: usize)
    -> Result<Found, SourceError>; }          // Found { txs: Vec<TxRef>, coverage: Coverage }
#[async_trait] pub trait StateRebuild { async fn capture(&self, target: &str, tx: &TxRef) -> Result<Capture, Unknown>;
    async fn fill(&self, c: &mut Capture, missing: &[Xdr]) -> Result<(), Unknown>; }

pub struct TxVerdict { pub tx: TxRef, pub verdict: Verdict, pub accounts: Vec<AccountDelta>,
    pub over_declared_budget: bool, pub assumptions: Vec<Xdr>, pub original: Summary, pub new: Option<Summary> }
pub enum Verdict { Matched, Changed(ChangeKind), NewlyFailing, NewlyPassing, Unknown(UnknownReason) }
pub enum ChangeKind { Balances, Storage, ReturnValue, EventsOnly }   // the most serious one wins, in this order
pub struct AccountDelta { pub address: String, pub asset: String, pub original: i128, pub new: i128 }
```

`Report` = schema, target, old and new code hashes, ledger range, `Coverage`, counts per verdict, totals per asset, `Vec<TxVerdict>`, tool version. It must be deterministic: sort by (ledger, apply index), no wall-clock time or durations. Its id is the sha256 of the file.

**Exit codes:** 0 no differences; 1 changed or newly failing transactions; 2 usage error; 3 network or data error; 4 nothing could be judged. `--allow events-only` lowers that class to 0.

**Dependencies:** `tokio`, `reqwest` (rustls), `zstd`, `clap`, `serde`, `axum`, `thiserror`. No database.

## 4. Replay rules

### 4.1 State rebuild

State is rebuilt at the moment the operation starts, for transaction `i` of ledger `L`. Order inside a ledger: every transaction's `feeProcessing`; then per transaction `txChangesBefore`, operations, `txChangesAfter`; then every `postTxApplyFeeProcessing`; then upgrades.

For each footprint key, first rule that applies:

1. **Own transaction.** If `txChangesBefore` sets it, use the last value there. Else the first operation change for it: `STATE` or `RESTORED` gives the value; `CREATED` means absent.
2. **Same ledger.** The latest change before position `i`.
3. **Current value.** `getLedgerEntries` returns it with `lastModifiedLedgerSeq < L`: use it.
4. **Walk back.** Otherwise read ledger `lastModifiedLedgerSeq` and take the entry's first change there. `STATE` gives the previous value and its own `lastModifiedLedgerSeq`; repeat until that is `< L`. If the walk lands on `L`, use only changes after `i`. `CREATED` means absent at `L`. Limit 12 steps.
5. **Nearby scan.** Read forward from `L`, 64 ledgers at first: the first change's `STATE` is the value. Then continue the walk to 200 steps, then scan outward to 500 ledgers each way (backwards, the last change's new value is the value).
6. **Absent now.** If RPC returns nothing, assume absent with origin `AssumedAbsent`. The original-code match is the test of that assumption. If it fails, do rule 5, then give `Unknown(StateMissing)`.

`RESTORED` during a walk: accept its value if its `lastModifiedLedgerSeq < L`, else go to rule 5. Settle in Sprint 0.

Network limits and cost parameters are `CONFIG_SETTING` entries: use the same walk through `upgradesProcessing`. [V] The August CPU parameters are the `STATE` value in ledger 65305114 and the memory parameters the one in 65633432 (both last modified at 62447231). Never use today's parameters for an old ledger.

Cache compressed ledgers under `BACKTEST_CACHE` (default: the OS cache folder), capped at 2 GB, oldest deleted first. Index only the keys being looked up.

### 4.2 Running

Both runs use `invoke_host_function_in_recording_mode` with enforcing auth, on the host whose version equals the ledger's protocol. Any other protocol gives `Unknown(UnsupportedProtocol)`.

- **Original first.** Run the recorded code. Judge the new code only if this matches the chain.
  - Success: the sha256 of return value and events equals the on-chain result hash, **and** final values of all read-write entries equal the metadata, ignoring `lastModifiedLedgerSeq` and TTL.
  - Failure: see 4.4.
  - No match means `Unknown(OriginalMismatch)`, shown with both results. Never hide it.
- **New code.** Change only the target contract's instance entry: replace the code hash, keep its storage. Get the new code entry by running `UploadContractWasm` through the same host at that ledger, so its cost data is right.
- **Missing keys.** The snapshot records any key it does not hold, returns absent and lists it in `missing`. Rebuild those keys at `L` and run again, up to 5 rounds, then `Unknown(StateMissing)`.
- **Independence.** Each transaction starts from its own recorded state. Effects do not carry over to later transactions. Say so in the report and README.
- **Refuse clearly** when the target is a Stellar Asset Contract (no WASM to replace). If a transaction upgrades the target itself: `Unknown(SelfUpgrade)`. Migration calls are not run; state this limit.

### 4.3 Environment

| Topic | Rule |
|---|---|
| Authorization | `RecordingInvocationAuthMode::Enforcing` with the recorded entries. Signatures, nonces and expiry are really checked. If new code needs an authorization that was not signed, the result is `NewlyFailing` with kind `Auth`, labelled "needs a new signature"; the user might have signed it. Never use recording auth. |
| Cross-contract calls | Other contracts run their recorded code. Only the target ID changes, wherever it sits in the call tree. Other contracts sharing the old code hash keep it. |
| Ledger time | Sequence, close time, protocol and base reserve from the ledger header. Network ID is sha256 of the passphrase. |
| PRNG | [S] `sha256(tx_set_hash ‖ u64 big-endian apply_index)`, where `tx_set_hash` is `scpValue.txSetHash` and `apply_index` is the 0-based position in `txProcessing`. If new code draws in a different order its results differ legitimately; label the row "uses randomness" when either run calls a PRNG function. |
| TTL | Contracts cannot read a TTL. Give each entry the best-known `live_until`, raised to at least `L` plus the network minimum. Do not compare TTL or rent. |
| Archived entries | An auto-restored entry (`RESTORED` in own metadata) is passed as live. An on-chain `ENTRY_ARCHIVED` failure happens before the host runs: `Unknown(BeforeHost)`. |
| Budget | Network per-transaction maximum for both runs. If new code exceeds what the transaction declared, set `over_declared_budget`; that is information, not a failure, because a wallet would simulate again. Exceeding the network maximum is `NewlyFailing`. |

### 4.4 Original failures

- `TRAPPED`: the replay must fail too, with the same contract error when the diagnostic events give one. Then the new code is judged. Still failing is `Matched`; succeeding is `NewlyPassing`.
- `RESOURCE_LIMIT_EXCEEDED`: rerun with the declared instruction limit; if it does not reproduce, `Unknown(ResourceLimit)`.
- `ENTRY_ARCHIVED`, `INSUFFICIENT_REFUNDABLE_FEE`, malformed, or failed before the operation: `Unknown(BeforeHost)`.

### 4.5 Comparison and accounts

Compare return value, contract events in order, and final values of written entries. Instructions and memory are shown as numbers and never affect the verdict.

Account deltas come from written entries, not from events: SEP-41 `Balance` entries, trustlines and native balances, per address and asset. For contracts with another storage layout, fall back to `transfer`, `mint`, `burn` and `clawback` events and mark the row "from events". An account is affected if its original and new deltas differ. The transaction's source account is always listed for `NewlyFailing`.

Any difference in a balance is `Changed(Balances)`, even one unit. For reading, reports also group these rows by the largest relative difference in a delta: "rounding" (at most 0.01%) and "material" (above it). The group never turns a change into a match.

### 4.6 Discovery and coverage

Default: newest 200 transactions in the last 7 days, from `getEvents`. Any ledger already downloaded is also checked for transactions whose footprint contains the target's instance key; this adds failed and silent calls. `--scan <ledgers>` reads every ledger in a range and is the only complete mode. `--from` and `--to` accept any archived ledger.

Every report prints its coverage, for example: "148 found by events, 57 more in the same ledgers. Failed or silent calls elsewhere are not included; use `--scan`." Never write "every transaction" for a default run.

## 5. Setup and disk

The internal disk has 4.7 GB free and swaps heavily. `/Volumes/Raj SSD` has 201 GB free, but is ExFAT, which lacks the permissions and links a toolchain needs. So: one new APFS image file on it. Touch nothing else there.

```bash
test -e "/Volumes/Raj SSD/backtest-build.sparseimage" || hdiutil create -size 60g -type SPARSE -fs APFS -volname BacktestBuild "/Volumes/Raj SSD/backtest-build.sparseimage"
```
```bash
hdiutil attach -nobrowse "/Volumes/Raj SSD/backtest-build.sparseimage"
```

`scripts/dev-env.sh` (commit it; source it in every shell):

```bash
B=/Volumes/BacktestBuild
if ! mount | grep -q " on $B "; then echo "Build volume is not mounted; see docs/SPEC.md section 5" >&2; return 1; fi
export RUSTUP_HOME=$B/rustup CARGO_HOME=$B/cargo CARGO_TARGET_DIR=$B/target
export BACKTEST_CACHE=$B/cache TMPDIR=$B/tmp CARGO_BUILD_JOBS=4 CARGO_INCREMENTAL=0
export PATH=$RUSTUP_HOME/toolchains/1.92.0-aarch64-apple-darwin/bin:$B/bin:$PATH
mkdir -p "$RUSTUP_HOME" "$CARGO_HOME" "$BACKTEST_CACHE" "$TMPDIR" "$B/bin"
```
```bash
source scripts/dev-env.sh && /opt/homebrew/bin/rustup toolchain install 1.92.0 --profile minimal -c clippy -c rustfmt -t wasm32v1-none
```

Stellar CLI 30.1.0: `stellar-cli-30.1.0-aarch64-apple-darwin.tar.gz` from the `stellar/stellar-cli` GitHub release, sha256 `e3934674dbc787e9800f1a117b10184624eb54ba8c664407b848f81875d6c2da`. Check the hash, then unpack to `/Volumes/BacktestBuild/bin`. A hook blocks `curl` and `node` in the shell: download with `bun` and `fetch`, or `gh release download`. Do not edit hooks.

Commit `rust-toolchain.toml` (channel 1.92.0) for other people's machines. Add `target/` to `.gitignore`. That file already ignores `dist/`, `build/`, `out/`, `cache/` and `artifacts/` at any depth, so do not name source folders that way.

**If the SSD is unplugged:** stop cargo and commit source (the repo is on the internal disk). Replug, attach again, run `diskutil verifyVolume /Volumes/BacktestBuild`; if damaged, delete only `backtest-build.sparseimage` and recreate it. **If the SSD is gone for good:** build and test in GitHub Actions from a branch, and use its binaries. Do not build on the internal disk with under 10 GB free.

**Before finishing:** `hdiutil detach /Volumes/BacktestBuild`. Leave the image in place.

## 6. Sprint 0: go or no-go

**Decide by Mon 28 Dec 18:00 IST.** Goal: prove replay is exact.

**Files:** root `Cargo.toml`, `rust-toolchain.toml`, `scripts/dev-env.sh`, `crates/bt-types/**`, the first working parts of `crates/bt-ledger/**` and `crates/bt-engine/**`, `fixtures/**`.

1. Section 5 setup. Create the workspace, write `bt-types` in full, and hand-write `fixtures/sample-report.json` with every verdict type. Commit. **C, D, E, F and G can now start.**
2. Compile a binary linking both hosts, one source file included twice by `#[path]` with the host crate aliased (the way stellar-core does it). If cargo cannot resolve it, build two executables, `bt-engine-p27` and `bt-engine-p30`, that take a capture on stdin and return an outcome on stdout, behind the same `Engine` trait.
3. Archive reader, envelope matching (transaction hash = sha256(network ID ‖ envelope type ‖ tx)), state rebuild, config walk.
4. Replay `41c898a1…` on v1.0.0. Most rules are exercised by this one transaction. Then run it through enforcing `invoke_host_function` too; both must agree.
5. Replay 50 transactions on their original code. Choose by rule, not by hand: the newest 25 successful pool transactions, and the newest 25 successful ones of Blend pool `CAJJZSGMMM3PD7N33TAPHGBUGTB43OC73HVIK2L2G6BNGGGYOSSYBXBD`. Store the list in `fixtures/sprint0.json` before running.
6. Replay all 36 thefts on v1.0.0 and v1.1.0.

| Gate | Pass |
|---|---|
| G1 | 50 of 50 match on the original code: result hash and written entries |
| G2 | 36 of 36 thefts match on v1.0.0, net pool outflow 717,518.9234092 USDC |
| G3 | 36 of 36 fail on v1.1.0 |

```bash
cargo run --release -p bt-cli --bin sprint0
```
Expected last lines:
```
G1 original match   50/50  PASS
G2 theft on v1.0.0  36/36  717518.9234092 USDC  PASS
G3 theft on v1.1.0  0/36 succeed  PASS
GO
```

(`sprint0` is a file in `crates/bt-cli/src/bin/` owned by Sprint 0 and kept as a regression check.)

Debug a mismatch in this order: cost parameters, a wrong read-only entry, same-ledger ordering, source account after fees, PRNG seed, event encoding.

**No-go:** if any gate is red at 18:00, run `ocean.sh block` with the numbers, commit, tell Raj, and stop. Do not lower a gate, swap transactions, or start another idea. The backup is his decision.

## 7. Later sprints

After step 1 of Sprint 0, tracks C to G run beside it, working from `sample-report.json`. A and B continue from Sprint 0 code. Tests come first in each sprint, and every sprint ends with:

```bash
cargo fmt --all --check && cargo clippy --workspace --all-targets --locked -- -D warnings && cargo test --workspace --locked
```

### Sprint 1 (A): any contract, last 7 days
- **Files:** `crates/bt-ledger/**`, `fixtures/**`. **Needs:** Sprint 0. **Parallel with:** 2 to 6.
- **Tasks:** event discovery with paging, RPC failover and backoff; opportunistic discovery; `--scan`; rules 1 to 6 with limits; cache; an RPC `getLedgers` source for testnet; the `fixtures/comet-theft` capture: 36 thefts plus the 20 successful pool transactions before ledger 64112340, entries stored once by hash, under 5 MB.
- **Tests:** archive key for ledgers 64112891 and 66221405; one test per rebuild rule on small synthetic ledgers; empty pages do not end paging; HTTP 429 and non-JSON replies retry; missing entry gives `Unknown`.
- **Accept:** `backtest check` on the Comet pool, the Blend pool above, and three more active mainnet contracts chosen from recent ledgers. Each prints a match rate, coverage and reasons for every unknown. Target: at least 90% matched, under 3 minutes for 50 transactions. Record actual figures in the README, whatever they are.

### Sprint 2 (B): engine
- **Files:** `crates/bt-engine/**`. **Needs:** Sprint 0. **Parallel with:** 1, 3 to 6.
- **Tasks:** `CodeChoice::Replace`; missing-key loop; failure kinds; PRNG label; run captures on a thread pool (the host is not `Send`: one host per task).
- **Tests:** self-replacement (same WASM through the upload path) gives `Matched` for the whole theft capture; a contract nested two calls deep is replaced; new code reading a new key fills it; missing signature gives kind `Auth`; Protocol 28 gives `UnsupportedProtocol`.
- **Accept:** `cargo test -p bt-engine --release` passes offline.

### Sprint 3 (C): comparison and report
- **Files:** `crates/bt-report/**`. **Needs:** `bt-types`. **Parallel with:** all.
- **Tasks:** section 4.5; verdict priority; JSON and Markdown output; deterministic report id; token decimals and symbols where known, raw integers otherwise.
- **Tests:** one per verdict and change kind; an added event alone is `EventsOnly`; a one-unit balance difference is `Changed` and grouped as rounding; i128 extremes; the same input twice gives identical bytes.
- **Accept:** `cargo test -p bt-report` passes; the Markdown for `sample-report.json` matches its snapshot.

### Sprint 4 (D): CLI and local server
- **Files:** `crates/bt-cli/**` except `src/bin/sprint0.rs`. **Needs:** `bt-types` to start, 1 to 3 to finish.
- **Tasks:** the five commands; progress on stderr and report on stdout; `--json`, `--md`, `--limit`, `--from`, `--to`, `--scan`, `--network`; exit codes. `serve` binds `127.0.0.1`, serves the built page, and offers `POST /api/run` (contract ID plus uploaded WASM up to 256 KB or a code hash), `GET /api/run/:id`, one job at a time.
- **Tests:** bad ID, missing file, asset contract and unreachable network each give one clear line and the right exit code; `demo` works with the network disabled.
- **Accept:** `backtest demo` ends with:
```
Theft: 36 of 36 rejected by the new code. USDC taken: 717,518.9234092 -> 0
```
  It also prints matched, rounding, material and failing counts for the 20 ordinary transactions, as measured. `backtest run <COMET_POOL> --new fixtures/wasm/comet-v1.1.0.wasm` exits 1 and lists `gulp` callers under newly failing.

### Sprint 5 (E): web page
- **Files:** `web/**`. **Needs:** `sample-report.json`; real reports to finish.
- **Tasks:** the section 1 walkthrough; verdict filters; account table; transaction detail with explorer links; limits stated on the page; a "run your own" panel that is live under `serve` and shows the command on the public site; keyboard use, 375 px layout, light and dark.
- **Tests:** Playwright through `bunx`: the walkthrough on real report files; page totals equal the JSON totals.
- **Accept:** `cd web && bun install --frozen-lockfile && bun run build && bun run test` passes. The static build is deployed to Vercel and opens in a signed-out browser.

### Sprint 6 (F): testnet upgrade gate
- **Files:** `contracts/**`, `scripts/testnet.sh`, `docs/TESTNET.md`. **Needs:** nothing to start; Sprints 1 and 4 for the final run.
- **Contracts** (`soroban-sdk` 30.1.0; testnet runs Protocol 30 [V]):
  - `registry`: `__constructor(reporter: Address)`; `publish(target: Address, new_wasm: BytesN<32>, report: Report)` with `reporter.require_auth()`; `get(target, new_wasm) -> Option<Report>`. `Report { id: BytesN<32>, old_wasm: BytesN<32>, matched: u32, changed: u32, newly_failing: u32, unknown: u32, uri: String }`. A published report cannot be overwritten.
  - `gated-example`: `__constructor(admin, registry)`; `upgrade(new_wasm)` needs admin auth **and** a report for its own address and that hash, else `Error::NoReport`; a small `deposit`/`withdraw` ledger so it has history; v2 changes a rounding rule.
- **Tests:** upgrade without a report fails; with a report for another hash or another contract fails; with the right one succeeds; only the reporter can publish; no overwrite.
- **Accept:** `scripts/testnet.sh` creates throwaway testnet keys on the build volume, deploys, makes 10 calls, shows the refused upgrade, runs `backtest run --network testnet`, publishes, upgrades, and writes contract IDs and hashes to `docs/TESTNET.md`. Keys never enter the repo and are never used on mainnet.
- **State the trust:** the registry proves that the named reporter published a report with this id. It does not prove the report is right; anyone can rerun it and compare the id.

### Sprint 7 (G): CI, packaging, README
- **Files:** `.github/**`, `README.md`, `./backtest`, `scripts/**` except the two above, `docs/ARCHITECTURE.md`, `LICENSE`, `NOTICE`. **Needs:** 4 to finish.
- **Tasks:** CI with parallel jobs for lint, tests, contracts, web and an offline `demo`; release job for macOS arm64 and Linux x86_64 and arm64; `./backtest` runs a matching release binary after checking its sha256, else `cargo run --release --locked`; a GitHub Actions example that comments the report on a pull request.
- **Licence:** Apache-2.0 for this code. Comet is AGPL-3.0: in `NOTICE`, give its licence, source URL and commit `b3a2d827ed6c158341f8e67ea91eb3b0395d3871` for the bundled v1.1.0 WASM.
- **Accept:** CI is green, and in a new clone in an empty folder `./backtest demo` prints the Sprint 4 line.

### Sprint 8: integrate, harden, freeze
- **Owner:** lead session. **Needs:** all.
- Generate and commit the live 7-day Comet report; put it on the site. Review for dead code, vague errors, `unwrap` on outside data, oversized files. Check every README number against a file or command. Time a fresh clone.

## 8. Schedule and cut order

| By (IST) | Gate |
|---|---|
| Mon 28 Dec 18:00 | Sprint 0 go or no-go |
| Mon 28 Dec 22:00 | Full loop live on a public URL: theft capture, both versions, report page |
| Tue 29 Dec 08:00 | DoraHacks draft text ready in the internal folder |
| Tue 29 Dec 15:00 | Feature freeze; fresh-clone run passes |
| Tue 29 Dec 21:00 | Ready to submit |
| **Wed 30 Dec 01:30** | **Deadline** (29 Dec 20:00 UTC) |

Order of work: Sprint 0; then 1, 2 and 3 with a static Sprint 5 page for the 22:00 gate; then 4, 6, 7, 8.

**Cut in this order when late:**
1. Pull request comment example
2. Linux arm64 binary
3. `POST /api/run` under `serve` (the CLI still takes any contract)
4. Event fallback for non-standard balances
5. `--scan` beyond 1,000 ledgers
6. `NewlyPassing` analysis (report original failures as unknown)
7. Gated example's testnet replay (keep the registry, the refusal and the accepted upgrade)

**Never cut:** the original-code match, unknowns shown with reasons, any contract ID from the CLI, the offline demo, the theft on both versions, tests and CI.

## 9. Submission requirements

- One command from a fresh clone: `./backtest demo`. No wallet, key or account.
- README, in order: what it does; the command and its real output; public URL; how it works in five lines; results table with match rates, including poor ones; testnet contract IDs and transaction hashes; the theft hashes; limits; tests and layout.
- Limits to state: testnet contracts, not audited; each transaction is replayed alone; default discovery misses failed and silent calls; Protocols 27 and 30 only; migrations are not run; unknowns are not passes; a clean report is not proof of safety.
- Do not claim to be the first replay tool. The claim is: a contract's recent history against new code, with the affected accounts listed.
- Code quality carries 20 of 100 points: small modules, typed errors, no warnings, tests that would fail if the rule were wrong, commits that explain themselves.
- Strategy, competitor notes and form answers stay in `~/Projects/soroban-backtest-internal/`.

## 10. Only Raj can do

1. Decide what happens on a no-go.
2. Make the repo public (before the 21:00 gate; judges and `./backtest` downloads need it).
3. Submit on DoraHacks, and complete identity and tax steps if a prize is awarded.
4. Log in to Vercel, if the CLI on this Mac is not already signed in. If it is not, finish everything else and ask once.
5. Keep the SSD plugged in and the Mac awake.
6. Approve any spending. The plan needs none: testnet funds are free, and mainnet is only read.
