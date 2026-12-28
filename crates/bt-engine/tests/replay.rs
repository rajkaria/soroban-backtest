//! Replays the bundled Comet capture: real mainnet calls, no network.

use std::path::{Path, PathBuf};

use bt_engine::{run, run_all, run_enforcing, Job};
use bt_types::{read_bundle, Capture, CodeChoice, EngineError, FailureKind, OnChain, RunOutcome};
use stellar_xdr::{
    ContractDataDurability, ContractExecutable, HostFunction, LedgerEntry, LedgerEntryData,
    LedgerKey, Limits, ReadXdr, ScVal, SorobanAuthorizationEntry, SorobanCredentials,
};

const V1_0: &str = "comet-v1.0.0.wasm";
const V1_1: &str = "comet-v1.1.0.wasm";

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures")
}

/// The one call whose state could not be rebuilt: it read an entry that has since
/// expired and is gone. `backtest demo` lists it as not judged.
const NOT_JUDGED: &str = "f37aae6cbe77d38801f4f7f2d8a47ac1371f537f2275fbe49d8b6cccc10b878f";

fn captures() -> Vec<Capture> {
    let file = std::fs::read(fixtures().join("comet-theft.json")).unwrap();
    let mut captures = read_bundle(&file).unwrap();
    captures.retain(|c| hex::encode(c.tx.hash) != NOT_JUDGED);
    captures
}

fn pool_code(capture: &Capture, file: &str) -> CodeChoice {
    CodeChoice::Replace {
        contract: capture.target.clone(),
        wasm: std::fs::read(fixtures().join("wasm").join(file)).unwrap(),
    }
}

fn run_each(captures: &[Capture], code: &CodeChoice) -> Vec<RunOutcome> {
    let jobs: Vec<Job<'_>> = captures
        .iter()
        .map(|capture| Job { capture, code })
        .collect();
    run_all(&jobs).into_iter().map(Result::unwrap).collect()
}

/// The top-level call goes to some other contract, so the pool runs nested.
fn pool_is_nested(capture: &Capture) -> bool {
    let function = HostFunction::from_xdr(&capture.tx.host_function, Limits::none()).unwrap();
    let HostFunction::InvokeContract(call) = function else {
        panic!("every capture is a call");
    };
    call.contract_address.to_string() != capture.target
}

fn on_worker<T: Send>(work: impl FnOnce() -> T + Send) -> T {
    // Test threads have small stacks; the pool gives its own threads more.
    std::thread::scope(|scope| {
        let thread = std::thread::Builder::new().stack_size(32 << 20);
        thread.spawn_scoped(scope, work).unwrap().join().unwrap()
    })
}

#[test]
fn original_code_reproduces_the_chain() {
    let captures = captures();
    assert_eq!(captures.len(), 55);
    for (capture, run) in captures
        .iter()
        .zip(run_each(&captures, &CodeChoice::Original))
    {
        let OnChain::Success { result_hash, .. } = &capture.onchain else {
            panic!("every captured call succeeded");
        };
        assert_eq!(run.result_hash.as_ref(), Some(result_hash));
        assert!(run.missing.is_empty());
    }
}

#[test]
fn the_validators_entry_point_agrees() {
    on_worker(|| {
        for capture in captures() {
            let recorded = run(&capture, &CodeChoice::Original).unwrap();
            let enforced = run_enforcing(&capture).unwrap();
            assert_eq!(enforced.result_hash, recorded.result_hash);
        }
    });
}

#[test]
fn replacing_code_with_itself_changes_nothing() {
    let captures = captures();
    let same = pool_code(&captures[0], V1_0);
    let original = run_each(&captures, &CodeChoice::Original);
    for (a, b) in original.iter().zip(run_each(&captures, &same)) {
        assert_eq!((&a.result, &a.events), (&b.result, &b.events));
        assert_eq!(a.writes, b.writes);
    }
}

