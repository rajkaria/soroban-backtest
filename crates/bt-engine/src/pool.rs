//! Runs jobs on worker threads. A host is not `Send`, so each job builds its own.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::thread;

use bt_types::{Capture, CodeChoice, EngineError, RunOutcome};

/// Contract calls nest deeply and debug builds use large frames.
const STACK_BYTES: usize = 32 * 1024 * 1024;

pub struct Job<'a> {
    pub capture: &'a Capture,
    pub code: &'a CodeChoice,
}

/// Runs every job and returns the outcomes in job order.
pub fn run_all(jobs: &[Job<'_>]) -> Vec<Result<RunOutcome, EngineError>> {
    let workers = thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(jobs.len());
    let next = AtomicUsize::new(0);
    let done = Mutex::new(Vec::with_capacity(jobs.len()));
    thread::scope(|scope| {
        for _ in 0..workers {
            let worker = || {
                while let Some((index, job)) = {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    jobs.get(index).map(|job| (index, job))
                } {
                    let outcome = crate::run(job.capture, job.code);
                    done.lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push((index, outcome));
                }
            };
            thread::Builder::new()
                .stack_size(STACK_BYTES)
                .spawn_scoped(scope, worker)
                .expect("the OS refused to start a worker thread");
        }
    });
    let mut done = done.into_inner().unwrap_or_else(|e| e.into_inner());
    done.sort_by_key(|(index, _)| *index);
    done.into_iter().map(|(_, outcome)| outcome).collect()
}
