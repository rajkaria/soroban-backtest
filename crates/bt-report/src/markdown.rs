//! The report as Markdown, for terminals and pull requests.

use std::fmt::Write;

use bt_types::{
    ChangeKind, Counts, Coverage, Magnitude, Report, TxVerdict, UnknownReason, Verdict,
};

use crate::report::{report_id, to_json};
use crate::tokens::format_amount;

/// Rows per table before the rest are only counted.
const MAX_ROWS: usize = 50;

fn short(id: &str) -> String {
    match (id.get(..4), id.get(id.len().saturating_sub(4)..)) {
        (Some(head), Some(tail)) if id.len() > 12 => format!("{head}…{tail}"),
        _ => id.to_string(),
    }
}

pub fn coverage_sentence(coverage: &Coverage) -> String {
    let range = format!(
        "Ledgers {} to {}.",
        coverage.from_ledger, coverage.to_ledger
    );
    if coverage.chosen {
        return format!("{range} A fixed list of transactions, not a search.");
    }
    let mut text = if coverage.complete {
        format!("{range} Every ledger in the range was read.")
    } else {
        format!(
            "{range} {} found by events, {} more in the same ledgers. Failed or silent calls \
             elsewhere are not included; use `--scan`.",
            coverage.found_by_events, coverage.found_in_same_ledgers
        )
    };
    if coverage.left_out > 0 {
        let _ = write!(
            text,
            " {} older transactions were left out by the limit.",
            coverage.left_out
        );
    }
    text
}

pub fn describe_reason(reason: &UnknownReason) -> String {
    match reason {
        UnknownReason::OriginalMismatch(detail) => {
            format!("the original code did not reproduce the chain: {detail}")
        }
        UnknownReason::StateMissing(detail) => format!("state could not be rebuilt: {detail}"),
        UnknownReason::UnsupportedProtocol(protocol) => {
            format!("Protocol {protocol} is not supported (only 27 and 30)")
        }
        UnknownReason::SelfUpgrade => "the transaction upgraded the contract itself".into(),
        UnknownReason::BeforeHost(code) => format!("failed before the contract ran: {code}"),
        UnknownReason::ResourceLimit => {
            "failed on a declared resource limit the replay did not reproduce".into()
        }
        UnknownReason::NotACall => "not a contract call".into(),
        UnknownReason::Source(detail) => format!("data could not be read: {detail}"),
    }
}

/// Table cells must not end early or start a new row.
fn cell(text: &str) -> String {
    text.replace('|', "\\|").replace(['\n', '\r'], " ")
}

fn change_name(row: &TxVerdict) -> &'static str {
    match (&row.verdict, row.magnitude) {
        (Verdict::Changed(ChangeKind::Balances), Some(Magnitude::Rounding)) => "balances, rounding",
        (Verdict::Changed(ChangeKind::Balances), _) => "balances, material",
        (Verdict::Changed(ChangeKind::Storage), _) => "stored data",
        (Verdict::Changed(ChangeKind::ReturnValue), _) => "return value",
        (Verdict::Changed(ChangeKind::EventsOnly), _) => "events only",
        _ => "",
    }
}

/// The balance changes that differ, as `who: before -> after ASSET`.
fn account_changes(report: &Report, row: &TxVerdict) -> String {
    let changes: Vec<String> = row
        .accounts
        .iter()
        .filter(|a| a.original != a.new)
        .map(|a| {
            let label = report.assets.get(&a.asset);
            let decimals = label.and_then(|l| l.decimals);
            let symbol = label.and_then(|l| l.symbol.clone());
            format!(
                "{}: {} -> {} {}",
                short(&a.address),
                format_amount(a.original, decimals),
                format_amount(a.new, decimals),
                symbol.unwrap_or_else(|| short(&a.asset)),
            )
        })
        .collect();
    if changes.is_empty() {
        return "no balance change".into();
    }
    changes.join("<br>")
}

fn table(
    out: &mut String,
    title: &str,
    detail: &str,
    rows: &[&TxVerdict],
    describe: impl Fn(&TxVerdict) -> String,
) {
    if rows.is_empty() {
        return;
    }
    let _ = writeln!(out, "\n## {title} ({})\n", rows.len());
    let _ = writeln!(out, "| Ledger | Transaction | Call | Caller | {detail} |");
    let _ = writeln!(out, "|---|---|---|---|---|");
    for row in rows.iter().take(MAX_ROWS) {
        let _ = writeln!(
            out,
            "| {} | `{}` | `{}` | {} | {} |",
            row.tx.ledger,
            hex::encode(row.tx.hash),
            cell(&row.function),
            short(&row.source),
            cell(&describe(row))
        );
    }
    if rows.len() > MAX_ROWS {
        let _ = writeln!(out, "\n{} more in the JSON report.", rows.len() - MAX_ROWS);
    }
}

