//! State the new code needs but the old code never read, and what happens without it.

use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use bt_cli::demo::Offline;
use bt_cli::pipeline::replay_capture;
use bt_types::{
    read_bundle, Capture, EntryState, StateRebuild, TxRef, UnknownReason, Verdict, Xdr,
};
use stellar_xdr::{LedgerKey, Limits, ReadXdr, ScVal};

/// Gives back entries that a test took out of a capture.
struct Store {
    removed: Vec<EntryState>,
    asked: AtomicUsize,
}

#[async_trait]
impl StateRebuild for Store {
    async fn capture(&self, _: &str, _: &TxRef) -> Result<Capture, UnknownReason> {
        unreachable!("the test starts from a capture")
    }

    async fn fill(&self, capture: &mut Capture, missing: &[Xdr]) -> Result<(), UnknownReason> {
        self.asked.fetch_add(1, Ordering::Relaxed);
        for key in missing {
            let found = self.removed.iter().find(|e| &e.key == key);
            capture
                .entries
                .push(found.expect("only removed keys are missing").clone());
        }
        Ok(())
    }

    async fn recheck(&self, _: &mut Capture) -> Result<bool, UnknownReason> {
        Ok(false)
    }
}

fn first_capture() -> (TxRef, Capture) {
    let file = include_bytes!("../../../fixtures/comet-theft.json");
    let capture = read_bundle(file).unwrap().remove(0);
    let tx = TxRef {
        ledger: capture.ledger.sequence,
        apply_index: capture.tx.apply_index,
        hash: capture.tx.hash,
    };
    (tx, capture)
}

/// Takes out everything the pool stores apart from its instance.
fn without_pool_data() -> (TxRef, Capture, Vec<EntryState>) {
    let (tx, mut capture) = first_capture();
    let target = capture.target.clone();
    let is_pool_data = |state: &EntryState| {
        matches!(LedgerKey::from_xdr(&state.key, Limits::none()), Ok(LedgerKey::ContractData(k))
            if k.contract.to_string() == target && k.key != ScVal::LedgerKeyContractInstance)
    };
    let (removed, kept) = capture.entries.into_iter().partition(is_pool_data);
    capture.entries = kept;
    (tx, capture, removed)
}

#[tokio::test]
async fn missing_state_is_filled_until_the_run_is_complete() {
    let (tx, capture, removed) = without_pool_data();
    assert!(!removed.is_empty());
    let store = Store {
        removed,
        asked: AtomicUsize::new(0),
    };
    let row = replay_capture(&store, tx, capture, None).await.unwrap();
    assert_eq!(row.verdict.verdict, Verdict::Matched);
    assert!(store.asked.load(Ordering::Relaxed) > 0);
}

#[tokio::test]
async fn state_that_cannot_be_found_gives_unknown_not_a_pass() {
    let (tx, capture, _) = without_pool_data();
    let row = replay_capture(&Offline, tx, capture, None).await.unwrap();
    let verdict = row.verdict.verdict;
    assert!(
        matches!(verdict, Verdict::Unknown(UnknownReason::StateMissing(_))),
        "{verdict:?}"
    );
}

#[tokio::test]
async fn a_replay_that_differs_from_the_chain_is_never_judged() {
    let (tx, mut capture) = first_capture();
    let bt_types::OnChain::Success { result_hash, .. } = &mut capture.onchain else {
        panic!("the call succeeded");
    };
    result_hash[0] ^= 1;
    let row = replay_capture(&Offline, tx, capture, None).await.unwrap();
    let verdict = row.verdict.verdict;
    assert!(
        matches!(
            verdict,
            Verdict::Unknown(UnknownReason::OriginalMismatch(_))
        ),
        "{verdict:?}"
    );
    assert!(row.verdict.new.is_none());
}
