//! The go or no-go check: replay must reproduce the chain exactly.
//!
//! G1 replays 50 ordinary transactions on their original code, G2 the 36 thefts
//! of 25 August 2026 on Comet v1.0.0, and G3 the same thefts on v1.1.0.
//! The transaction list is chosen by rule and stored before anything runs:
//! `sprint0 select` writes `fixtures/sprint0.json`; `sprint0` replays it.

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::path::Path;
use std::process::ExitCode;

use bt_cli::replay::{run_filled, run_original, Matched};
use bt_ledger::{default_cache_dir, DiskCache, Ledgers, Network};
use bt_types::{CodeChoice, Discovery, StateRebuild, TxRef};
use futures::stream::{self, StreamExt};
use serde::{Deserialize, Serialize};
use stellar_xdr::{
    HostFunction, LedgerEntry, LedgerEntryChange, LedgerEntryData, LedgerKey, Limits, ReadXdr,
    ScAddress, ScVal,
};

const POOL: &str = "CAS3FL6TLZKDGGSISDBWGGPXT3NRR4DYTZD7YOD3HMYO6LTJUVGRVEAM";
const BLEND: &str = "CAJJZSGMMM3PD7N33TAPHGBUGTB43OC73HVIK2L2G6BNGGGYOSSYBXBD";
const USDC: &str = "CCW67TSZV3SSS2HXMBQ5JFGCKJNXKZM7UQUWUZPUTHXSTZLEO7SJMI75";
const ATTACKER: &str = "GCENJ4XBLXCPENO7HOIKD2DBAOBUOFZWS2DRHMCCDKC3PQYNSSGHWYHC";
const THEFT_LEDGERS: std::ops::Range<u32> = 64_112_340..64_112_892;
const LIST: &str = "fixtures/sprint0.json";
const FIXED: &str = "fixtures/wasm/comet-v1.1.0.wasm";
const STOLEN: i128 = 7_175_189_234_092;
const PER_CONTRACT: usize = 25;
const SEARCH_LEDGERS: u32 = 120_000;
const PARALLEL: usize = 4;

#[derive(Serialize, Deserialize)]
struct Selection {
    pool: Vec<TxRef>,
    blend: Vec<TxRef>,
    thefts: Vec<TxRef>,
}

type Failure = Box<dyn Error>;

/// The newest successful calls to a contract, by events and the ledgers that held them.
///
/// A quiet contract has fewer than that in the week RPC keeps. The rest come from
/// following its storage back: each stored value names the ledger that wrote it.
async fn newest_successes(ledgers: &Ledgers, contract: &str) -> Result<Vec<TxRef>, Failure> {
    let tip = ledgers.rpc().tip().await?;
    let found = ledgers
        .find(contract, tip - SEARCH_LEDGERS..tip, PER_CONTRACT * 4)
        .await?;
    let mut chosen = Vec::new();
    for tx in found.txs.into_iter().rev() {
        let view = ledgers.ledger(tx.ledger).await?;
        if view.txs[tx.apply_index as usize].succeeded() {
            chosen.push(tx);
        }
        if chosen.len() == PER_CONTRACT {
            break;
        }
    }
    if let Some(oldest) = chosen.iter().map(|tx| tx.ledger).min() {
        if chosen.len() < PER_CONTRACT {
            follow_storage_back(ledgers, contract, oldest, &mut chosen).await?;
        }
    }
    chosen.sort();
    Ok(chosen)
}

/// Adds successful calls from ledgers before `from`, newest first, until there are enough.
async fn follow_storage_back(
    ledgers: &Ledgers,
    contract: &str,
    from: u32,
    chosen: &mut Vec<TxRef>,
) -> Result<(), Failure> {
    let owner = address(contract)?;
    let mut last_change: BTreeMap<LedgerKey, u32> = BTreeMap::new();
    let mut seq = from;
    loop {
        let view = ledgers.ledger(seq).await?;
        let operations = view.txs.iter().flat_map(|tx| &tx.operations);
        for change in operations.flat_map(|changes| changes.iter()) {
            let LedgerEntryChange::State(entry) = change else {
                continue;
            };
            let owned =
                matches!(&entry.data, LedgerEntryData::ContractData(d) if d.contract == owner);
            if owned && entry.last_modified_ledger_seq < seq {
                last_change.insert(entry.to_key(), entry.last_modified_ledger_seq);
            }
        }
        let earlier = last_change.values().copied().filter(|l| *l < seq).max();
        seq = earlier.ok_or("the contract's storage has no earlier change")?;
        let found = ledgers.scan(contract, seq..seq + 1, usize::MAX).await?;
        let view = ledgers.ledger(seq).await?;
        for tx in found.txs.into_iter().rev() {
            if view.txs[tx.apply_index as usize].succeeded() {
                chosen.push(tx);
            }
            if chosen.len() == PER_CONTRACT {
                return Ok(());
            }
        }
    }
}

