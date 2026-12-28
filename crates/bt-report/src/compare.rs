//! Turns two outcomes into a verdict.

use std::collections::BTreeMap;

use bt_types::{
    AccountDelta, Capture, ChangeKind, FailureSummary, Magnitude, RunOutcome, Summary, TxRef,
    TxVerdict, UnknownReason, Verdict, Xdr,
};
use stellar_xdr::{
    AccountId, ContractExecutable, HostFunction, LedgerEntry, LedgerEntryData, ScVal,
    SorobanResources,
};

use crate::accounts::{deltas, is_balance, side_by_side};
use crate::tokens::Tokens;
use crate::xdr::{decode, encode};

/// A transaction whose original replay matched the chain, ready to compare.
pub struct Judged<'a> {
    pub capture: &'a Capture,
    pub original: &'a RunOutcome,
    /// `None` when only the original code was run.
    pub new: Option<&'a RunOutcome>,
}

fn summary(outcome: &RunOutcome) -> Summary {
    Summary {
        succeeded: outcome.result.is_ok(),
        return_value: outcome.result.as_ref().ok().cloned(),
        failure: outcome.result.as_ref().err().map(|f| FailureSummary {
            kind: f.kind,
            message: f.message.clone(),
        }),
        events: outcome.events.len() as u32,
        writes: outcome.writes.len() as u32,
        instructions: outcome.instructions,
        memory: outcome.memory,
    }
}

fn function_name(capture: &Capture) -> String {
    match decode::<HostFunction>(&capture.tx.host_function) {
        Some(HostFunction::InvokeContract(call)) => call.function_name.0.to_utf8_string_lossy(),
        Some(HostFunction::UploadContractWasm(_)) => "(upload code)".into(),
        Some(_) => "(create contract)".into(),
        None => "(unreadable)".into(),
    }
}

fn source_account(capture: &Capture) -> String {
    decode::<AccountId>(&capture.tx.source_account).map_or_else(String::new, |a| a.to_string())
}

fn blank(capture: &Capture, verdict: Verdict, original: Summary) -> TxVerdict {
    TxVerdict {
        tx: TxRef {
            ledger: capture.ledger.sequence,
            apply_index: capture.tx.apply_index,
            hash: capture.tx.hash,
        },
        close_time: capture.ledger.close_time,
        function: function_name(capture),
        source: source_account(capture),
        verdict,
        magnitude: None,
        accounts: Vec::new(),
        accounts_from_events: false,
        over_declared_budget: false,
        uses_randomness: false,
        assumptions: capture
            .entries
            .iter()
            .filter(|e| e.origin.is_assumption())
            .map(|e| e.key.clone())
            .collect(),
        original,
        new: None,
    }
}

/// A verdict for a transaction that could not be judged. The replay is shown when there was one.
pub fn unknown(
    tx: TxRef,
    reason: UnknownReason,
    replay: Option<(&Capture, &RunOutcome)>,
) -> TxVerdict {
    let verdict = Verdict::Unknown(reason);
    match replay {
        Some((capture, original)) => blank(capture, verdict, summary(original)),
        None => TxVerdict {
            tx,
            close_time: 0,
            function: String::new(),
            source: String::new(),
            verdict,
            magnitude: None,
            accounts: Vec::new(),
            accounts_from_events: false,
            over_declared_budget: false,
            uses_randomness: false,
            assumptions: Vec::new(),
            original: Summary {
                succeeded: false,
                return_value: None,
                failure: None,
                events: 0,
                writes: 0,
                instructions: 0,
                memory: 0,
            },
            new: None,
        },
    }
}

/// Entry bytes with the ledger stamp and, for a contract instance, the code
/// hash blanked. The code differs on purpose; only stored data counts.
fn comparable(entry: &Xdr) -> Option<Xdr> {
    let mut entry = decode::<LedgerEntry>(entry)?;
    entry.last_modified_ledger_seq = 0;
    if let LedgerEntryData::ContractData(data) = &mut entry.data {
        if let ScVal::ContractInstance(instance) = &mut data.val {
            if let ContractExecutable::Wasm(hash) = &mut instance.executable {
                hash.0 = [0; 32];
            }
        }
    }
    encode(&entry)
}

