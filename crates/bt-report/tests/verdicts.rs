//! One test per verdict and change kind, on small hand-made runs.

use bt_report::{assemble, judge, report_id, to_json, unknown, Header, Judged, Tokens};
use bt_types::{
    Capture, ChangeKind, Coverage, EntryState, EntryWrite, FailureKind, LedgerCtx, Limits,
    Magnitude, OnChain, Origin, RunFailure, RunOutcome, TxCtx, TxRef, TxVerdict, UnknownReason,
    Verdict, Xdr,
};
use stellar_xdr::{
    AccountId, ContractDataDurability, ContractDataEntry, ContractEvent, ContractEventBody,
    ContractEventType, ContractEventV0, ContractId, ExtensionPoint, Hash, HostFunction,
    Int128Parts, InvokeContractArgs, LedgerEntry, LedgerEntryData, LedgerFootprint, PublicKey,
    ScAddress, ScSymbol, ScVal, SorobanResources, Uint256, WriteXdr,
};

const TARGET: [u8; 32] = [1; 32];
const TOKEN: [u8; 32] = [2; 32];

fn xdr(value: &impl WriteXdr) -> Xdr {
    value.to_xdr(stellar_xdr::Limits::none()).unwrap()
}

fn contract(id: [u8; 32]) -> ScAddress {
    ScAddress::Contract(ContractId(Hash(id)))
}

fn caller() -> AccountId {
    AccountId(PublicKey::PublicKeyTypeEd25519(Uint256([9; 32])))
}

fn symbol(text: &str) -> ScVal {
    ScVal::Symbol(ScSymbol(text.try_into().unwrap()))
}

fn list(items: Vec<ScVal>) -> ScVal {
    ScVal::Vec(Some(items.try_into().unwrap()))
}

fn number(value: i128) -> ScVal {
    ScVal::I128(Int128Parts {
        hi: (value >> 64) as i64,
        lo: value as u64,
    })
}

fn data(owner: [u8; 32], key: ScVal, val: ScVal) -> LedgerEntry {
    LedgerEntry {
        last_modified_ledger_seq: 5,
        data: LedgerEntryData::ContractData(ContractDataEntry {
            ext: ExtensionPoint::V0,
            contract: contract(owner),
            key,
            durability: ContractDataDurability::Persistent,
            val,
        }),
        ..LedgerEntry::default()
    }
}

/// `holder`'s balance in the test token.
fn balance(holder: ScAddress, amount: i128) -> LedgerEntry {
    let key = list(vec![symbol("Balance"), ScVal::Address(holder)]);
    data(TOKEN, key, number(amount))
}

fn setting(value: u32) -> LedgerEntry {
    data(TARGET, symbol("fee"), ScVal::U32(value))
}

fn event(name: &str, topics: Vec<ScVal>, amount: i128) -> Xdr {
    let mut all = vec![symbol(name)];
    all.extend(topics);
    xdr(&ContractEvent {
        ext: ExtensionPoint::V0,
        contract_id: Some(ContractId(Hash(TOKEN))),
        type_: ContractEventType::Contract,
        body: ContractEventBody::V0(ContractEventV0 {
            topics: all.try_into().unwrap(),
            data: number(amount),
        }),
    })
}

fn capture(entries: &[LedgerEntry]) -> Capture {
    Capture {
        schema: 1,
        network: "test".into(),
        target: contract(TARGET).to_string(),
        ledger: LedgerCtx {
            sequence: 10,
            close_time: 20,
            protocol: 27,
            base_reserve: 1,
            tx_set_hash: [0; 32],
            limits: Limits {
                tx_max_instructions: 0,
                tx_memory_limit: 0,
                cpu_params: vec![],
                mem_params: vec![],
                min_temp_ttl: 0,
                min_persistent_ttl: 0,
                max_entry_ttl: 0,
            },
        },
        tx: TxCtx {
            hash: [3; 32],
            apply_index: 4,
            source_account: xdr(&caller()),
            host_function: xdr(&HostFunction::InvokeContract(InvokeContractArgs {
                contract_address: contract(TARGET),
                function_name: ScSymbol("swap".try_into().unwrap()),
                args: Default::default(),
            })),
            auth: vec![],
            resources: xdr(&SorobanResources {
                footprint: LedgerFootprint::default(),
                instructions: 1000,
                disk_read_bytes: 0,
                write_bytes: 0,
            }),
            prng_seed: [0; 32],
        },
        entries: entries
            .iter()
            .map(|e| EntryState {
                key: xdr(&e.to_key()),
                entry: Some(xdr(e)),
                live_until: Some(100),
                origin: Origin::Current,
            })
            .collect(),
        onchain: OnChain::Failed {
            code: String::new(),
            error: None,
        },
    }
}

