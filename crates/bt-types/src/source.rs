//! Where transactions and state come from.

use std::ops::Range;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_with::{hex::Hex, serde_as};
use thiserror::Error;

use crate::{Capture, Coverage, Hash32, UnknownReason, Xdr};

/// Position of a transaction on the network.
#[serde_as]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct TxRef {
    pub ledger: u32,
    pub apply_index: u32,
    #[serde_as(as = "Hex")]
    pub hash: Hash32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    /// Sorted by ledger, then apply index.
    pub txs: Vec<TxRef>,
    pub coverage: Coverage,
}

#[derive(Clone, Debug, Error)]
pub enum SourceError {
    #[error("network: {0}")]
    Network(String),
    #[error("ledger {0} is not in the archive")]
    NoLedger(u32),
    #[error("unreadable data from {from}: {detail}")]
    BadData { from: String, detail: String },
    #[error("{0}")]
    NotFound(String),
    #[error("cache: {0}")]
    Cache(String),
}

impl From<SourceError> for UnknownReason {
    fn from(error: SourceError) -> Self {
        UnknownReason::Source(error.to_string())
    }
}

/// Finds transactions that touch a contract.
#[async_trait]
pub trait Discovery {
    async fn find(
        &self,
        target: &str,
        range: Range<u32>,
        limit: usize,
    ) -> Result<Found, SourceError>;
}

/// Rebuilds the state a transaction saw.
#[async_trait]
pub trait StateRebuild {
    async fn capture(&self, target: &str, tx: &TxRef) -> Result<Capture, UnknownReason>;
    /// Adds the values of `missing` keys at the capture's position.
    async fn fill(&self, capture: &mut Capture, missing: &[Xdr]) -> Result<(), UnknownReason>;
    /// Searches harder for keys that were only assumed absent. Returns whether any existed.
    async fn recheck(&self, capture: &mut Capture) -> Result<bool, UnknownReason>;
}
