//! `check`, `run` and `demo`, without the argument parsing.

use std::ops::Range;
use std::path::PathBuf;

use bt_ledger::{default_cache_dir, ContractCode, DiskCache, Ledgers, Network};
use bt_types::{ChangeKind, CodeChoice, Coverage, Discovery, Found, Hash32, Report, Verdict};

use crate::error::{CommandError, EXIT_DIFFERENCES, EXIT_NOTHING_JUDGED};
use crate::pipeline::backtest;

/// RPC servers drop their oldest ledgers while a run is under way.
const RETENTION_MARGIN: u32 = 200;
/// The network stores contract code up to this size.
pub const MAX_WASM_BYTES: usize = 256 * 1024;

/// Code to test against.
#[derive(Clone, Debug)]
pub enum NewCode {
    File(PathBuf),
    Hash(Hash32),
    Bytes(Vec<u8>),
}

/// Which transactions to look at.
#[derive(Clone, Copy, Debug)]
pub struct Search {
    pub limit: usize,
    pub from: Option<u32>,
    pub to: Option<u32>,
    /// Read every ledger. `Some(Some(n))` means the last `n`.
    pub scan: Option<Option<u32>>,
}

fn usage(text: impl Into<String>) -> CommandError {
    CommandError::Usage(text.into())
}

pub fn open(network: Network) -> Result<Ledgers, CommandError> {
    Ok(Ledgers::open(network, DiskCache::new(default_cache_dir()))?)
}

pub(crate) fn require_contract_id(target: &str) -> Result<(), CommandError> {
    if target.parse::<stellar_xdr::ContractId>().is_err() {
        return Err(usage(format!(
            "`{target}` is not a contract ID; it should start with C and have 56 characters"
        )));
    }
    Ok(())
}

/// Rejects contracts that do not exist or have no code to replace.
async fn require_wasm(ledgers: &Ledgers, target: &str) -> Result<Hash32, CommandError> {
    match ledgers.current_code(target).await? {
        ContractCode::Wasm(hash) => Ok(hash),
        ContractCode::BuiltIn => Err(usage(format!(
            "{target} is a Stellar Asset Contract; it is built into the network and has no code to replace"
        ))),
        ContractCode::Absent => Err(usage(format!("no contract is deployed at {target} on this network"))),
    }
}

async fn load_code(ledgers: &Ledgers, new: NewCode) -> Result<Vec<u8>, CommandError> {
    let wasm = match new {
        NewCode::Bytes(wasm) => wasm,
        NewCode::File(path) => std::fs::read(&path)
            .map_err(|e| usage(format!("cannot read {}: {e}", path.display())))?,
        NewCode::Hash(hash) => ledgers.uploaded_wasm(hash).await?.ok_or_else(|| {
            usage(format!(
                "no code with hash {} is uploaded to this network",
                hex::encode(hash)
            ))
        })?,
    };
    if !wasm.starts_with(b"\0asm") {
        return Err(usage("the new code is not a WASM file"));
    }
    if wasm.len() > MAX_WASM_BYTES {
        return Err(usage(format!(
            "the new code is {} bytes; the most Backtest accepts is {MAX_WASM_BYTES}",
            wasm.len()
        )));
    }
    Ok(wasm)
}

/// Ledgers to search, end not included.
fn range(search: &Search, oldest: u32, tip: u32) -> Result<Range<u32>, CommandError> {
    let end = search.to.unwrap_or(tip);
    if end > tip {
        return Err(usage(format!(
            "--to {end} has not closed yet; the newest ledger is {tip}"
        )));
    }
    let start = match (search.from, search.scan) {
        (Some(from), _) => from,
        (None, Some(Some(count))) => (end + 1).saturating_sub(count),
        (None, _) => oldest + RETENTION_MARGIN,
    };
    if start > end {
        return Err(usage(format!(
            "the range is empty: ledger {start} to {end}"
        )));
    }
    if search.scan.is_none() && start < oldest {
        return Err(usage(format!(
            "events are kept only from ledger {oldest}; add --scan to read older ledgers one by one"
        )));
    }
    if search.scan == Some(None) && search.from.is_none() {
        return Err(usage("--scan needs a number of ledgers, or --from"));
    }
    Ok(start..end + 1)
}

