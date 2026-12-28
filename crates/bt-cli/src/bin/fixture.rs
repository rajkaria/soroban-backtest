//! Builds `fixtures/comet-theft.json`, the capture behind `backtest demo`.
//!
//! It holds the 36 thefts listed in `fixtures/sprint0.json` and the 20
//! successful pool calls before them, with every entry both versions read.

use std::error::Error;
use std::process::ExitCode;

use bt_cli::demo::{Offline, FIRST_THEFT_LEDGER};
use bt_cli::pipeline::replay_capture;
use bt_cli::replay::{run_filled, run_original};
use bt_ledger::{default_cache_dir, DiskCache, Ledgers, Network};
use bt_types::{
    read_bundle, write_bundle, Capture, CodeChoice, StateRebuild, TxRef, UnknownReason, Verdict,
};
use serde::Deserialize;

const POOL: &str = "CAS3FL6TLZKDGGSISDBWGGPXT3NRR4DYTZD7YOD3HMYO6LTJUVGRVEAM";
const ORDINARY: usize = 20;
/// Ledgers read per step while looking for earlier calls.
const STEP: u32 = 256;
/// These calls are months old, so busy accounts have changed many times since.
const LEDGERS_AHEAD: u32 = 8_192;
const CHANGES_BACK: u32 = 20_000;
const LIST: &str = "fixtures/sprint0.json";
const FIXED: &str = "fixtures/wasm/comet-v1.1.0.wasm";
const OUT: &str = "fixtures/comet-theft.json";

type Failure = Box<dyn Error>;

#[derive(Deserialize)]
struct Selection {
    thefts: Vec<TxRef>,
}

/// The newest successful pool calls before the theft, by reading every ledger.
async fn ordinary(ledgers: &Ledgers) -> Result<Vec<TxRef>, Failure> {
    let mut chosen: Vec<TxRef> = Vec::new();
    let mut end = FIRST_THEFT_LEDGER;
    while chosen.len() < ORDINARY {
        let start = end - STEP;
        let found = ledgers.scan(POOL, start..end, usize::MAX).await?;
        for tx in found.txs.into_iter().rev() {
            let view = ledgers.ledger(tx.ledger).await?;
            if view.txs[tx.apply_index as usize].succeeded() && chosen.len() < ORDINARY {
                chosen.push(tx);
            }
        }
        eprintln!("{} calls found back to ledger {start}", chosen.len());
        end = start;
    }
    chosen.sort();
    Ok(chosen)
}

/// A capture, and why it cannot be judged if its replay does not match the chain.
async fn capture(
    ledgers: &Ledgers,
    tx: TxRef,
    fixed: &CodeChoice,
) -> Result<(Capture, Option<UnknownReason>), Failure> {
    let name = hex::encode(tx.hash);
    let capture = ledgers.capture(POOL, &tx).await;
    let capture = capture.map_err(|e| format!("{name}: {e:?}"))?;
    let mut capture = match run_original(ledgers, capture).await {
        Ok(matched) => matched.capture,
        // Kept: leaving a call out because it does not replay would flatter the tool.
        Err((reason, Some(replay))) => return Ok((replay.capture, Some(reason))),
        Err((reason, None)) => return Err(format!("{name}: {reason:?}").into()),
    };
    // Adds the entries only the new code reads.
    let run = run_filled(ledgers, &mut capture, fixed).await;
    run.map_err(|e| format!("{name} on v1.1.0: {e:?}"))?;
    Ok((capture, None))
}

async fn build() -> Result<(), Failure> {
    let list: Selection = serde_json::from_slice(&std::fs::read(LIST)?)?;
    let fixed = CodeChoice::Replace {
        contract: POOL.into(),
        wasm: std::fs::read(FIXED)?,
    };
    let mut ledgers = Ledgers::open(Network::Mainnet, DiskCache::new(default_cache_dir()))?;
    ledgers.search_further(LEDGERS_AHEAD, CHANGES_BACK);
    let mut txs = ordinary(&ledgers).await?;
    txs.extend(list.thefts);
    // One at a time: values found for one call often settle the next.
    let mut captures = Vec::with_capacity(txs.len());
    let mut not_judged = Vec::new();
    for (i, tx) in txs.iter().enumerate() {
        let (capture, reason) = capture(&ledgers, *tx, &fixed).await?;
        captures.push(capture);
        eprintln!("captured {} of {}", i + 1, txs.len());
        if let Some(reason) = &reason {
            eprintln!("not judged: {} {reason:?}", hex::encode(tx.hash));
        }
        not_judged.push(reason);
    }
    let bytes = write_bundle(&captures)?;

    // The file must be complete: replays give the same verdicts with no network.
    let rows = txs.into_iter().zip(read_bundle(&bytes)?).zip(not_judged);
    for ((tx, capture), expected) in rows {
        let row = replay_capture(&Offline, tx, capture, Some(&fixed)).await?;
        let found = match row.verdict.verdict {
            Verdict::Unknown(reason) => Some(reason),
            _ => None,
        };
        if found != expected {
            return Err(format!("{} offline: {found:?}", hex::encode(tx.hash)).into());
        }
    }
    std::fs::write(OUT, &bytes)?;
    println!("{OUT}: {} captures, {} bytes", captures.len(), bytes.len());
    Ok(())
}

#[tokio::main]
async fn main() -> ExitCode {
    match build().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}
