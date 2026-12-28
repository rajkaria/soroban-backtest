//! The short plain-text summary printed by default.

use std::collections::BTreeMap;
use std::fmt::Write;

use bt_report::{coverage_sentence, describe_reason, format_amount};
use bt_types::{Report, TxVerdict, Verdict};

use crate::demo::{Demo, Tally};

const USDC_DECIMALS: Option<u32> = Some(7);

/// `Matched 3 of 4 (75.0%)`, over every transaction found: unknowns are not passes.
fn match_rate(matched: u32, total: u32) -> String {
    if total == 0 {
        return "no transactions found".into();
    }
    let percent = f64::from(matched) / f64::from(total) * 100.0;
    format!("{matched} of {total} ({percent:.1}%)")
}

/// Unjudged transactions, grouped by reason.
fn unknowns(out: &mut String, report: &Report) {
    let mut reasons: BTreeMap<String, u32> = BTreeMap::new();
    for row in &report.transactions {
        if let Verdict::Unknown(reason) = &row.verdict {
            *reasons.entry(describe_reason(reason)).or_default() += 1;
        }
    }
    for (reason, count) in reasons {
        let _ = writeln!(out, "  {count} x {reason}");
    }
}

fn list(out: &mut String, title: &str, rows: &[&TxVerdict]) {
    const SHOWN: usize = 20;
    if rows.is_empty() {
        return;
    }
    let _ = writeln!(out, "\n{title}:");
    for row in rows.iter().take(SHOWN) {
        let failure = row.new.as_ref().and_then(|n| n.failure.as_ref());
        let why = failure.map_or(String::new(), |f| format!("  {}", f.message));
        let _ = writeln!(
            out,
            "  {}  {}  {}  {}{why}",
            row.tx.ledger,
            hex::encode(row.tx.hash),
            row.function,
            row.source,
        );
    }
    if rows.len() > SHOWN {
        let _ = writeln!(out, "  and {} more; use --json or --md", rows.len() - SHOWN);
    }
}

pub fn summary(report: &Report) -> String {
    let mut out = String::new();
    let counts = &report.counts;
    let _ = writeln!(out, "Contract  {}", report.target);
    if let Some(code) = report.old_code {
        let _ = writeln!(out, "Original  {}", hex::encode(code));
    }
    if let Some(code) = report.new_code {
        let _ = writeln!(out, "New code  {}", hex::encode(code));
    }
    let _ = writeln!(out, "Coverage  {}", coverage_sentence(&report.coverage));
    let judged = counts.total - counts.unknown;
    let _ = writeln!(
        out,
        "\nOriginal code reproduced the chain for {}.",
        match_rate(judged, counts.total)
    );
    if counts.unknown > 0 {
        let _ = writeln!(out, "Not judged: {}", counts.unknown);
        unknowns(&mut out, report);
    }
    if report.new_code.is_none() {
        return out;
    }
    let _ = writeln!(
        out,
        "\nOn the new code: {} same, {} changed ({} rounding, {} material), {} newly failing, {} newly passing.",
        counts.matched,
        counts.changed,
        counts.rounding,
        counts.material,
        counts.newly_failing,
        counts.newly_passing
    );
    for total in &report.totals {
        let name = total.symbol.as_deref().unwrap_or(&total.asset);
        let _ = writeln!(
            out,
            "Net {name} paid out by the contract: {} -> {}",
            format_amount(total.original_outflow, total.decimals),
            format_amount(total.new_outflow, total.decimals)
        );
    }
    let pick = |wanted: fn(&Verdict) -> bool| -> Vec<&TxVerdict> {
        let rows = report.transactions.iter();
        rows.filter(|r| wanted(&r.verdict)).collect()
    };
    let failing = pick(|v| matches!(v, Verdict::NewlyFailing));
    list(&mut out, "Newly failing", &failing);
    let changed = pick(|v| matches!(v, Verdict::Changed(_)));
    list(&mut out, "Changed", &changed);
    out
}

fn tally(name: &str, t: &Tally) -> String {
    format!(
        "{name}: {} replayed; {} same, {} rounding, {} material, {} events only, {} other changes, {} newly failing, {} not judged.",
        t.total, t.matched, t.rounding, t.material, t.events_only, t.other_changes, t.failing, t.unknown
    )
}

pub fn demo_summary(demo: &Demo) -> String {
    let thefts = &demo.thefts;
    let taken = format_amount(thefts.usdc.0, USDC_DECIMALS);
    let after = format_amount(thefts.usdc.1, USDC_DECIMALS);
    [
        "Comet BLND/USDC pool, 25 August 2026. Original code v1.0.0, new code v1.1.0.".into(),
        "Each transaction is replayed alone, from the state it really saw.".into(),
        String::new(),
        tally("Earlier calls", &demo.earlier),
        tally("Theft", thefts),
        String::new(),
        format!(
            "Theft: {} of {} rejected by the new code. USDC taken: {taken} -> {after}\n",
            thefts.failing, thefts.total
        ),
    ]
    .join("\n")
}
