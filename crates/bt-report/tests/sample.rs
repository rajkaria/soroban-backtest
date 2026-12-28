//! The shared sample report parses, and renders to the stored Markdown.
//!
//! Set `UPDATE_SNAPSHOT=1` to rewrite the snapshot after an intended change.

use std::path::Path;

use bt_report::{to_json, to_markdown};
use bt_types::Report;

fn sample() -> (String, Report) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sample-report.json");
    let text = std::fs::read_to_string(path).unwrap();
    let report = serde_json::from_str(&text).unwrap();
    (text, report)
}

#[test]
fn json_survives_a_round_trip() {
    let (text, report) = sample();
    let again: Report = serde_json::from_slice(&to_json(&report)).unwrap();
    assert_eq!(again, report);
    let (a, b): (serde_json::Value, serde_json::Value) = (
        serde_json::from_str(&text).unwrap(),
        serde_json::to_value(&report).unwrap(),
    );
    assert_eq!(a, b);
}

#[test]
fn markdown_matches_the_snapshot() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/sample-report.md");
    let markdown = to_markdown(&sample().1);
    if std::env::var_os("UPDATE_SNAPSHOT").is_some() {
        std::fs::write(&path, &markdown).unwrap();
    }
    assert_eq!(markdown, std::fs::read_to_string(path).unwrap());
}
