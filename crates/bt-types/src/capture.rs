//! Everything needed to run one recorded transaction again, offline.

use serde::{Deserialize, Serialize};
use serde_with::{base64::Base64, hex::Hex, serde_as};

use crate::{Hash32, Xdr};

pub const CAPTURE_SCHEMA: u32 = 1;

/// One contract call: the ledger it ran in, its inputs, the state it read and
/// what the network recorded.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capture {
    pub schema: u32,
    /// Network passphrase.
    pub network: String,
    /// Contract under test (`C...`).
    pub target: String,
    pub ledger: LedgerCtx,
    pub tx: TxCtx,
    pub entries: Vec<EntryState>,
    pub onchain: OnChain,
}

#[serde_as]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LedgerCtx {
    pub sequence: u32,
    pub close_time: u64,
    pub protocol: u32,
    pub base_reserve: u32,
    #[serde_as(as = "Hex")]
    pub tx_set_hash: Hash32,
    pub limits: Limits,
}

/// Network settings in force at the ledger, never today's.
#[serde_as]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Limits {
    pub tx_max_instructions: u64,
    pub tx_memory_limit: u64,
    /// `ContractCostParams` for CPU instructions.
    #[serde_as(as = "Base64")]
    pub cpu_params: Xdr,
    /// `ContractCostParams` for memory.
    #[serde_as(as = "Base64")]
    pub mem_params: Xdr,
    pub min_temp_ttl: u32,
    pub min_persistent_ttl: u32,
    pub max_entry_ttl: u32,
}

#[serde_as]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TxCtx {
    #[serde_as(as = "Hex")]
    pub hash: Hash32,
    /// Zero-based position in the ledger's `txProcessing`.
    pub apply_index: u32,
    /// `AccountId` the host function runs as.
    #[serde_as(as = "Base64")]
    pub source_account: Xdr,
    #[serde_as(as = "Base64")]
    pub host_function: Xdr,
    #[serde_as(as = "Vec<Base64>")]
    pub auth: Vec<Xdr>,
    /// Declared `SorobanResources`.
    #[serde_as(as = "Base64")]
    pub resources: Xdr,
    #[serde_as(as = "Hex")]
    pub prng_seed: Hash32,
}

/// The value of one ledger key at the moment the operation started.
#[serde_as]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntryState {
    #[serde_as(as = "Base64")]
    pub key: Xdr,
    /// `LedgerEntry`, or `None` when the key did not exist.
    #[serde_as(as = "Option<Base64>")]
    pub entry: Option<Xdr>,
    pub live_until: Option<u32>,
    pub origin: Origin,
}

/// How an entry's value was established.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    /// Recorded in the transaction's own metadata.
    OwnMeta,
    /// Changed earlier in the same ledger.
    SameLedger,
    /// Unchanged since before the ledger, so today's value is the old one.
    Current,
    /// Found by following `lastModifiedLedgerSeq` back to this ledger.
    Walked { ledger: u32 },
    /// Found by reading the ledgers around the transaction.
    Nearby { ledger: u32 },
    /// Absent today and assumed absent then. The original run tests this.
    AssumedAbsent,
    /// Archived and restored later, in this ledger. Restoring keeps the value but
    /// loses its date, so it is assumed to be the old one. The original run tests this.
    AssumedUnchanged { ledger: u32 },
    /// Produced by uploading the code under test.
    NewCode,
}

impl Origin {
    /// The value was not observed, only inferred.
    pub fn is_assumption(self) -> bool {
        matches!(
            self,
            Origin::AssumedAbsent | Origin::AssumedUnchanged { .. }
        )
    }
}

/// What the network recorded for the call.
#[serde_as]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnChain {
    Success {
        #[serde_as(as = "Hex")]
        result_hash: Hash32,
        #[serde_as(as = "Base64")]
        return_value: Xdr,
        #[serde_as(as = "Vec<Base64>")]
        events: Vec<Xdr>,
        writes: Vec<EntryWrite>,
    },
    Failed {
        /// Result code name, for example `TRAPPED`.
        code: String,
        /// `ScVal::Error` from the diagnostic events, when the archive has one.
        #[serde_as(as = "Option<Base64>")]
        error: Option<Xdr>,
    },
}

/// Final value of a written entry. `None` means removed.
#[serde_as]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntryWrite {
    #[serde_as(as = "Base64")]
    pub key: Xdr,
    #[serde_as(as = "Option<Base64>")]
    pub value: Option<Xdr>,
}