fn address(id: &str) -> Result<ScAddress, Failure> {
    id.parse().map_err(|_| format!("bad address {id}").into())
}

/// `swap_exact_amount_in(USDC, .., USDC, ..)` appears anywhere in the call tree.
fn swaps_usdc_for_itself(ledger_tx: &bt_ledger::TxView, usdc: &ScAddress) -> bool {
    ledger_tx.events.iter().any(|event| {
        let stellar_xdr::ContractEventBody::V0(body) = &event.body;
        let is_swap = body
            .topics
            .iter()
            .any(|t| matches!(t, ScVal::Symbol(s) if s.0.as_slice() == b"swap"));
        let ScVal::Map(Some(fields)) = &body.data else {
            return false;
        };
        let token = |name: &[u8]| {
            fields.0.iter().any(|f| {
                matches!(&f.key, ScVal::Symbol(s) if s.0.as_slice() == name)
                    && matches!(&f.val, ScVal::Address(a) if a == usdc)
            })
        };
        is_swap && token(b"token_in") && token(b"token_out")
    })
}

async fn thefts(ledgers: &Ledgers) -> Result<Vec<TxRef>, Failure> {
    let usdc = address(USDC)?;
    let found = ledgers.scan(POOL, THEFT_LEDGERS, usize::MAX).await?;
    let mut chosen = Vec::new();
    let mut by_attacker = 0;
    for tx in found.txs {
        let view = ledgers.ledger(tx.ledger).await?;
        let recorded = &view.txs[tx.apply_index as usize];
        if recorded.source().as_deref() == Some(ATTACKER) && recorded.succeeded() {
            by_attacker += 1;
            if swaps_usdc_for_itself(recorded, &usdc) {
                chosen.push(tx);
            }
        }
    }
    eprintln!(
        "attacker: {by_attacker} successful pool calls, {} thefts",
        chosen.len()
    );
    Ok(chosen)
}

async fn select(ledgers: &Ledgers) -> Result<(), Failure> {
    let selection = Selection {
        pool: newest_successes(ledgers, POOL).await?,
        blend: newest_successes(ledgers, BLEND).await?,
        thefts: thefts(ledgers).await?,
    };
    eprintln!(
        "chose {} pool, {} blend, {} thefts",
        selection.pool.len(),
        selection.blend.len(),
        selection.thefts.len()
    );
    std::fs::write(LIST, serde_json::to_string_pretty(&selection)? + "\n")?;
    Ok(())
}

/// The pool's USDC balance in a stored entry.
fn pool_usdc(entry: Option<&Vec<u8>>) -> Option<i128> {
    let entry = LedgerEntry::from_xdr(entry?, Limits::none()).ok()?;
    let LedgerEntryData::ContractData(data) = entry.data else {
        return None;
    };
    let ScVal::Map(Some(fields)) = data.val else {
        return None;
    };
    fields.0.iter().find_map(|f| match (&f.key, &f.val) {
        (ScVal::Symbol(s), ScVal::I128(v)) if s.0.as_slice() == b"amount" => Some(v.into()),
        _ => None,
    })
}

/// USDC that left the pool in a matched replay.
fn usdc_outflow(run: &Matched) -> Result<i128, Failure> {
    let (pool, usdc) = (address(POOL)?, address(USDC)?);
    let is_balance = |key: &[u8]| match LedgerKey::from_xdr(key, Limits::none()) {
        Ok(LedgerKey::ContractData(k)) => {
            k.contract == usdc
                && matches!(&k.key, ScVal::Vec(Some(parts))
                    if matches!(parts.0.as_slice(), [ScVal::Symbol(s), ScVal::Address(a)]
                        if s.0.as_slice() == b"Balance" && *a == pool))
        }
        _ => false,
    };
    let before = run.capture.entries.iter().find(|e| is_balance(&e.key));
    let after = run.original.writes.iter().find(|w| is_balance(&w.key));
    let before =
        pool_usdc(before.and_then(|e| e.entry.as_ref())).ok_or("no pool balance before")?;
    let after = pool_usdc(after.and_then(|w| w.value.as_ref())).ok_or("no pool balance after")?;
    Ok(before - after)
}

async fn replay_all(
    ledgers: &Ledgers,
    contract: &str,
    txs: &[TxRef],
) -> Vec<(TxRef, Result<Matched, String>)> {
    let mut done: Vec<_> = stream::iter(txs.to_vec())
        .map(|tx| async move {
            let result = match ledgers.capture(contract, &tx).await {
                Err(reason) => Err(format!("{reason:?}")),
                Ok(capture) => run_original(ledgers, capture)
                    .await
                    .map_err(|(reason, _)| format!("{reason:?}")),
            };
            if let Err(reason) = &result {
                eprintln!("{} {}: {reason}", tx.ledger, hex::encode(tx.hash));
            }
            (tx, result)
        })
        .buffer_unordered(PARALLEL)
        .collect()
        .await;
    done.sort_by_key(|(tx, _)| *tx);
    done
}