/// Final values that differ from the state before the call.
fn effects(capture: &Capture, outcome: &RunOutcome) -> BTreeMap<Xdr, Option<Xdr>> {
    let before: BTreeMap<&Xdr, Option<Xdr>> = capture
        .entries
        .iter()
        .map(|e| (&e.key, e.entry.as_ref().and_then(comparable)))
        .collect();
    outcome
        .writes
        .iter()
        .map(|w| (w.key.clone(), w.value.as_ref().and_then(comparable)))
        .filter(|(key, value)| before.get(key).cloned().flatten() != *value)
        .collect()
}

fn storage_differs(judged: &Judged<'_>, new: &RunOutcome, tokens: &Tokens) -> bool {
    let original = effects(judged.capture, judged.original);
    let new = effects(judged.capture, new);
    let mut keys = original.keys().chain(new.keys());
    keys.any(|key| {
        let (a, b) = (original.get(key), new.get(key));
        let balance = [a, b]
            .into_iter()
            .flatten()
            .flatten()
            .any(|entry| is_balance(entry, tokens));
        a != b && !balance
    })
}

/// At most 0.01% of the original change.
fn is_rounding(delta: &AccountDelta) -> bool {
    let moved = delta.original.abs_diff(delta.new);
    moved.saturating_mul(10_000) <= delta.original.unsigned_abs()
}

fn magnitude(accounts: &[AccountDelta]) -> Magnitude {
    if accounts.iter().all(is_rounding) {
        Magnitude::Rounding
    } else {
        Magnitude::Material
    }
}

/// Compares two successful runs. The most serious difference wins.
fn compare_successes(
    judged: &Judged<'_>,
    new: &RunOutcome,
    accounts: &[AccountDelta],
    tokens: &Tokens,
) -> Verdict {
    if accounts.iter().any(|a| a.original != a.new) {
        Verdict::Changed(ChangeKind::Balances)
    } else if storage_differs(judged, new, tokens) {
        Verdict::Changed(ChangeKind::Storage)
    } else if judged.original.result != new.result {
        Verdict::Changed(ChangeKind::ReturnValue)
    } else if judged.original.events != new.events {
        Verdict::Changed(ChangeKind::EventsOnly)
    } else {
        Verdict::Matched
    }
}

pub fn judge(judged: &Judged<'_>, tokens: &Tokens) -> TxVerdict {
    let Judged {
        capture,
        original,
        new,
    } = *judged;
    let original_deltas = deltas(capture, original, tokens);
    let new_deltas = new.map(|n| deltas(capture, n, tokens));
    let mut accounts = side_by_side(&original_deltas, new_deltas.as_ref());
    let verdict = match new {
        None => Verdict::Matched,
        Some(new) => match (&original.result, &new.result) {
            (Ok(_), Ok(_)) => compare_successes(judged, new, &accounts, tokens),
            (Ok(_), Err(_)) => Verdict::NewlyFailing,
            (Err(_), Ok(_)) => Verdict::NewlyPassing,
            (Err(_), Err(_)) => Verdict::Matched,
        },
    };
    let mut row = blank(capture, verdict, summary(original));
    // The caller is affected by a new failure even when no balance moved.
    if row.verdict == Verdict::NewlyFailing && !accounts.iter().any(|a| a.address == row.source) {
        accounts.push(AccountDelta {
            address: row.source.clone(),
            asset: "native".into(),
            original: 0,
            new: 0,
        });
    }
    if row.verdict == Verdict::Changed(ChangeKind::Balances) {
        row.magnitude = Some(magnitude(&accounts));
    }
    row.accounts = accounts;
    row.accounts_from_events =
        original_deltas.from_events || new_deltas.is_some_and(|d| d.from_events);
    row.uses_randomness = original.used_prng || new.is_some_and(|n| n.used_prng);
    let declared = decode::<SorobanResources>(&capture.tx.resources).map(|r| r.instructions);
    row.over_declared_budget = match (new, declared) {
        (Some(new), Some(declared)) => new.result.is_ok() && new.instructions > u64::from(declared),
        _ => false,
    };
    row.new = new.map(summary);
    row
}
