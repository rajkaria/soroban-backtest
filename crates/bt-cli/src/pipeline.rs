//! From a list of transactions to a report.

use bt_ledger::Ledgers;
use bt_report::{judge, unknown, Header, Judged, Tokens};
use bt_types::{
    Capture, CodeChoice, Coverage, EngineError, Found, Hash32, Report, StateRebuild, TxRef,
    TxVerdict,
};
use futures::stream::{self, StreamExt, TryStreamExt};
use sha2::{Digest, Sha256};
use stellar_xdr::{
    ContractExecutable, LedgerEntry, LedgerEntryData, LedgerKey, Limits, ReadXdr, ScVal,
};

use crate::error::CommandError;
use crate::replay::{run_filled, run_original, Stop};

/// Transactions captured and replayed at once.
const PARALLEL: usize = 4;

/// One judged transaction and what its capture taught us.
pub struct Row {
    pub verdict: TxVerdict,
    pub tokens: Tokens,
    /// Code the target ran at that ledger.
    pub code: Option<Hash32>,
}

/// Hash of the code the target contract runs in a capture.
pub fn recorded_code(capture: &Capture) -> Option<Hash32> {
    capture.entries.iter().find_map(|state| {
        let LedgerKey::ContractData(key) = LedgerKey::from_xdr(&state.key, Limits::none()).ok()?
        else {
            return None;
        };
        if key.key != ScVal::LedgerKeyContractInstance || key.contract.to_string() != capture.target
        {
            return None;
        }
        let entry = LedgerEntry::from_xdr(state.entry.as_ref()?, Limits::none()).ok()?;
        let LedgerEntryData::ContractData(data) = entry.data else {
            return None;
        };
        match data.val {
            ScVal::ContractInstance(instance) => match instance.executable {
                ContractExecutable::Wasm(hash) => Some(hash.0),
                _ => None,
            },
            _ => None,
        }
    })
}

/// Replays one capture on the original code and, if that matches the chain, on the new code.
pub async fn replay_capture(
    state: &impl StateRebuild,
    tx: TxRef,
    capture: Capture,
    new: Option<&CodeChoice>,
) -> Result<Row, CommandError> {
    let mut row = Row {
        tokens: Tokens::of(&capture),
        code: recorded_code(&capture),
        verdict: unknown(tx, bt_types::UnknownReason::NotACall, None),
    };
    let mut matched = match run_original(state, capture).await {
        Ok(matched) => matched,
        Err((reason, replay)) => {
            let replay = replay.as_deref().map(|r| (&r.capture, &r.original));
            row.verdict = unknown(tx, reason, replay);
            return Ok(row);
        }
    };
    let outcome = match new {
        None => None,
        Some(code) => match run_filled(state, &mut matched.capture, code).await {
            Ok(outcome) => Some(outcome),
            Err(Stop::Engine(EngineError::UploadRejected(why))) => {
                let text = format!("the network would not accept this WASM file: {why}");
                return Err(CommandError::Usage(text));
            }
            Err(stop) => {
                let replay = Some((&matched.capture, &matched.original));
                row.verdict = unknown(tx, stop.into(), replay);
                return Ok(row);
            }
        },
    };
    row.tokens.add(&matched.capture);
    let judged = Judged {
        capture: &matched.capture,
        original: &matched.original,
        new: outcome.as_ref(),
    };
    row.verdict = judge(&judged, &row.tokens);
    Ok(row)
}

/// Captures and replays every transaction. `progress` gets the number finished.
pub async fn replay_found(
    ledgers: &Ledgers,
    target: &str,
    txs: &[TxRef],
    new: Option<&CodeChoice>,
    progress: &(dyn Fn(usize, usize) + Sync),
) -> Result<Vec<Row>, CommandError> {
    let mut rows = Vec::with_capacity(txs.len());
    let mut results = stream::iter(txs.to_vec())
        .map(|tx| async move {
            match ledgers.capture(target, &tx).await {
                Ok(capture) => replay_capture(ledgers, tx, capture, new).await,
                Err(reason) => Ok(Row {
                    verdict: unknown(tx, reason, None),
                    tokens: Tokens::default(),
                    code: None,
                }),
            }
        })
        .buffer_unordered(PARALLEL);
    while let Some(row) = results.try_next().await? {
        rows.push(row);
        progress(rows.len(), txs.len());
    }
    Ok(rows)
}

/// Builds the report. The original code is the one the newest transaction ran.
pub fn report(
    network: &str,
    target: &str,
    coverage: Coverage,
    rows: Vec<Row>,
    new: Option<&CodeChoice>,
) -> Report {
    let old_code = rows
        .iter()
        .filter(|r| r.code.is_some())
        .max_by_key(|r| r.verdict.tx)
        .and_then(|r| r.code);
    let mut tokens = Tokens::default();
    let mut verdicts = Vec::with_capacity(rows.len());
    let mut rows = rows;
    rows.sort_by_key(|r| r.verdict.tx);
    for row in rows {
        tokens.merge(row.tokens);
        verdicts.push(row.verdict);
    }
    let new_code = new.and_then(|code| match code {
        CodeChoice::Original => None,
        CodeChoice::Replace { wasm, .. } => Some(Sha256::digest(wasm).into()),
    });
    let header = Header {
        tool_version: env!("CARGO_PKG_VERSION").into(),
        network: network.into(),
        target: target.into(),
        old_code,
        new_code,
    };
    bt_report::assemble(header, coverage, verdicts, &tokens)
}

/// Finds, replays and reports in one go.
pub async fn backtest(
    ledgers: &Ledgers,
    target: &str,
    found: Found,
    new: Option<&CodeChoice>,
    progress: &(dyn Fn(usize, usize) + Sync),
) -> Result<Report, CommandError> {
    let rows = replay_found(ledgers, target, &found.txs, new, progress).await?;
    let network = ledgers.network().passphrase();
    Ok(report(network, target, found.coverage, rows, new))
}
