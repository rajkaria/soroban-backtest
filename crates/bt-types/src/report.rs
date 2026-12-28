//! Verdicts and the report file.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_with::{base64::Base64, hex::Hex, serde_as, DisplayFromStr};

use crate::{FailureKind, Hash32, TxRef, Xdr};

pub const REPORT_SCHEMA: u32 = 1;

/// The outcome of comparing one transaction on the original and the new code.
#[serde_as]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TxVerdict {
    pub tx: TxRef,
    /// Ledger close time, Unix seconds.
    pub close_time: u64,
    /// Contract function named by the transaction's top-level call.
    pub function: String,
    /// Transaction source account (`G...`).
    pub source: String,
    pub verdict: Verdict,
    /// Size of the largest balance change, for `Changed(Balances)`.
    pub magnitude: Option<Magnitude>,
    /// Accounts whose balance moved in either run.
    pub accounts: Vec<AccountDelta>,
    /// Balances were read from events because storage did not hold them.
    pub accounts_from_events: bool,
    /// New code needs more instructions than the transaction declared. A wallet would simulate again.
    pub over_declared_budget: bool,
    pub uses_randomness: bool,
    /// Ledger keys whose old value was inferred, not observed.
    #[serde_as(as = "Vec<Base64>")]
    pub assumptions: Vec<Xdr>,
    pub original: Summary,
    pub new: Option<Summary>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "detail", rename_all = "snake_case")]
pub enum Verdict {
    /// Same result on both versions.
    Matched,
    Changed(ChangeKind),
    NewlyFailing,
    NewlyPassing,
    /// Not judged. Never counts as a pass.
    Unknown(UnknownReason),
}

/// Ordered from most to least serious; the most serious one wins.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeKind {
    Balances,
    Storage,
    ReturnValue,
    EventsOnly,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Magnitude {
    /// Every balance delta moved by at most 0.01%.
    Rounding,
    Material,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reason", content = "info", rename_all = "snake_case")]
pub enum UnknownReason {
    /// The original code did not reproduce the recorded result, so the new code was not judged.
    OriginalMismatch(String),
    /// State at the ledger could not be rebuilt.
    StateMissing(String),
    UnsupportedProtocol(u32),
    /// The transaction upgraded the target contract itself.
    SelfUpgrade,
    /// The transaction failed before the contract ran.
    BeforeHost(String),
    /// Failed on a declared resource limit that the replay did not reproduce.
    ResourceLimit,
    /// The transaction touches the contract but does not call it.
    NotACall,
    /// The ledger archive or RPC could not be read.
    Source(String),
}

/// Net balance change of one address in one asset, in each run.
#[serde_as]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountDelta {
    pub address: String,
    /// `native`, `CODE:ISSUER`, or a token contract ID.
    pub asset: String,
    #[serde_as(as = "DisplayFromStr")]
    pub original: i128,
    #[serde_as(as = "DisplayFromStr")]
    pub new: i128,
}

/// One run, reduced to what a reader needs.
#[serde_as]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Summary {
    pub succeeded: bool,
    #[serde_as(as = "Option<Base64>")]
    pub return_value: Option<Xdr>,
    pub failure: Option<FailureSummary>,
    pub events: u32,
    pub writes: u32,
    pub instructions: u64,
    pub memory: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FailureSummary {
    pub kind: FailureKind,
    pub message: String,
}

/// Which transactions were looked for, and how.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Coverage {
    pub from_ledger: u32,
    pub to_ledger: u32,
    /// Every ledger in the range was read.
    pub complete: bool,
    /// A fixed list of transactions, not a search.
    #[serde(default)]
    pub chosen: bool,
    pub found_by_events: u32,
    /// Found only because another transaction made Backtest read their ledger.
    pub found_in_same_ledgers: u32,
    /// Found but left out by the transaction limit.
    pub left_out: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Counts {
    pub total: u32,
    pub matched: u32,
    pub changed: u32,
    pub rounding: u32,
    pub material: u32,
    pub newly_failing: u32,
    pub newly_passing: u32,
    pub unknown: u32,
}

/// Net amount the target contract paid out (negative: received), summed over judged transactions.
#[serde_as]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssetTotal {
    pub asset: String,
    pub symbol: Option<String>,
    pub decimals: Option<u32>,
    #[serde_as(as = "DisplayFromStr")]
    pub original_outflow: i128,
    #[serde_as(as = "DisplayFromStr")]
    pub new_outflow: i128,
}

/// How to print amounts of an asset, where the token says.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssetLabel {
    pub symbol: Option<String>,
    pub decimals: Option<u32>,
}

/// The report file. The same inputs always give the same bytes.
#[serde_as]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    pub schema: u32,
    pub tool_version: String,
    pub network: String,
    pub target: String,
    #[serde_as(as = "Option<Hex>")]
    pub old_code: Option<Hash32>,
    /// `None` for `backtest check`, which runs only the original code.
    #[serde_as(as = "Option<Hex>")]
    pub new_code: Option<Hash32>,
    pub coverage: Coverage,
    pub counts: Counts,
    pub totals: Vec<AssetTotal>,
    /// Labels for every asset named in `transactions`.
    pub assets: BTreeMap<String, AssetLabel>,
    pub transactions: Vec<TxVerdict>,
}
