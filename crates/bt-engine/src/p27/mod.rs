//! The Protocol 27 host.

#[path = "../adapter.rs"]
mod adapter;
mod enforcing;
#[path = "../error_names.rs"]
mod error_names;

use bt_types::{Capture, CodeChoice, Engine, EngineError, RunOutcome};
use host27 as env;

pub use enforcing::run_enforcing;

pub const PROTOCOL: u32 = 27;

pub struct Host;

impl Engine for Host {
    fn protocol(&self) -> u32 {
        PROTOCOL
    }

    fn run(&self, capture: &Capture, code: &CodeChoice) -> Result<RunOutcome, EngineError> {
        adapter::run(capture, code)
    }
}

#[cfg(test)]
mod tests {
    use bt_types::read_bundle;

    use super::*;

    /// v1.1.0 emits other events and refuses the theft, so a difference shows
    /// that the new code really ran at that depth.
    #[test]
    fn a_contract_two_calls_deep_is_replaced() {
        let fixtures = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures");
        let bundle = std::fs::read(format!("{fixtures}/comet-theft.json")).unwrap();
        let wasm = std::fs::read(format!("{fixtures}/wasm/comet-v1.1.0.wasm")).unwrap();
        let mut replaced = 0;
        for capture in read_bundle(&bundle).unwrap() {
            if adapter::callers_above(&capture, &capture.target).unwrap() < Some(2) {
                continue;
            }
            let new = CodeChoice::Replace {
                contract: capture.target.clone(),
                wasm: wasm.clone(),
            };
            let before = Host.run(&capture, &CodeChoice::Original).unwrap();
            let after = Host.run(&capture, &new).unwrap();
            replaced += usize::from((before.result, before.events) != (after.result, after.events));
        }
        assert!(
            replaced > 0,
            "no call two deep behaved differently on the new code"
        );
    }
}