#[test]
fn the_fixed_code_rejects_the_theft_even_in_nested_calls() {
    let captures: Vec<Capture> = captures().into_iter().skip(19).collect();
    let fixed = pool_code(&captures[0], V1_1);
    let mut nested = 0;
    for (capture, run) in captures.iter().zip(run_each(&captures, &fixed)) {
        let failure = run.result.unwrap_err();
        assert_eq!(failure.kind, FailureKind::Contract);
        assert_eq!(failure.message, "contract error 39 (ErrSameToken)");
        assert!(run.events.is_empty());
        nested += usize::from(pool_is_nested(capture));
    }
    assert!(nested > 0, "some thefts went through another contract");
}

#[test]
fn a_key_the_capture_lacks_is_reported() {
    let mut capture = captures().remove(0);
    let is_pool_data = |key: &[u8]| {
        matches!(LedgerKey::from_xdr(key, Limits::none()), Ok(LedgerKey::ContractData(k))
            if k.contract.to_string() == capture.target
                && k.key != ScVal::LedgerKeyContractInstance
                && k.durability == ContractDataDurability::Persistent)
    };
    let at = capture.entries.iter().position(|e| is_pool_data(&e.key));
    let removed = capture.entries.remove(at.unwrap());
    let run = run_each(&[capture], &CodeChoice::Original).remove(0);
    assert!(run.missing.contains(&removed.key));
}

#[test]
fn a_missing_signature_is_an_auth_failure() {
    let mut captures = captures();
    captures.retain(|c| !c.tx.auth.is_empty());
    let mut capture = captures.remove(0);
    capture.tx.auth.clear();
    let run = run_each(&[capture], &CodeChoice::Original).remove(0);
    assert_eq!(run.result.unwrap_err().kind, FailureKind::Auth);
}

#[test]
fn captured_calls_are_signed_the_way_the_test_above_assumes() {
    let auth = captures().into_iter().flat_map(|c| c.tx.auth);
    for entry in auth {
        let entry = SorobanAuthorizationEntry::from_xdr(&entry, Limits::none()).unwrap();
        assert!(matches!(
            entry.credentials,
            SorobanCredentials::SourceAccount | SorobanCredentials::Address(_)
        ));
    }
}

#[test]
fn protocol_28_is_not_supported() {
    let mut capture = captures().remove(0);
    capture.ledger.protocol = 28;
    let error = run(&capture, &CodeChoice::Original).unwrap_err();
    assert!(matches!(error, EngineError::UnsupportedProtocol(28)));
}

#[test]
fn a_file_the_network_would_not_store_is_refused() {
    let capture = captures().remove(0);
    let broken = CodeChoice::Replace {
        contract: capture.target.clone(),
        wasm: b"\0asm\x01\0\0\0".to_vec(),
    };
    let result = run_all(&[Job {
        capture: &capture,
        code: &broken,
    }]);
    assert!(matches!(result[0], Err(EngineError::UploadRejected(_))));
}

#[test]
fn only_contracts_with_code_can_be_replaced() {
    let capture = captures().remove(0);
    let asset = capture.entries.iter().find_map(|e| {
        let entry = LedgerEntry::from_xdr(e.entry.as_ref()?, Limits::none()).ok()?;
        let LedgerEntryData::ContractData(data) = entry.data else {
            return None;
        };
        match data.val {
            ScVal::ContractInstance(i) if i.executable == ContractExecutable::StellarAsset => {
                Some(data.contract.to_string())
            }
            _ => None,
        }
    });
    let CodeChoice::Replace { wasm, .. } = pool_code(&capture, V1_1) else {
        unreachable!();
    };
    let code = CodeChoice::Replace {
        contract: asset.expect("the pool holds asset contracts"),
        wasm,
    };
    let result = run_all(&[Job {
        capture: &capture,
        code: &code,
    }]);
    assert!(matches!(result[0], Err(EngineError::NotWasm(_))));
}
