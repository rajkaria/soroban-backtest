//! The Protocol 27 enforcing entry point: separate entry and TTL buffers.

use std::collections::BTreeMap;

use bt_types::{Capture, EngineError};
use sha2::{Digest, Sha256};

use super::adapter::{budget, decode, encode, ledger_info, module_cache, usable_ttl, ErrorText};
use super::env::e2e_invoke::invoke_host_function;
use super::env::xdr::{Hash, LedgerKey, SorobanResources, TtlEntry};
use crate::EnforcedOutcome;

pub fn run_enforcing(capture: &Capture) -> Result<EnforcedOutcome, EngineError> {
    let resources = decode::<SorobanResources>(&capture.tx.resources, "resources")?;
    let states: BTreeMap<_, _> = capture.entries.iter().map(|s| (&s.key, s)).collect();
    let mut entries = Vec::new();
    let mut ttls = Vec::new();
    let footprint = &resources.footprint;
    for key in footprint
        .read_only
        .iter()
        .chain(footprint.read_write.iter())
    {
        let key_xdr = encode(key, "footprint key")?;
        let Some(state) = states.get(&key_xdr) else {
            continue;
        };
        let Some(entry) = &state.entry else { continue };
        entries.push(entry.clone());
        ttls.push(match key {
            LedgerKey::ContractData(_) | LedgerKey::ContractCode(_) => encode(
                &TtlEntry {
                    key_hash: Hash(Sha256::digest(&key_xdr).into()),
                    live_until_ledger_seq: usable_ttl(capture, state.live_until),
                },
                "TTL entry",
            )?,
            _ => Vec::new(),
        });
    }
    let result = invoke_host_function(
        &budget(capture)?,
        false,
        capture.tx.host_function.clone(),
        capture.tx.resources.clone(),
        &[],
        capture.tx.source_account.clone(),
        capture.tx.auth.clone().into_iter(),
        ledger_info(capture),
        entries.into_iter(),
        ttls.into_iter(),
        capture.tx.prng_seed.to_vec(),
        &mut Vec::new(),
        None,
        Some(module_cache(capture)?),
    )
    .map_err(|e| EngineError::Setup(e.error_text()))?;
    let value = result.encoded_invoke_result.ok();
    Ok(EnforcedOutcome {
        succeeded: value.is_some(),
        result_hash: value.map(|v| crate::result_hash(&v, &result.encoded_contract_events)),
    })
}
