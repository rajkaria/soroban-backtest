# Backtest

Before you upgrade a Stellar contract, run the new code against the real transactions the old code handled, and see whose outcome changes.

Backtest finds a contract's recent calls on the public network, rebuilds the state each one saw, and runs it twice: on the original code and on yours. It then lists the accounts whose balance, result or stored data comes out differently, and the calls that would now fail.

**Who it is for:** the engineer or multisig signer who has to approve a contract upgrade. Tests cover the cases your team thought of; Backtest covers the calls your users really made.

## How to run

From a clone of this repository:

```bash
./backtest demo
```

No wallet, key, account or network needed. It replays 56 real mainnet calls to the Comet BLND/USDC pool: the 36 that took 717,518.92 USDC on 25 August 2026, and the 20 successful calls just before them, the last of which is the attacker setting up. The new code is Comet v1.1.0, the release with the fix.

```
Comet BLND/USDC pool, 25 August 2026. Original code v1.0.0, new code v1.1.0.
Each transaction is replayed alone, from the state it really saw.

Earlier calls: 20 replayed; 15 same, 0 rounding, 0 material, 4 events only, 0 other changes, 0 newly failing, 1 not judged.
Theft: 36 replayed; 0 same, 0 rounding, 0 material, 0 events only, 0 other changes, 36 newly failing, 0 not judged.

Theft: 36 of 36 rejected by the new code. USDC taken: 717,518.9234092 -> 0
```

Then try any contract:

```bash
./backtest check <CONTRACT_ID>
```

```bash
./backtest run <CONTRACT_ID> --new <file.wasm>
```

| Command | Does |
|---|---|
| `demo` | Replays the bundled theft, offline |
| `check <ID>` | Replays on the original code only and prints how much of it reproduces the chain |
| `run <ID> --new <file.wasm>` | Original code against new code |
| `run <ID> --new-hash <hex>` | The same, with code already uploaded to the network |
| `serve` | The web page on localhost, with replays of any contract |

`--json` and `--md` print the full report. `--from`, `--to`, `--limit` and `--network testnet` choose what to replay; `--scan` reads every ledger, which also finds failed and silent calls. Exit codes: 0 no differences, 1 changed or newly failing, 2 usage error, 3 network or data error, 4 nothing could be judged.

**See it in a browser:** <https://soroban-backtest.vercel.app>

## How it works

1. Find the contract's calls through RPC events, then read their ledgers whole from the public archive.
2. Rebuild every entry each call read, from ledger metadata, as it was at that moment.
3. Run the original code. The result hash and every written entry must equal the chain's, or the call is reported as *not judged*.
4. Put the new code under the same address, however deep the call is nested, and run again with the recorded signatures.
5. Compare results, events, storage and balances, and name the accounts.

[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) has the details.

## How well does it replay?

Measured on 28 December 2026. "Reproduced" means the original code gave exactly what the chain recorded. Nothing else is judged.

| Contract | Calls | Reproduced | Time | Not judged because |
|---|---|---|---|---|
| Blend pool `CAJJZSGM…XBXBD` | 50 | 50 | 19 s | |
| Comet BLND/USDC pool `CAS3FL6T…RVEAM` | 35, all it had in 7 days | 35 | 19 s | |
| `CBAKAZUE…NIQWAO` | 50 | 50 | 8 s | |
| `CCSPXH3T…GESW7YF` | 50 | 50 | 6 s | An earlier run that day had 49: 1 ran out of a declared resource limit |
| `CA526Y2N…PHDXUSG` | 50 | 50 | 10 s | |
| The bundled theft capture | 56 | 55 | offline | 1 read an entry that has since expired |

The last three live contracts are the busiest ones with replaceable code in a sample of recent ledgers. Before the rest was built, a fixed list of 50 ordinary calls and the 36 thefts had to reproduce exactly: `cargo run --release -p bt-cli --bin sprint0`, with the list in [fixtures/sprint0.json](fixtures/sprint0.json).

## Refusing an upgrade that has no report

`contracts/registry` stores the ID of a published report. `contracts/gated-example` refuses to upgrade to code that has none. Both ran on testnet, including the refusal and the upgrade that was then accepted: [docs/TESTNET.md](docs/TESTNET.md) has the contract IDs, the transactions, and what this does not prove.

## In a pull request

[docs/examples/backtest-pr.yml](docs/examples/backtest-pr.yml) comments the report on every pull request that changes a contract.

## The theft

36 calls between ledgers 64112340 and 64112891 by [`GCENJ4XB…GHWYHC`](https://stellar.expert/explorer/public/account/GCENJ4XBLXCPENO7HOIKD2DBAOBUOFZWS2DRHMCCDKC3PQYNSSGHWYHC) took 717,518.9234092 USDC from the pool. The first is [`41c898a1…`](https://stellar.expert/explorer/public/tx/41c898a15b13658d45cb8fbef2e5d93f69a501c5093cb4c0296205d69e2fc622), the last [`2f3ed260…`](https://stellar.expert/explorer/public/tx/2f3ed260643aa58f53875ead36f51e9aecb647ba13c75a5aafd6173668ef2d1d); all 36 are in [fixtures/sprint0.json](fixtures/sprint0.json). On v1.1.0 each one stops with `ErrSameToken`.

That is what the fix would have done to these exact calls. It says nothing about what the attacker would have tried instead.

## Limits

- Each transaction is replayed alone, from its own recorded state. Effects do not carry over to later transactions.
- The default search misses failed and silent calls in ledgers it did not read. The report says so; `--scan` finds them.
- Only ledgers of Protocols 27 and 30 can be replayed.
- Migration calls are not run.
- "Not judged" is not a pass, and a clean report is not proof of safety.
- The contracts are testnet examples. They are not audited.

## Working on it

```
crates/bt-types     shared data and traits
crates/bt-ledger    archive, RPC, finding calls, rebuilding state
crates/bt-engine    running a call in the host of its protocol
crates/bt-report    comparing runs, JSON and Markdown
crates/bt-cli       commands, demo, local server
contracts/          registry and gated example, for testnet
web/                the page, also embedded in the binary
fixtures/           real transactions and the two Comet releases
```

```bash
scripts/verify.sh
```

runs format, lints and the Rust tests, none of which need the network. Contracts: `cd contracts && cargo test`. Page: `cd web && bun install && bun run build && bun run test`.

Rust 1.92 or later is needed to build. `./backtest` uses a release binary when there is one for your machine and its checksum matches, and builds from source otherwise. That first build took 8 min 37 s from a fresh clone on a busy M1 Mac with two build jobs; after that the demo takes seconds.

## Licence

Apache-2.0. The two bundled Comet releases are AGPL-3.0 test data: see [NOTICE](NOTICE).
