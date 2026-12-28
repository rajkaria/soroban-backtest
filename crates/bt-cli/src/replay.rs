//! Captures transactions and runs them, rebuilding any state a run turns out to need.

use bt_engine::Job;
use bt_types::{
    Capture, CodeChoice, EngineError, OnChain, RunOutcome, StateRebuild, UnknownReason,
};

use crate::original;

/// New code may read keys the old code never touched. Each round adds them and runs again.
const FILL_ROUNDS: usize = 5;

/// A transaction whose original replay matched the chain.
pub struct Matched {
    pub capture: Capture,
    pub original: RunOutcome,
}

/// Why a run gave no outcome.
#[derive(Debug)]
pub enum Stop {
    Engine(EngineError),
    Unknown(UnknownReason),
}

impl From<UnknownReason> for Stop {
    fn from(reason: UnknownReason) -> Self {
        Stop::Unknown(reason)
    }
}

impl From<Stop> for UnknownReason {
    fn from(stop: Stop) -> Self {
        match stop {
            Stop::Unknown(reason) => reason,
            Stop::Engine(EngineError::UnsupportedProtocol(protocol)) => {
                UnknownReason::UnsupportedProtocol(protocol)
            }
            Stop::Engine(other) => UnknownReason::Source(other.to_string()),
        }
    }
}

/// Runs one capture on a worker thread.
pub async fn run_one(capture: &Capture, code: &CodeChoice) -> Result<RunOutcome, Stop> {
    let capture = capture.clone();
    let code = code.clone();
    tokio::task::spawn_blocking(move || {
        let job = Job {
            capture: &capture,
            code: &code,
        };
        bt_engine::run_all(&[job]).pop()
    })
    .await
    .ok()
    .flatten()
    .ok_or_else(|| UnknownReason::Source("the replay stopped unexpectedly".into()))?
    .map_err(Stop::Engine)
}

/// Runs `code`, filling in missing state until the run asks for nothing new.
pub async fn run_filled(
    state: &impl StateRebuild,
    capture: &mut Capture,
    code: &CodeChoice,
) -> Result<RunOutcome, Stop> {
    let mut outcome = run_one(capture, code).await?;
    for _ in 0..FILL_ROUNDS {
        if outcome.missing.is_empty() {
            return Ok(outcome);
        }
        state.fill(capture, &outcome.missing).await?;
        outcome = run_one(capture, code).await?;
    }
    if outcome.missing.is_empty() {
        return Ok(outcome);
    }
    Err(Stop::Unknown(UnknownReason::StateMissing(format!(
        "still reading new keys after {FILL_ROUNDS} rounds"
    ))))
}

/// Runs the recorded code and requires it to reproduce the chain.
pub async fn run_original(
    state: &impl StateRebuild,
    mut capture: Capture,
) -> Result<Matched, (UnknownReason, Option<Box<Matched>>)> {
    if let OnChain::Failed { code, .. } = &capture.onchain {
        if code != "TRAPPED" && code != "RESOURCE_LIMIT_EXCEEDED" {
            return Err((UnknownReason::BeforeHost(code.clone()), None));
        }
    }
    let mut rechecked = false;
    loop {
        let run = run_filled(state, &mut capture, &CodeChoice::Original).await;
        let original = run.map_err(|stop| (stop.into(), None))?;
        let Err(reason) = original::check(&capture, &original) else {
            return Ok(Matched { capture, original });
        };
        // The mismatch may come from a wrong assumption about an entry.
        let worth_retrying = !rechecked && matches!(reason, UnknownReason::OriginalMismatch(_));
        rechecked = true;
        if !worth_retrying || !matches!(state.recheck(&mut capture).await, Ok(true)) {
            let both = Matched { capture, original };
            return Err((reason, Some(Box::new(both))));
        }
    }
}
