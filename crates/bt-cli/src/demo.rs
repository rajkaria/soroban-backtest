//! The bundled Comet theft, replayed without a network.

use async_trait::async_trait;
use bt_types::{
    read_bundle, Capture, ChangeKind, CodeChoice, Coverage, Report, StateRebuild, TxRef,
    UnknownReason, Verdict, Xdr,
};

use crate::error::CommandError;
use crate::pipeline::{replay_capture, report, Row};

const CAPTURES: &[u8] = include_bytes!("../../../fixtures/comet-theft.json");
/// Comet v1.1.0, the fixed release.
const FIXED_CODE: &[u8] = include_bytes!("../../../fixtures/wasm/comet-v1.1.0.wasm");
pub const ATTACKER: &str = "GCENJ4XBLXCPENO7HOIKD2DBAOBUOFZWS2DRHMCCDKC3PQYNSSGHWYHC";
/// The attacker's own set-up call came 23 ledgers earlier and took nothing.
pub const FIRST_THEFT_LEDGER: u32 = 64_112_340;
pub const USDC: &str = "USDC:GA5ZSEJYB37JRC5AVCIA5MOP4RHTM335X2KGX3IHOJAPP5RE34K4KZVN";

/// State that is already complete: nothing more can be looked up offline.
pub struct Offline;

#[async_trait]
impl StateRebuild for Offline {
    async fn capture(&self, _: &str, _: &TxRef) -> Result<Capture, UnknownReason> {
        Err(UnknownReason::Source("the demo runs offline".into()))
    }

    async fn fill(&self, _: &mut Capture, missing: &[Xdr]) -> Result<(), UnknownReason> {
        Err(UnknownReason::StateMissing(format!(
            "{} entries are not in the bundled capture",
            missing.len()
        )))
    }

    async fn recheck(&self, _: &mut Capture) -> Result<bool, UnknownReason> {
        Ok(false)
    }
}

/// The theft split from the calls before it.
pub struct Demo {
    pub report: Report,
    pub thefts: Tally,
    pub earlier: Tally,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tally {
    pub total: u32,
    pub matched: u32,
    pub rounding: u32,
    pub material: u32,
    pub events_only: u32,
    pub other_changes: u32,
    pub failing: u32,
    pub unknown: u32,
    /// USDC the pool paid out, net, on each version.
    pub usdc: (i128, i128),
}

impl Tally {
    fn of<'a>(target: &str, rows: impl Iterator<Item = &'a bt_types::TxVerdict>) -> Self {
        let mut tally = Tally::default();
        for row in rows {
            tally.total += 1;
            match (&row.verdict, row.magnitude) {
                (Verdict::Matched, _) => tally.matched += 1,
                (Verdict::NewlyFailing, _) => tally.failing += 1,
                (Verdict::Unknown(_), _) => tally.unknown += 1,
                (Verdict::Changed(ChangeKind::EventsOnly), _) => tally.events_only += 1,
                (_, Some(bt_types::Magnitude::Rounding)) => tally.rounding += 1,
                (_, Some(bt_types::Magnitude::Material)) => tally.material += 1,
                _ => tally.other_changes += 1,
            }
            for account in &row.accounts {
                if account.address == target && account.asset == USDC {
                    tally.usdc.0 -= account.original;
                    tally.usdc.1 -= account.new;
                }
            }
        }
        tally
    }
}

pub async fn demo(progress: &(dyn Fn(usize, usize) + Sync)) -> Result<Demo, CommandError> {
    let captures = read_bundle(CAPTURES)?;
    let Some(first) = captures.first() else {
        return Err(CommandError::Io("the bundled capture is empty".into()));
    };
    let (network, target) = (first.network.clone(), first.target.clone());
    let code = CodeChoice::Replace {
        contract: target.clone(),
        wasm: FIXED_CODE.to_vec(),
    };
    let total = captures.len();
    let ledgers: Vec<u32> = captures.iter().map(|c| c.ledger.sequence).collect();
    let mut rows: Vec<Row> = Vec::with_capacity(total);
    for capture in captures {
        let tx = TxRef {
            ledger: capture.ledger.sequence,
            apply_index: capture.tx.apply_index,
            hash: capture.tx.hash,
        };
        rows.push(replay_capture(&Offline, tx, capture, Some(&code)).await?);
        progress(rows.len(), total);
    }
    let coverage = Coverage {
        chosen: true,
        ..crate::commands::fixed_coverage(ledgers.into_iter())
    };
    let report = report(&network, &target, coverage, rows, Some(&code));
    // The bundle holds the 36 thefts and the 20 successful calls before them.
    let theft =
        |row: &&bt_types::TxVerdict| row.source == ATTACKER && row.tx.ledger >= FIRST_THEFT_LEDGER;
    let rows = &report.transactions;
    let thefts = Tally::of(&target, rows.iter().filter(theft));
    let earlier = Tally::of(&target, rows.iter().filter(|r| !theft(r)));
    Ok(Demo {
        thefts,
        earlier,
        report,
    })
}