async fn search(ledgers: &Ledgers, target: &str, search: &Search) -> Result<Found, CommandError> {
    let health = ledgers.rpc().health().await?;
    let range = range(search, health.oldest_ledger, health.latest_ledger)?;
    let found = if search.scan.is_some() {
        ledgers.scan(target, range, search.limit).await?
    } else {
        ledgers.find(target, range, search.limit).await?
    };
    Ok(found)
}

/// Replays a contract's transactions, on new code too when given.
pub async fn run(
    ledgers: &Ledgers,
    target: &str,
    new: Option<NewCode>,
    criteria: &Search,
    progress: &(dyn Fn(usize, usize) + Sync),
) -> Result<Report, CommandError> {
    require_contract_id(target)?;
    // Files first: a wrong path should not wait for the network.
    let new = match new {
        None => None,
        Some(new) => Some(CodeChoice::Replace {
            contract: target.into(),
            wasm: load_code(ledgers, new).await?,
        }),
    };
    let current = require_wasm(ledgers, target).await?;
    progress(0, 0);
    let found = search(ledgers, target, criteria).await?;
    let mut report = backtest(ledgers, target, found, new.as_ref(), progress).await?;
    report.old_code = report.old_code.or(Some(current));
    Ok(report)
}

/// 0 for no differences, 1 for differences, 4 when nothing could be judged.
pub fn exit_code(report: &Report, allow_events_only: bool) -> u8 {
    let counts = &report.counts;
    if counts.total == counts.unknown {
        return EXIT_NOTHING_JUDGED;
    }
    let differs = report.transactions.iter().any(|row| match row.verdict {
        Verdict::Changed(ChangeKind::EventsOnly) => !allow_events_only,
        Verdict::Changed(_) | Verdict::NewlyFailing => true,
        _ => false,
    });
    if differs {
        EXIT_DIFFERENCES
    } else {
        0
    }
}

/// Coverage of a fixed list of transactions.
pub fn fixed_coverage(txs: impl Iterator<Item = u32> + Clone) -> Coverage {
    Coverage {
        from_ledger: txs.clone().min().unwrap_or(0),
        to_ledger: txs.max().unwrap_or(0),
        complete: false,
        ..Coverage::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEFAULT: Search = Search {
        limit: 200,
        from: None,
        to: None,
        scan: None,
    };

    #[test]
    fn default_range_is_what_rpc_keeps() {
        assert_eq!(range(&DEFAULT, 1000, 9000).unwrap(), 1200..9001);
    }

    #[test]
    fn scan_counts_back_from_the_end() {
        let scan = Search {
            scan: Some(Some(100)),
            ..DEFAULT
        };
        assert_eq!(range(&scan, 1000, 9000).unwrap(), 8901..9001);
        let older = Search {
            from: Some(10),
            to: Some(20),
            scan: Some(None),
            ..DEFAULT
        };
        assert_eq!(range(&older, 1000, 9000).unwrap(), 10..21);
    }

    #[test]
    fn ranges_that_cannot_work_are_usage_errors() {
        let old = Search {
            from: Some(10),
            ..DEFAULT
        };
        let future = Search {
            to: Some(9001),
            ..DEFAULT
        };
        let backwards = Search {
            from: Some(5000),
            to: Some(4000),
            ..DEFAULT
        };
        let open_scan = Search {
            scan: Some(None),
            ..DEFAULT
        };
        for search in [old, future, backwards, open_scan] {
            assert_eq!(range(&search, 1000, 9000).unwrap_err().exit_code(), 2);
        }
    }
}
