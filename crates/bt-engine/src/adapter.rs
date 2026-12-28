//! Runs a capture on one host version. Compiled once per version: `super::env`
//! is the host crate, and nothing here may depend on which one it is.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use bt_types::{
    Capture, CodeChoice, EngineError, EntryWrite, FailureKind, RunFailure, RunOutcome, Xdr,
};
use sha2::{Digest, Sha256};

use super::env::budget::Budget;
use super::env::e2e_invoke::{
    invoke_host_function_in_recording_mode, InvokeHostFunctionRecordingModeResult,
    RecordingInvocationAuthMode,
};
use super::env::storage::{EntryWithLiveUntil, SnapshotSource};
use super::env::xdr::{
    AccountId, ContractCostParams, ContractCostType, ContractDataDurability, ContractEventBody,
    ContractExecutable, ContractId, DiagnosticEvent, Hash, HostFunction, LedgerEntry,
    LedgerEntryData, LedgerKey, LedgerKeyContractCode, LedgerKeyContractData, Limits, ReadXdr,
    ScAddress, ScError, ScErrorCode, ScVal, SorobanAuthorizationEntry, WriteXdr,
};
use super::env::{HostError, LedgerInfo};

type Entries = BTreeMap<LedgerKey, Option<EntryWithLiveUntil>>;

/// The captured state. Remembers every key it was asked for and does not hold.
struct Snapshot {
    entries: Entries,
    missing: RefCell<BTreeSet<LedgerKey>>,
}

impl SnapshotSource for Snapshot {
    fn get(&self, key: &Rc<LedgerKey>) -> Result<Option<EntryWithLiveUntil>, HostError> {
        match self.entries.get(key.as_ref()) {
            Some(found) => Ok(found.clone()),
            None => {
                self.missing.borrow_mut().insert(key.as_ref().clone());
                Ok(None)
            }
        }
    }
}

pub(super) fn decode<T: ReadXdr>(bytes: &[u8], what: &'static str) -> Result<T, EngineError> {
    T::from_xdr(bytes, Limits::none()).map_err(|_| EngineError::BadCapture(what))
}

pub(super) fn encode<T: WriteXdr>(value: &T, what: &'static str) -> Result<Xdr, EngineError> {
    value
        .to_xdr(Limits::none())
        .map_err(|_| EngineError::BadCapture(what))
}

pub(super) fn ledger_info(capture: &Capture) -> LedgerInfo {
    let ledger = &capture.ledger;
    LedgerInfo {
        protocol_version: ledger.protocol,
        sequence_number: ledger.sequence,
        timestamp: ledger.close_time,
        network_id: Sha256::digest(capture.network.as_bytes()).into(),
        base_reserve: ledger.base_reserve,
        min_temp_entry_ttl: ledger.limits.min_temp_ttl,
        min_persistent_entry_ttl: ledger.limits.min_persistent_ttl,
        max_entry_ttl: ledger.limits.max_entry_ttl,
    }
}

pub(super) fn budget(capture: &Capture) -> Result<Budget, EngineError> {
    let limits = &capture.ledger.limits;
    Budget::try_from_configs(
        limits.tx_max_instructions,
        limits.tx_memory_limit,
        decode::<ContractCostParams>(&limits.cpu_params, "CPU cost parameters")?,
        decode::<ContractCostParams>(&limits.mem_params, "memory cost parameters")?,
    )
    .map_err(|e| EngineError::Setup(e.error_text()))
}

/// Contracts cannot read a TTL, so an unknown or stale one is raised to the
/// network minimum instead of making the entry look archived.
pub(super) fn usable_ttl(capture: &Capture, known: Option<u32>) -> u32 {
    let ledger = &capture.ledger;
    let least = ledger.sequence + ledger.limits.min_persistent_ttl.saturating_sub(1);
    let most = ledger.sequence + ledger.limits.max_entry_ttl.saturating_sub(1);
    known.unwrap_or(least).max(least).min(most.max(least))
}

fn has_ttl(entry: &LedgerEntry) -> bool {
    matches!(
        entry.data,
        LedgerEntryData::ContractData(_) | LedgerEntryData::ContractCode(_)
    )
}

fn load_entries(capture: &Capture) -> Result<Entries, EngineError> {
    let mut entries = Entries::new();
    for state in &capture.entries {
        let key = decode::<LedgerKey>(&state.key, "ledger key")?;
        let value = match &state.entry {
            None => None,
            Some(bytes) => {
                let entry = decode::<LedgerEntry>(bytes, "ledger entry")?;
                let ttl = has_ttl(&entry).then(|| usable_ttl(capture, state.live_until));
                Some((Rc::new(entry), ttl))
            }
        };
        entries.insert(key, value);
    }
    Ok(entries)
}

struct Raw {
    result: Result<InvokeHostFunctionRecordingModeResult, HostError>,
    diagnostics: Vec<DiagnosticEvent>,
    budget: Budget,
    snapshot: Rc<Snapshot>,
}

