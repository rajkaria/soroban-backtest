//! Runs captured contract calls on the host that matches their ledger's protocol.
//!
//! Protocol 27 and 30 need different `soroban-env-host` majors. `adapter.rs` is
//! compiled once against each; the few differences live in `p27` and `p30`.

// Deliberate: one adapter, compiled against two versions of the host.
#![allow(clippy::duplicate_mod)]

mod p27;
mod p30;
mod pool;
mod wasm;

use bt_types::{Capture, CodeChoice, Engine, EngineError, Hash32, RunOutcome, Xdr};
use sha2::{Digest, Sha256};

pub use pool::{run_all, Job};

/// Result of the enforcing entry point validators use: what the chain would store.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnforcedOutcome {
    pub succeeded: bool,
    pub result_hash: Option<Hash32>,
}

/// Every linked host.
pub fn engines() -> [Box<dyn Engine + Send + Sync>; 2] {
    [Box::new(p27::Host), Box::new(p30::Host)]
}

/// Runs a capture on the host for its protocol.
pub fn run(capture: &Capture, code: &CodeChoice) -> Result<RunOutcome, EngineError> {
    let protocol = capture.ledger.protocol;
    engines()
        .iter()
        .find(|e| e.protocol() == protocol)
        .ok_or(EngineError::UnsupportedProtocol(protocol))?
        .run(capture, code)
}

/// Runs the original code through `invoke_host_function` with the recorded
/// footprint, the way a validator does. Used to cross-check `run`.
pub fn run_enforcing(capture: &Capture) -> Result<EnforcedOutcome, EngineError> {
    match capture.ledger.protocol {
        p27::PROTOCOL => p27::run_enforcing(capture),
        p30::PROTOCOL => p30::run_enforcing(capture),
        other => Err(EngineError::UnsupportedProtocol(other)),
    }
}

/// sha256 of `InvokeHostFunctionSuccessPreImage { returnValue, events }`.
pub fn result_hash(return_value: &[u8], events: &[Xdr]) -> Hash32 {
    let mut hash = Sha256::new();
    hash.update(return_value);
    hash.update((events.len() as u32).to_be_bytes());
    for event in events {
        hash.update(event);
    }
    hash.finalize().into()
}
