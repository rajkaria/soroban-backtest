//! Names for contract error codes, from the interface stored in a contract's
//! own WASM. Compiled once per host version, like `adapter.rs`.

use std::collections::BTreeMap;
use std::io::Cursor;

use super::env::storage::EntryWithLiveUntil;
use super::env::xdr::{
    ContractDataDurability, ContractEventBody, ContractExecutable, ContractId, DiagnosticEvent,
    Hash, LedgerEntryData, LedgerKey, LedgerKeyContractCode, LedgerKeyContractData, Limited,
    Limits, ReadXdr, ScAddress, ScError, ScSpecEntry, ScVal,
};
use crate::wasm::custom_section;

type Entries = BTreeMap<LedgerKey, Option<EntryWithLiveUntil>>;

/// The name the raising contract gives to error `code`, such as `ErrSameToken`.
pub fn error_name(entries: &Entries, events: &[DiagnosticEvent], code: u32) -> Option<String> {
    let contract = raised_by(events, code)?;
    let interface = custom_section(code_of(entries, &contract)?, "contractspecv0")?;
    let mut reader = Limited::new(Cursor::new(interface), Limits::none());
    ScSpecEntry::read_xdr_iter(&mut reader)
        .map_while(Result::ok)
        .find_map(|entry| {
            let ScSpecEntry::UdtErrorEnumV0(errors) = entry else {
                return None;
            };
            let case = errors.cases.iter().find(|case| case.value == code)?;
            Some(case.name.to_utf8_string_lossy())
        })
}

/// The contract that returned the error: the innermost call still open when the
/// error was last raised.
fn raised_by(events: &[DiagnosticEvent], code: u32) -> Option<ContractId> {
    let mut open = Vec::new();
    let mut raised_by = None;
    let mut rising = false;
    for event in events {
        let ContractEventBody::V0(body) = &event.event.body;
        let mut topics = body.topics.iter();
        let Some(ScVal::Symbol(name)) = topics.next() else {
            continue;
        };
        match (name.0.as_slice(), topics.next()) {
            (b"fn_call", Some(ScVal::Bytes(id))) => {
                let id: Option<[u8; 32]> = id.0.as_slice().try_into().ok();
                open.push(id.map(|id| ContractId(Hash(id))));
                rising = false;
            }
            (b"fn_return", _) => {
                open.pop();
                rising = false;
            }
            // Each caller on the way up reports the same error again.
            (b"error", Some(ScVal::Error(ScError::Contract(c)))) if *c == code && !rising => {
                raised_by = open.last().cloned().flatten();
                rising = true;
            }
            _ => {}
        }
    }
    raised_by
}

fn code_of<'a>(entries: &'a Entries, contract: &ContractId) -> Option<&'a [u8]> {
    let instance = LedgerKey::ContractData(LedgerKeyContractData {
        contract: ScAddress::Contract(contract.clone()),
        key: ScVal::LedgerKeyContractInstance,
        durability: ContractDataDurability::Persistent,
    });
    let LedgerEntryData::ContractData(data) = &entries.get(&instance)?.as_ref()?.0.data else {
        return None;
    };
    let ScVal::ContractInstance(instance) = &data.val else {
        return None;
    };
    let ContractExecutable::Wasm(hash) = &instance.executable else {
        return None;
    };
    let code = LedgerKey::ContractCode(LedgerKeyContractCode { hash: hash.clone() });
    match &entries.get(&code)?.as_ref()?.0.data {
        LedgerEntryData::ContractCode(code) => Some(code.code.as_slice()),
        _ => None,
    }
}