fn invoke(
    capture: &Capture,
    function: &HostFunction,
    auth: Vec<SorobanAuthorizationEntry>,
    entries: Entries,
) -> Result<Raw, EngineError> {
    let budget = budget(capture)?;
    let source = decode::<AccountId>(&capture.tx.source_account, "source account")?;
    let snapshot = Rc::new(Snapshot {
        entries,
        missing: RefCell::default(),
    });
    let mut diagnostics = Vec::new();
    let result = invoke_host_function_in_recording_mode(
        &budget,
        true,
        function,
        &source,
        RecordingInvocationAuthMode::Enforcing(auth),
        ledger_info(capture),
        snapshot.clone(),
        capture.tx.prng_seed,
        &mut diagnostics,
    );
    Ok(Raw {
        result,
        diagnostics,
        budget,
        snapshot,
    })
}

/// Uploads `wasm` through the host at the capture's ledger, so the code entry
/// carries the cost data that ledger would have given it.
fn upload(capture: &Capture, wasm: &[u8]) -> Result<LedgerEntry, EngineError> {
    let bytes = wasm
        .to_vec()
        .try_into()
        .map_err(|_| EngineError::UploadRejected("the file is too large".into()))?;
    let raw = invoke(
        capture,
        &HostFunction::UploadContractWasm(bytes),
        Vec::new(),
        Entries::new(),
    )?;
    let result = raw
        .result
        .map_err(|e| EngineError::UploadRejected(e.error_text()))?;
    if let Err(error) = &result.invoke_result {
        let failure = describe_failure(error, &raw.diagnostics);
        return Err(EngineError::UploadRejected(failure.message));
    }
    result
        .ledger_changes
        .iter()
        .filter_map(|change| change.encoded_new_value.as_ref())
        .map(|bytes| decode::<LedgerEntry>(bytes, "uploaded code entry"))
        .find(|entry| !matches!(entry, Ok(e) if !matches!(e.data, LedgerEntryData::ContractCode(_))))
        .unwrap_or_else(|| {
            Err(EngineError::UploadRejected(
                "the host returned no code entry".into(),
            ))
        })
}

fn contract_address(id: &str) -> Result<ScAddress, EngineError> {
    id.parse::<ContractId>()
        .map(ScAddress::Contract)
        .map_err(|_| EngineError::BadCapture("contract ID"))
}

/// Points the target's instance at the new code. Its storage stays as recorded.
fn replace_code(
    capture: &Capture,
    entries: &mut Entries,
    contract: &str,
    wasm: &[u8],
) -> Result<(), EngineError> {
    let instance_key = LedgerKey::ContractData(LedgerKeyContractData {
        contract: contract_address(contract)?,
        key: ScVal::LedgerKeyContractInstance,
        durability: ContractDataDurability::Persistent,
    });
    let not_wasm = || EngineError::NotWasm(contract.to_string());
    let Some(Some((entry, ttl))) = entries.get(&instance_key) else {
        return Err(not_wasm());
    };
    let mut entry = entry.as_ref().clone();
    let LedgerEntryData::ContractData(data) = &mut entry.data else {
        return Err(not_wasm());
    };
    let ScVal::ContractInstance(instance) = &mut data.val else {
        return Err(not_wasm());
    };
    if !matches!(instance.executable, ContractExecutable::Wasm(_)) {
        return Err(not_wasm());
    }
    let hash = Hash(Sha256::digest(wasm).into());
    instance.executable = ContractExecutable::Wasm(hash.clone());
    let ttl = *ttl;
    entries.insert(instance_key, Some((Rc::new(entry), ttl)));

    let code = upload(capture, wasm)?;
    entries.insert(
        LedgerKey::ContractCode(LedgerKeyContractCode { hash }),
        Some((Rc::new(code), Some(usable_ttl(capture, None)))),
    );
    Ok(())
}

