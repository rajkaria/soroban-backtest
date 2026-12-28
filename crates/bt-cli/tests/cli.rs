//! The `backtest` binary: exit codes, streams, and the demo with no network.

use std::path::Path;
use std::process::{Command, Output};

const POOL: &str = "CAS3FL6TLZKDGGSISDBWGGPXT3NRR4DYTZD7YOD3HMYO6LTJUVGRVEAM";

/// Runs with every proxy pointed at a closed port, so any request fails at once.
fn backtest(arguments: &[&str]) -> Output {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut command = Command::new(env!("CARGO_BIN_EXE_backtest"));
    for proxy in ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"] {
        command.env(proxy, "http://127.0.0.1:1");
    }
    command.env_remove("NO_PROXY").current_dir(root);
    command.args(arguments).output().unwrap()
}

/// One line on stderr, nothing on stdout, and the given exit code.
#[track_caller]
fn assert_error(arguments: &[&str], code: i32, text: &str) {
    let output = backtest(arguments);
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(code), "{stderr}");
    assert!(output.stdout.is_empty());
    let errors: Vec<&str> = stderr
        .lines()
        .filter(|l| l.starts_with("error: "))
        .collect();
    assert_eq!(errors.len(), 1, "{stderr}");
    assert!(errors[0].contains(text), "{stderr}");
}

#[test]
fn demo_runs_offline_and_ends_with_the_theft_line() {
    let output = backtest(&["demo"]);
    assert_eq!(output.status.code(), Some(0));
    let text = String::from_utf8(output.stdout).unwrap();
    let last = "Theft: 36 of 36 rejected by the new code. USDC taken: 717,518.9234092 -> 0";
    assert_eq!(text.lines().last(), Some(last), "{text}");
    assert!(text.contains("Earlier calls: 20 replayed"), "{text}");
}

#[test]
fn demo_json_is_the_same_every_time() {
    let first = backtest(&["demo", "--json"]).stdout;
    assert_eq!(first, backtest(&["demo", "--json"]).stdout);
    let report: bt_types::Report = serde_json::from_slice(&first).unwrap();
    // One ordinary call read an entry that has expired since; it must stay visible.
    assert_eq!((report.counts.total, report.counts.unknown), (56, 1));
}

#[test]
fn a_malformed_contract_id_is_a_usage_error() {
    assert_error(&["check", "GABC"], 2, "is not a contract ID");
}

#[test]
fn a_missing_wasm_file_is_a_usage_error() {
    assert_error(
        &["run", POOL, "--new", "no-such.wasm"],
        2,
        "cannot read no-such.wasm",
    );
}

#[test]
fn a_file_that_is_not_wasm_is_a_usage_error() {
    assert_error(
        &["run", POOL, "--new", "Cargo.toml"],
        2,
        "is not a WASM file",
    );
}

#[test]
fn an_unreachable_network_is_a_data_error() {
    assert_error(&["check", POOL], 3, "network");
}

#[test]
fn new_code_is_required_and_given_only_once() {
    assert_error(&["run", POOL], 2, "required");
    let hash = "00".repeat(32);
    let both = ["run", POOL, "--new", "a.wasm", "--new-hash", &hash];
    assert_error(&both, 2, "cannot be used with");
}