fn success(writes: &[LedgerEntry]) -> RunOutcome {
    RunOutcome {
        result: Ok(xdr(&ScVal::Void)),
        events: vec![],
        writes: writes
            .iter()
            .map(|e| EntryWrite {
                key: xdr(&e.to_key()),
                value: Some(xdr(e)),
            })
            .collect(),
        result_hash: None,
        instructions: 500,
        memory: 0,
        missing: vec![],
        used_prng: false,
    }
}

fn failure() -> RunOutcome {
    RunOutcome {
        result: Err(RunFailure {
            kind: FailureKind::Contract,
            error: None,
            message: "contract error 39".into(),
        }),
        ..success(&[])
    }
}

fn verdict(before: &[LedgerEntry], original: &RunOutcome, new: &RunOutcome) -> TxVerdict {
    let capture = capture(before);
    let judged = Judged {
        capture: &capture,
        original,
        new: Some(new),
    };
    judge(&judged, &Tokens::of(&capture))
}

fn holder() -> ScAddress {
    ScAddress::Account(caller())
}

#[test]
fn equal_runs_match() {
    let before = [balance(holder(), 5), setting(1)];
    let run = success(&[balance(holder(), 9), setting(2)]);
    let row = verdict(&before, &run, &run);
    assert_eq!(row.verdict, Verdict::Matched);
    assert_eq!((row.function.as_str(), row.magnitude), ("swap", None));
    assert_eq!((row.accounts[0].original, row.accounts[0].new), (4, 4));
}

#[test]
fn one_unit_of_balance_is_a_change_by_rounding() {
    let before = [balance(holder(), 0)];
    let original = success(&[balance(holder(), 1_000_000)]);
    let new = success(&[balance(holder(), 999_999)]);
    let row = verdict(&before, &original, &new);
    assert_eq!(row.verdict, Verdict::Changed(ChangeKind::Balances));
    assert_eq!(row.magnitude, Some(Magnitude::Rounding));
}

#[test]
fn rounding_ends_at_a_hundredth_of_a_percent() {
    let before = [balance(holder(), 0)];
    let original = success(&[balance(holder(), 1_000_000)]);
    for (amount, expected) in [
        (999_900, Magnitude::Rounding),
        (999_899, Magnitude::Material),
        (1_000_100, Magnitude::Rounding),
        (1_000_101, Magnitude::Material),
    ] {
        let row = verdict(&before, &original, &success(&[balance(holder(), amount)]));
        assert_eq!(row.magnitude, Some(expected), "{amount}");
    }
}

#[test]
fn a_balance_that_moves_on_one_side_only_is_material() {
    let before = [balance(holder(), 5)];
    let row = verdict(&before, &success(&[]), &success(&[balance(holder(), 6)]));
    assert_eq!(row.magnitude, Some(Magnitude::Material));
}

#[test]
fn stored_data_change() {
    let row = verdict(
        &[setting(1)],
        &success(&[setting(2)]),
        &success(&[setting(3)]),
    );
    assert_eq!(row.verdict, Verdict::Changed(ChangeKind::Storage));
}

#[test]
fn writing_the_same_value_back_is_not_a_change() {
    let row = verdict(&[setting(1)], &success(&[setting(1)]), &success(&[]));
    assert_eq!(row.verdict, Verdict::Matched);
}

#[test]
fn return_value_change() {
    let mut new = success(&[]);
    new.result = Ok(xdr(&ScVal::U32(1)));
    let row = verdict(&[], &success(&[]), &new);
    assert_eq!(row.verdict, Verdict::Changed(ChangeKind::ReturnValue));
}

