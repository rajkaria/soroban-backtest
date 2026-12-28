//! Decides whether a replay on the original code reproduces what the network recorded.

use std::collections::BTreeMap;

use bt_types::{Capture, OnChain, RunOutcome, UnknownReason, Xdr};
use stellar_xdr::{LedgerEntry, Limits, ReadXdr, WriteXdr};

/// Entry bytes without `lastModifiedLedgerSeq`, which the ledger sets after the call.
fn normalised(entry: &Xdr) -> Option<Xdr> {
    let mut entry = LedgerEntry::from_xdr(entry, Limits::none()).ok()?;
    entry.last_modified_ledger_seq = 0;
    entry.to_xdr(Limits::none()).ok()
}

/// Checks the replay of the recorded code against the chain. The new code may
/// only be judged when this passes.
///
/// A success must give the same result hash, which covers the return value and
/// every event, and the same final value for every entry either side wrote.
/// A failure must fail again, with the same error when the archive recorded one.
pub fn check(capture: &Capture, outcome: &RunOutcome) -> Result<(), UnknownReason> {
    let mismatch = |text: String| Err(UnknownReason::OriginalMismatch(text));
    match &capture.onchain {
        OnChain::Success {
            result_hash,
            writes,
            ..
        } => {
            if let Err(failure) = &outcome.result {
                return mismatch(format!(
                    "succeeded on chain, failed in the replay: {}",
                    failure.message
                ));
            }
            if outcome.result_hash.as_ref() != Some(result_hash) {
                return mismatch("the return value or events differ".into());
            }
            let before: BTreeMap<&Xdr, Option<Xdr>> = capture
                .entries
                .iter()
                .map(|e| (&e.key, e.entry.as_ref().and_then(normalised)))
                .collect();
            let unchanged = |key: &Xdr| before.get(key).cloned().flatten();
            let chain: BTreeMap<&Xdr, &Option<Xdr>> =
                writes.iter().map(|w| (&w.key, &w.value)).collect();
            let replay: BTreeMap<&Xdr, &Option<Xdr>> =
                outcome.writes.iter().map(|w| (&w.key, &w.value)).collect();
            let differs = |key: &&&Xdr| {
                let on_chain = chain
                    .get(*key)
                    .map_or_else(|| unchanged(key), |v| (*v).clone());
                let replayed = replay
                    .get(*key)
                    .map_or_else(|| unchanged(key), |v| (*v).clone());
                on_chain != replayed
            };
            let count = chain
                .keys()
                .chain(replay.keys().filter(|k| !chain.contains_key(*k)))
                .filter(differs)
                .count();
            if count > 0 {
                return mismatch(format!("{count} written entries differ"));
            }
            Ok(())
        }
        OnChain::Failed { code, error } if code == "TRAPPED" => match &outcome.result {
            Ok(_) => mismatch("failed on chain, succeeded in the replay".into()),
            Err(failure) if error.is_some() && failure.error != *error => mismatch(format!(
                "failed on chain with another error; the replay gave {}",
                failure.message
            )),
            Err(_) => Ok(()),
        },
        OnChain::Failed { code, .. } if code == "RESOURCE_LIMIT_EXCEEDED" => {
            Err(UnknownReason::ResourceLimit)
        }
        OnChain::Failed { code, .. } => Err(UnknownReason::BeforeHost(code.clone())),
    }
}
