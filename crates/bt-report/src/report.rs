//! Assembles the report file. The same inputs always give the same bytes.

use std::collections::BTreeMap;

use bt_types::{
    AssetTotal, Counts, Coverage, Hash32, Magnitude, Report, TxVerdict, Verdict, REPORT_SCHEMA,
};
use sha2::{Digest, Sha256};

use crate::tokens::Tokens;

/// What the report is about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Header {
    pub tool_version: String,
    pub network: String,
    pub target: String,
    pub old_code: Option<Hash32>,
    pub new_code: Option<Hash32>,
}

fn count(rows: &[TxVerdict]) -> Counts {
    let mut counts = Counts::default();
    for row in rows {
        counts.total += 1;
        match &row.verdict {
            Verdict::Matched => counts.matched += 1,
            Verdict::Changed(_) => counts.changed += 1,
            Verdict::NewlyFailing => counts.newly_failing += 1,
            Verdict::NewlyPassing => counts.newly_passing += 1,
            Verdict::Unknown(_) => counts.unknown += 1,
        }
        match row.magnitude {
            Some(Magnitude::Rounding) => counts.rounding += 1,
            Some(Magnitude::Material) => counts.material += 1,
            None => {}
        }
    }
    counts
}

/// What the target contract itself paid out, by asset.
fn totals(target: &str, rows: &[TxVerdict], tokens: &Tokens) -> Vec<AssetTotal> {
    let mut sums: BTreeMap<&str, (i128, i128)> = BTreeMap::new();
    let own = rows
        .iter()
        .flat_map(|r| &r.accounts)
        .filter(|a| a.address == target);
    for account in own {
        let sum = sums.entry(&account.asset).or_default();
        sum.0 = sum.0.saturating_sub(account.original);
        sum.1 = sum.1.saturating_sub(account.new);
    }
    sums.into_iter()
        .map(|(asset, (original_outflow, new_outflow))| {
            let info = tokens.info(asset);
            AssetTotal {
                asset: asset.to_string(),
                symbol: info.and_then(|i| i.symbol.clone()),
                decimals: info.and_then(|i| i.decimals),
                original_outflow,
                new_outflow,
            }
        })
        .collect()
}

pub fn assemble(
    header: Header,
    coverage: Coverage,
    mut rows: Vec<TxVerdict>,
    tokens: &Tokens,
) -> Report {
    rows.sort_by_key(|r| r.tx);
    let used: std::collections::BTreeSet<&str> = rows
        .iter()
        .flat_map(|r| &r.accounts)
        .map(|a| a.asset.as_str())
        .collect();
    let assets = used
        .into_iter()
        .map(|asset| {
            let info = tokens.info(asset);
            let label = bt_types::AssetLabel {
                symbol: info.and_then(|i| i.symbol.clone()),
                decimals: info.and_then(|i| i.decimals),
            };
            (asset.to_string(), label)
        })
        .collect();
    Report {
        schema: REPORT_SCHEMA,
        tool_version: header.tool_version,
        network: header.network,
        old_code: header.old_code,
        new_code: header.new_code,
        coverage,
        counts: count(&rows),
        totals: totals(&header.target, &rows, tokens),
        assets,
        target: header.target,
        transactions: rows,
    }
}

/// The report file's exact bytes.
pub fn to_json(report: &Report) -> Vec<u8> {
    let mut bytes = serde_json::to_vec_pretty(report).expect("a report always serialises");
    bytes.push(b'\n');
    bytes
}

/// sha256 of the report file.
pub fn report_id(file: &[u8]) -> Hash32 {
    Sha256::digest(file).into()
}
