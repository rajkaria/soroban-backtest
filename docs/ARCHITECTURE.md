# How it works

Backtest answers one question: if this contract had been running other code, what
would its past transactions have done? It rebuilds the state each transaction
saw, runs it on the original code to prove the rebuild is right, then runs it
again with the new code in place.

```
find transactions ──► rebuild state ──► run original ──► equals the chain? ──► run new ──► compare
   bt-ledger            bt-ledger        bt-engine          bt-cli            bt-engine   bt-report
                                                              │
                                                              └─ no: "not judged", with the reason
```

## Crates

| Crate | Does | Knows nothing about |
|---|---|---|
| `bt-types` | Shared data: a capture, a run's outcome, a report. The traits between crates | Networks, hosts |
| `bt-ledger` | Reads public ledgers and RPC, finds calls, rebuilds state | Running code |
| `bt-engine` | Runs one capture in the Soroban host of its protocol | Where state came from |
| `bt-report` | Compares two runs, names the accounts, writes JSON and Markdown | Both of the above |
| `bt-cli` | The commands, the bundled demo, the local server | |

Two protocols are supported, 27 and 30. Each needs its own release of the host,
and each release brings its own XDR types. The adapter is one source file,
`bt-engine/src/adapter.rs`, compiled once per host. XDR crosses crate boundaries
as bytes, so the two sets of types never meet.

## Finding transactions

`getEvents` gives the ledgers in which the contract, or a contract it called,
emitted something, over the seven days RPC servers keep. Each of those ledgers is
then read whole from the public archive, which adds failed and silent calls that
happen to share a ledger. `--scan` reads every ledger in a range instead. A
report always says which of the two was done.

## Rebuilding state

The archive records what each transaction changed, not what it read. For each
entry in a transaction's footprint, the first rule that gives a value wins:

1. The transaction's own metadata records the value before it changed.
2. Another transaction in the same ledger changed the entry.
3. Today's value is older than the ledger, so it was already in place.
4. Every change records when the one before it happened. Follow that trail back.
5. Read the ledgers around the transaction for a change that shows the value.
6. The entry does not exist today and nothing nearby created or removed it: it is
   assumed absent. An entry restored from the archive later is assumed unchanged,
   because an archived entry cannot be written.

Rule 6 is an assumption. The row lists it, and the next step tests it.

## The check that makes a verdict possible

The original code must reproduce the chain exactly before the new code is judged:

- For a success, the hash of the return value and all events equals the hash in
  the transaction's result, and every entry written has the same final value.
- For a failure, the replay fails too, with the same error where one is recorded.

If assumed values are involved and the check fails, the surrounding ledgers are
searched for them and the check runs again. If it still fails, the transaction is
"not judged". It is never counted as a pass.

## Running the new code

The engine puts the new code under the target's address wherever it is called,
however deep, and leaves every other contract alone. The run may read entries the
original never touched. Those are looked up by the same rules and the run is
repeated until nothing is missing.

Recorded signatures are enforced. If the new code asks for a signature nobody
gave, the call fails and the report says that the user might have signed it.

The run keeps the transaction's own instruction limit, except that work
validators do not charge for, such as compiling code they already hold, is not
counted. New code that needs more than the transaction declared is flagged, not
failed: a wallet would have simulated the call again and declared more.

## Comparing

| Verdict | Meaning |
|---|---|
| Same result | Same return value, events and writes |
| Changed | Both succeed. Labelled by the most serious difference: balances, stored data, return value, events only |
| Newly failing | Succeeded on the original code, fails on the new code |
| Newly passing | The reverse |
| Not judged | The check above failed, or could not be made. The reason is given |

Balance changes are *rounding* when every account's difference is at most 0.01%
of what moved, and *material* otherwise. Balances come from the token entries
written; for tokens that store balances in their own way, from transfer events,
and the row says so.

A report contains nothing that depends on when or where it ran, so the same input
gives the same bytes, and its sha256 can stand for it. `contracts/registry`
stores that ID on chain and `contracts/gated-example` refuses to upgrade without
one: see [TESTNET.md](TESTNET.md) for a run and for what it does not prove.

## The local server

`backtest serve` listens on 127.0.0.1 only. It refuses requests for any other
host name and accepts only JSON bodies, so another website open in the same
browser cannot start a replay. It runs one replay at a time and takes WASM files
up to 256 KB.

## What a replay cannot tell you

- Each transaction is replayed alone. If the new code would have left a different
  balance on Monday, Tuesday's transaction still sees the real Monday.
- Migration calls are not run, so code that needs one will fail in the replay.
- People react to code. Other callers, other amounts and new attacks are not in
  the past.