fn pass(ok: bool) -> &'static str {
    if ok {
        "PASS"
    } else {
        "FAIL"
    }
}

/// How each function fared, to spot what a mismatch has in common.
fn print_functions(runs: &[(TxRef, Result<Matched, String>)]) {
    let mut names: BTreeMap<String, usize> = BTreeMap::new();
    for run in runs.iter().filter_map(|(_, r)| r.as_ref().ok()) {
        let function = HostFunction::from_xdr(&run.capture.tx.host_function, Limits::none());
        let name = match function {
            Ok(HostFunction::InvokeContract(call)) => call.function_name.0.to_utf8_string_lossy(),
            _ => "other".into(),
        };
        *names.entry(name).or_default() += 1;
    }
    eprintln!("matched calls: {names:?}");
}

async fn check(ledgers: &Ledgers) -> Result<bool, Failure> {
    let list = std::fs::read_to_string(LIST)
        .map_err(|e| format!("cannot read {LIST}: {e}; run `sprint0 select` first"))?;
    let list: Selection = serde_json::from_str(&list)?;

    let theft_runs = replay_all(ledgers, POOL, &list.thefts).await;
    let matched: Vec<&Matched> = theft_runs
        .iter()
        .filter_map(|(_, r)| r.as_ref().ok())
        .collect();
    let mut stolen = 0;
    for run in &matched {
        stolen += usdc_outflow(run)?;
    }

    // The entry point validators use must agree with the one Backtest uses.
    let mut enforcing_agrees = 0;
    for run in &matched {
        let enforced = bt_engine::run_enforcing(&run.capture)?;
        enforcing_agrees += usize::from(enforced.result_hash == run.original.result_hash);
    }

    let wasm = std::fs::read(FIXED)?;
    let fixed = CodeChoice::Replace {
        contract: POOL.into(),
        wasm,
    };
    let mut still_succeed = 0;
    let mut unjudged = list.thefts.len() - matched.len();
    let mut errors = BTreeSet::new();
    for run in &matched {
        match run_filled(ledgers, &mut run.capture.clone(), &fixed).await {
            Err(reason) => {
                unjudged += 1;
                eprintln!("v1.1.0: {reason:?}");
            }
            Ok(outcome) => match outcome.result {
                Ok(_) => still_succeed += 1,
                Err(failure) => {
                    errors.insert(failure.message);
                }
            },
        }
    }
    eprintln!("v1.1.0 rejects the thefts with: {errors:?}");

    let mut ordinary = replay_all(ledgers, POOL, &list.pool).await;
    ordinary.extend(replay_all(ledgers, BLEND, &list.blend).await);
    print_functions(&ordinary);
    let exact = ordinary.iter().filter(|(_, r)| r.is_ok()).count();

    let g1 = exact == 2 * PER_CONTRACT && ordinary.len() == 2 * PER_CONTRACT;
    let g2 = matched.len() == 36 && list.thefts.len() == 36 && stolen == STOLEN;
    let g3 = still_succeed == 0 && unjudged == 0;
    let usdc = format!("{}.{:07}", stolen / 10_000_000, stolen % 10_000_000);
    println!(
        "enforcing agrees    {enforcing_agrees}/{}  {}",
        matched.len(),
        pass(enforcing_agrees == matched.len())
    );
    println!(
        "G1 original match   {exact}/{}  {}",
        ordinary.len(),
        pass(g1)
    );
    println!(
        "G2 theft on v1.0.0  {}/{}  {usdc} USDC  {}",
        matched.len(),
        list.thefts.len(),
        pass(g2)
    );
    println!(
        "G3 theft on v1.1.0  {still_succeed}/{} succeed  {}",
        list.thefts.len(),
        pass(g3)
    );
    let go = g1 && g2 && g3 && enforcing_agrees == matched.len();
    println!("{}", if go { "GO" } else { "NO-GO" });
    Ok(go)
}

#[tokio::main]
async fn main() -> ExitCode {
    let run = async {
        if !Path::new(FIXED).exists() {
            return Err("run this from the repository root".into());
        }
        let ledgers = Ledgers::open(Network::Mainnet, DiskCache::new(default_cache_dir()))?;
        if std::env::args().nth(1).as_deref() == Some("select") {
            select(&ledgers).await.map(|()| true)
        } else {
            check(&ledgers).await
        }
    };
    match run.await {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            let error: Failure = error;
            eprintln!("error: {error}");
            ExitCode::from(3)
        }
    }
}