fn counts_table(out: &mut String, counts: &Counts) {
    let rows = [
        ("Same result", counts.matched),
        ("Changed", counts.changed),
        ("Newly failing", counts.newly_failing),
        ("Newly passing", counts.newly_passing),
        ("Not judged", counts.unknown),
        ("Total", counts.total),
    ];
    let _ = writeln!(out, "| Outcome | Transactions |\n|---|---|");
    for (name, value) in rows {
        let _ = writeln!(out, "| {name} | {value} |");
    }
    if counts.rounding + counts.material > 0 {
        let _ = writeln!(
            out,
            "\nBalance changes: {} rounding (at most 0.01%), {} material.",
            counts.rounding, counts.material
        );
    }
}

pub fn to_markdown(report: &Report) -> String {
    let mut out = String::new();
    let code = |hash: Option<[u8; 32]>| hash.map_or("unknown".into(), hex::encode);
    let _ = writeln!(out, "# Backtest report\n");
    let _ = writeln!(out, "Contract `{}`\n", report.target);
    let _ = writeln!(out, "- Original code: `{}`", code(report.old_code));
    if report.new_code.is_some() {
        let _ = writeln!(out, "- New code: `{}`", code(report.new_code));
    }
    let _ = writeln!(out, "- Coverage: {}", coverage_sentence(&report.coverage));
    let _ = writeln!(
        out,
        "- Report ID: `{}`\n",
        hex::encode(report_id(&to_json(report)))
    );
    counts_table(&mut out, &report.counts);

    if !report.totals.is_empty() {
        let _ = writeln!(out, "\n## Paid out by the contract, net\n");
        let _ = writeln!(out, "| Asset | Original code | New code |\n|---|---|---|");
        for total in &report.totals {
            let name = total.symbol.clone().unwrap_or_else(|| short(&total.asset));
            let new = match report.new_code {
                Some(_) => format_amount(total.new_outflow, total.decimals),
                None => "not run".into(),
            };
            let original = format_amount(total.original_outflow, total.decimals);
            let _ = writeln!(out, "| {} | {original} | {new} |", cell(&name));
        }
    }

    let pick = |wanted: fn(&Verdict) -> bool| -> Vec<&TxVerdict> {
        report
            .transactions
            .iter()
            .filter(|r| wanted(&r.verdict))
            .collect()
    };
    let failure = |row: &TxVerdict| {
        let failure = row.new.as_ref().and_then(|n| n.failure.as_ref());
        failure.map_or(String::new(), |f| match f.kind {
            bt_types::FailureKind::Auth => format!("needs a new signature: {}", f.message),
            _ => f.message.clone(),
        })
    };
    let failing = pick(|v| matches!(v, Verdict::NewlyFailing));
    table(
        &mut out,
        "Newly failing",
        "Error on the new code",
        &failing,
        failure,
    );
    let changed = pick(|v| matches!(v, Verdict::Changed(_)));
    table(
        &mut out,
        "Changed",
        "Difference",
        &changed,
        |row| match row.verdict {
            Verdict::Changed(ChangeKind::Balances) => {
                format!("{}<br>{}", change_name(row), account_changes(report, row))
            }
            _ => change_name(row).into(),
        },
    );
    let passing = pick(|v| matches!(v, Verdict::NewlyPassing));
    table(
        &mut out,
        "Newly passing",
        "Original error",
        &passing,
        |row| {
            let failure = row.original.failure.as_ref();
            failure.map_or(String::new(), |f| f.message.clone())
        },
    );
    let unknown = pick(|v| matches!(v, Verdict::Unknown(_)));
    table(&mut out, "Not judged", "Why", &unknown, |row| {
        match &row.verdict {
            Verdict::Unknown(why) => describe_reason(why),
            _ => String::new(),
        }
    });

    let _ = writeln!(
        out,
        "\nEach transaction is replayed alone, from its own recorded state. Effects do not carry \
         over to later transactions, migrations are not run, and a clean report is not proof of \
         safety."
    );
    out
}
