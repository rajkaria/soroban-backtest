//! The Protocol 30 enforcing entry point: one optional entry with TTL data per footprint key.

use std::collections::BTreeMap;

use bt_types::{Capture, EngineError};

use super::adapter::{budget, decode, encode, ledger_info, module_cache, usable_ttl, ErrorText};
use super::env::e2e_invoke::{entry_size_for_rent, invoke_host_function, TtlLedgerEntryMeta};
use super::env::xdr::{LedgerEntry, LedgerKey, SorobanResources};
use crate::EnforcedOutcome;

pub fn run_enforcing(capture: &Capture) -> Result<EnforcedOutcome, EngineError> {
    let setup = |e: super::env::HostError| EngineError::Setup(e.error_text());
    let resources = decode::<SorobanResources>(&capture.tx.resources, "resources")?;
    let states: BTreeMap<_, _> = capture.entries.iter().map(|s| (&s.key, s)).collect();
    let sizing_budget = budget(capture)?;
    let mut entries = Vec::new();
    let footprint = &resources.footprint;
    for key in footprint
        .read_only
        .iter()
        .chain(footprint.read_write.iter())
    {
        let state = states.get(&encode(key, "footprint key")?);
        let Some((state, bytes)) = state.and_then(|s| Some((s, s.entry.as_ref()?))) else {
            entries.push((None, None));
            continue;
        };
        let ttl = match key {
            LedgerKey::ContractData(_) | LedgerKey::ContractCode(_) => {
                let entry = decode::<LedgerEntry>(bytes, "ledger entry")?;
                Some(TtlLedgerEntryMeta {
                    live_until_ledger: usable_ttl(capture, state.live_until),
                    entry_size_for_rent: entry_size_for_rent(
                        &sizing_budget,
                        &entry,
                        bytes.len() as u32,
                    )
                    .map_err(setup)?,
                })
            }
            _ => None,
        };
        entries.push((Some(bytes.clone()), ttl));
    }
    let result = invoke_host_function(
        &budget(capture)?,
        false,
        capture.tx.host_function.clone(),
        capture.tx.resources.clone(),
        &[],
        capture.tx.source_account.clone(),
        capture.tx.auth.iter().cloned(),
        ledger_info(capture),
        entries.into_iter(),
        capture.tx.prng_seed.to_vec(),
        &mut Vec::new(),
        None,
        Some(module_cache(capture)?),
    )
    .map_err(setup)?;
    let value = result.encoded_invoke_result.ok();
    Ok(EnforcedOutcome {
        succeeded: value.is_some(),
        result_hash: value.map(|v| crate::result_hash(&v, &result.encoded_contract_events)),
    })
}