#[test]
fn an_added_event_alone_is_events_only() {
    let mut new = success(&[]);
    new.events = vec![event("note", vec![], 1)];
    let row = verdict(&[], &success(&[]), &new);
    assert_eq!(row.verdict, Verdict::Changed(ChangeKind::EventsOnly));
}

#[test]
fn the_most_serious_change_wins() {
    let before = [balance(holder(), 0), setting(1)];
    let original = success(&[balance(holder(), 1), setting(2)]);
    let mut new = success(&[balance(holder(), 2), setting(3)]);
    new.result = Ok(xdr(&ScVal::U32(1)));
    let row = verdict(&before, &original, &new);
    assert_eq!(row.verdict, Verdict::Changed(ChangeKind::Balances));
}

#[test]
fn newly_failing_names_the_caller() {
    let row = verdict(&[setting(1)], &success(&[setting(2)]), &failure());
    assert_eq!(row.verdict, Verdict::NewlyFailing);
    assert_eq!(row.accounts[0].address, caller().to_string());
}

#[test]
fn newly_passing() {
    let row = verdict(&[], &failure(), &success(&[]));
    assert_eq!(row.verdict, Verdict::NewlyPassing);
}

#[test]
fn failing_on_both_sides_matches() {
    let row = verdict(&[], &failure(), &failure());
    assert_eq!(row.verdict, Verdict::Matched);
}

#[test]
fn an_unjudged_transaction_is_unknown() {
    let tx = TxRef {
        ledger: 1,
        apply_index: 0,
        hash: [0; 32],
    };
    let row = unknown(tx, UnknownReason::SelfUpgrade, None);
    let report = report(vec![row]);
    assert_eq!((report.counts.unknown, report.counts.matched), (1, 0));
}

#[test]
fn needing_more_than_the_declared_instructions_is_labelled() {
    let mut new = success(&[]);
    new.instructions = 1001;
    assert!(verdict(&[], &success(&[]), &new).over_declared_budget);
    new.instructions = 1000;
    assert!(!verdict(&[], &success(&[]), &new).over_declared_budget);
}

#[test]
fn a_token_without_balance_entries_is_read_from_its_events() {
    let mut run = success(&[]);
    let sides = vec![ScVal::Address(holder()), ScVal::Address(contract(TARGET))];
    run.events = vec![event("transfer", sides, 7)];
    let row = verdict(&[], &run, &run);
    assert!(row.accounts_from_events);
    let moved: Vec<i128> = row.accounts.iter().map(|a| a.original).collect();
    assert_eq!(moved.iter().sum::<i128>(), 0);
    assert!(moved.contains(&7));
}

#[test]
fn stored_balances_take_the_place_of_events() {
    let mut run = success(&[balance(holder(), 7)]);
    run.events = vec![event("mint", vec![ScVal::Address(holder())], 7)];
    let row = verdict(&[balance(holder(), 0)], &run, &run);
    assert!(!row.accounts_from_events);
    assert_eq!(row.accounts[0].original, 7);
}

#[test]
fn the_largest_amounts_do_not_overflow() {
    let before = [balance(holder(), i128::MIN)];
    let original = success(&[balance(holder(), i128::MAX)]);
    let new = success(&[balance(holder(), i128::MIN)]);
    let row = verdict(&before, &original, &new);
    assert_eq!(row.accounts[0].original, i128::MAX);
    assert_eq!(row.magnitude, Some(Magnitude::Material));
    let text = String::from_utf8(to_json(&report(vec![row]))).unwrap();
    assert!(text.contains("\"170141183460469231731687303715884105727\""));
}

fn report(rows: Vec<TxVerdict>) -> bt_types::Report {
    let header = Header {
        tool_version: "0".into(),
        network: "test".into(),
        target: contract(TARGET).to_string(),
        old_code: None,
        new_code: None,
    };
    assemble(header, Coverage::default(), rows, &Tokens::default())
}

#[test]
fn row_order_does_not_change_the_file() {
    let run = success(&[setting(2)]);
    let first = verdict(&[setting(1)], &run, &run);
    let mut second = first.clone();
    second.tx.ledger += 1;
    let one = to_json(&report(vec![first.clone(), second.clone()]));
    let two = to_json(&report(vec![second, first]));
    assert_eq!(one, two);
    assert_eq!(report_id(&one), report_id(&two));
}