pub(super) fn run(capture: &Capture, code: &CodeChoice) -> Result<RunOutcome, EngineError> {
    let mut entries = load_entries(capture)?;
    if let CodeChoice::Replace { contract, wasm } = code {
        replace_code(capture, &mut entries, contract, wasm)?;
    }
    let function = decode::<HostFunction>(&capture.tx.host_function, "host function")?;
    let auth = capture
        .tx
        .auth
        .iter()
        .map(|bytes| decode::<SorobanAuthorizationEntry>(bytes, "authorization entry"))
        .collect::<Result<Vec<_>, _>>()?;
    let raw = invoke(capture, &function, auth, entries)?;

    let setup = |e: HostError| EngineError::Setup(e.error_text());
    let mut outcome = RunOutcome {
        result: Ok(Vec::new()),
        events: Vec::new(),
        writes: Vec::new(),
        result_hash: None,
        instructions: raw.budget.get_cpu_insns_consumed().map_err(setup)?,
        memory: raw.budget.get_mem_bytes_consumed().map_err(setup)?,
        missing: Vec::new(),
        used_prng: raw
            .budget
            .get_tracker(ContractCostType::ChaCha20DrawBytes)
            .map_err(setup)?
            .iterations
            > 0,
    };
    for key in raw.snapshot.missing.borrow().iter() {
        outcome.missing.push(encode(key, "missing key")?);
    }
    let result = match raw.result {
        Ok(result) => result,
        Err(error) => {
            outcome.result = Err(describe_failure(&error, &raw.diagnostics));
            return Ok(outcome);
        }
    };
    match &result.invoke_result {
        Err(error) => outcome.result = Err(describe_failure(error, &raw.diagnostics)),
        Ok(value) => {
            let value = encode(value, "return value")?;
            for event in &result.contract_events {
                outcome.events.push(encode(event, "event")?);
            }
            outcome.result_hash = Some(crate::result_hash(&value, &outcome.events));
            outcome.writes = writes(&result, &raw.snapshot)?;
            outcome.result = Ok(value);
        }
    }
    Ok(outcome)
}

fn writes(
    result: &InvokeHostFunctionRecordingModeResult,
    snapshot: &Snapshot,
) -> Result<Vec<EntryWrite>, EngineError> {
    let mut writes = Vec::new();
    for change in result.ledger_changes.iter().filter(|c| !c.read_only) {
        let value = match &change.encoded_new_value {
            Some(bytes) => Some(decode::<LedgerEntry>(bytes, "written entry")?),
            // No TTL record means the write was rolled back with a failed inner
            // call and only its footprint is left: the entry keeps its old value.
            None if change.ttl_change.is_none() => {
                let key = decode::<LedgerKey>(&change.encoded_key, "written key")?;
                let old = snapshot.entries.get(&key).cloned().flatten();
                old.map(|(entry, _)| entry.as_ref().clone())
            }
            None => None,
        };
        let value = value
            .map(|mut entry| {
                entry.last_modified_ledger_seq = 0;
                encode(&entry, "written entry")
            })
            .transpose()?;
        writes.push(EntryWrite {
            key: change.encoded_key.clone(),
            value,
        });
    }
    writes.sort_by(|a, b| a.key.cmp(&b.key));
    Ok(writes)
}

/// `HostError` prints its whole event log; this is the first line only.
pub(super) trait ErrorText {
    fn error_text(&self) -> String;
}

impl ErrorText for HostError {
    fn error_text(&self) -> String {
        format!("{:?}", self.error)
    }
}

fn is_echo(error: &ScError) -> bool {
    matches!(
        error,
        ScError::WasmVm(ScErrorCode::InvalidAction) | ScError::Context(ScErrorCode::InvalidAction)
    )
}

/// The error and first text of an `error` diagnostic event.
fn error_event(event: &DiagnosticEvent) -> Option<(ScError, Option<String>)> {
    let ContractEventBody::V0(body) = &event.event.body;
    let [ScVal::Symbol(name), ScVal::Error(error), ..] = body.topics.as_slice() else {
        return None;
    };
    if name.0.as_slice() != b"error" {
        return None;
    }
    let text = match &body.data {
        ScVal::String(text) => Some(text.0.to_utf8_string_lossy()),
        ScVal::Vec(Some(items)) => items.iter().find_map(|item| match item {
            ScVal::String(text) => Some(text.0.to_utf8_string_lossy()),
            _ => None,
        }),
        _ => None,
    };
    Some((error.clone(), text))
}

fn describe_failure(error: &HostError, diagnostics: &[DiagnosticEvent]) -> RunFailure {
    let events = diagnostics
        .iter()
        .filter_map(error_event)
        .map(|(e, text)| (is_echo(&e), (e, text)));
    let top = ScError::try_from(error).ok();
    // A budget error stops the run, so nothing recorded before it is the cause.
    let budget_error = matches!(top, Some(ScError::Budget(_)));
    let cause = (!budget_error)
        .then(|| bt_types::closest_cause(events.collect::<Vec<_>>().into_iter()))
        .flatten()
        .or(top.map(|e| (e, None)));
    let Some((cause, text)) = cause else {
        return RunFailure {
            kind: FailureKind::Host,
            error: None,
            message: error.error_text(),
        };
    };
    let kind = match &cause {
        ScError::Contract(_) => FailureKind::Contract,
        ScError::WasmVm(_) => FailureKind::Trap,
        ScError::Auth(_) => FailureKind::Auth,
        ScError::Budget(_) => FailureKind::Budget,
        _ => FailureKind::Host,
    };
    let name = match &cause {
        ScError::Contract(code) => format!("contract error #{code}"),
        other => format!("{other:?}"),
    };
    RunFailure {
        kind,
        message: match text {
            Some(text) => format!("{name}: {text}"),
            None => name,
        },
        error: ScVal::Error(cause).to_xdr(Limits::none()).ok(),
    }
}
