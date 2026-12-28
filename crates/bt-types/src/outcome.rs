//! The engine interface: a capture and a choice of code in, an outcome out.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::{Capture, EntryWrite, Hash32, Xdr};

/// Which code the target contract runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CodeChoice {
    Original,
    /// Run `contract` with `wasm` instead. Its storage and every other contract stay as recorded.
    Replace {
        contract: String,
        wasm: Vec<u8>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunOutcome {
    /// Return value as `ScVal`, or why the call failed.
    pub result: Result<Xdr, RunFailure>,
    /// `ContractEvent`s of successful calls, in order.
    pub events: Vec<Xdr>,
    /// Final values of entries the run opened for writing, `lastModifiedLedgerSeq` zeroed.
    pub writes: Vec<EntryWrite>,
    /// sha256 of the return value and events: what the chain stores for a success.
    pub result_hash: Option<Hash32>,
    pub instructions: u64,
    pub memory: u64,
    /// Keys the run asked for that the capture does not hold.
    pub missing: Vec<Xdr>,
    /// The run called a random number function.
    pub used_prng: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunFailure {
    pub kind: FailureKind,
    /// `ScVal::Error` closest to the cause.
    pub error: Option<Xdr>,
    pub message: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureKind {
    /// The contract returned one of its own error codes.
    Contract,
    /// The WASM trapped, or called a function that does not exist.
    Trap,
    /// An authorization was missing or invalid.
    Auth,
    /// A network resource limit was exceeded.
    Budget,
    /// Any other host error.
    Host,
}

#[derive(Debug, Error)]
pub enum EngineError {
    #[error("protocol {0} is not supported; Backtest links the Protocol 27 and 30 hosts")]
    UnsupportedProtocol(u32),
    #[error("the capture holds invalid XDR in {0}")]
    BadCapture(&'static str),
    #[error("{0} is not a contract with replaceable WASM code")]
    NotWasm(String),
    #[error("the network would refuse to upload the new code: {0}")]
    UploadRejected(String),
    #[error("the host could not be set up: {0}")]
    Setup(String),
}

pub trait Engine {
    fn protocol(&self) -> u32;
    fn run(&self, capture: &Capture, code: &CodeChoice) -> Result<RunOutcome, EngineError>;
}
