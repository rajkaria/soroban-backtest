//! The Protocol 30 host.

#[path = "../adapter.rs"]
mod adapter;
mod enforcing;
#[path = "../error_names.rs"]
mod error_names;

use bt_types::{Capture, CodeChoice, Engine, EngineError, RunOutcome};
use host30 as env;

pub use enforcing::run_enforcing;

pub const PROTOCOL: u32 = 30;

pub struct Host;

impl Engine for Host {
    fn protocol(&self) -> u32 {
        PROTOCOL
    }

    fn run(&self, capture: &Capture, code: &CodeChoice) -> Result<RunOutcome, EngineError> {
        adapter::run(capture, code)
    }
}
