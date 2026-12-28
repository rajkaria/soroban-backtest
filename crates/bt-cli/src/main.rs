//! `backtest`: replays a contract's past transactions against new code.

use std::io::{IsTerminal, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use bt_cli::commands::{self, NewCode, Search};
use bt_cli::error::CommandError;
use bt_cli::{demo, serve, text};
use bt_ledger::Network;
use bt_report::{to_json, to_markdown};
use bt_types::{Hash32, Report};
use clap::{Args, Parser, Subcommand, ValueEnum};

/// Before you upgrade a Stellar contract, run the new code against the real
/// transactions the old code handled, and see whose outcome changes.
///
/// Exit codes: 0 no differences, 1 changed or newly failing transactions,
/// 2 usage error, 3 network or data error, 4 nothing could be judged.
#[derive(Parser)]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Replay the Comet theft of 25 August 2026 on the fixed code, offline
    Demo {
        #[command(flatten)]
        output: Output,
    },
    /// Replay a contract's transactions on its original code and print the match rate
    Check {
        /// Contract to test (C...)
        contract: String,
        #[command(flatten)]
        search: SearchArgs,
        #[command(flatten)]
        output: Output,
    },
    /// Replay a contract's transactions on its original code and on new code
    Run {
        /// Contract to test (C...)
        contract: String,
        /// WASM file with the new code
        #[arg(long, value_name = "FILE", required_unless_present = "new_hash")]
        new: Option<PathBuf>,
        /// Hash of new code already uploaded to the network
        #[arg(long, value_name = "HEX", conflicts_with = "new", value_parser = parse_hash)]
        new_hash: Option<Hash32>,
        /// Exit with 0 when the only differences are of this kind
        #[arg(long, value_enum)]
        allow: Option<Allow>,
        #[command(flatten)]
        search: SearchArgs,
        #[command(flatten)]
        output: Output,
    },
    /// Serve the web page on localhost, with replays of any contract
    Serve {
        #[arg(long, default_value_t = 8420)]
        port: u16,
        #[arg(long, default_value = "mainnet")]
        network: Network,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum Allow {
    EventsOnly,
}

#[derive(Args)]
struct SearchArgs {
    /// Most transactions to replay, newest first
    #[arg(long, default_value_t = 200, value_parser = clap::value_parser!(u32).range(1..))]
    limit: u32,
    /// First ledger to search
    #[arg(long, value_name = "LEDGER")]
    from: Option<u32>,
    /// Last ledger to search
    #[arg(long, value_name = "LEDGER")]
    to: Option<u32>,
    /// Read every ledger in the range, or the last N; also finds failed and silent calls
    #[arg(long, value_name = "N", num_args = 0..=1)]
    scan: Option<Option<u32>>,
    #[arg(long, default_value = "mainnet")]
    network: Network,
}

#[derive(Args)]
#[group(multiple = false)]
struct Output {
    /// Print the full report as JSON
    #[arg(long)]
    json: bool,
    /// Print the report as Markdown
    #[arg(long)]
    md: bool,
}

fn parse_hash(text: &str) -> Result<Hash32, String> {
    let mut hash = Hash32::default();
    hex::decode_to_slice(text, &mut hash)
        .map_err(|_| "expected 64 hexadecimal characters".to_string())?;
    Ok(hash)
}

impl SearchArgs {
    fn search(&self) -> Search {
        Search {
            limit: self.limit as usize,
            from: self.from,
            to: self.to,
            scan: self.scan,
        }
    }
}

/// Progress goes to stderr, so stdout holds only the report. No total means the
/// search is still running.
fn show_progress(done: usize, total: usize) {
    if total == 0 {
        eprintln!("finding transactions");
    } else if std::io::stderr().is_terminal() {
        let end = if done == total { "\n" } else { "" };
        eprint!("\rreplayed {done} of {total}{end}");
    }
}

fn print(text: &[u8]) -> Result<(), CommandError> {
    match std::io::stdout().write_all(text) {
        // The reader closed the pipe, as `head` does.
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
        other => other.map_err(|e| CommandError::Io(format!("cannot write the report: {e}"))),
    }
}

fn print_report(
    report: &Report,
    output: &Output,
    summary: impl FnOnce() -> String,
) -> Result<(), CommandError> {
    if output.json {
        print(&to_json(report))
    } else if output.md {
        print(to_markdown(report).as_bytes())
    } else {
        print(summary().as_bytes())
    }
}

async fn replay(
    contract: &str,
    new: Option<NewCode>,
    allow: Option<Allow>,
    search: &SearchArgs,
    output: &Output,
) -> Result<u8, CommandError> {
    let ledgers = commands::open(search.network)?;
    let report = commands::run(&ledgers, contract, new, &search.search(), &show_progress).await?;
    print_report(&report, output, || text::summary(&report))?;
    Ok(commands::exit_code(&report, allow.is_some()))
}

async fn execute(cli: Cli) -> Result<u8, CommandError> {
    match cli.command {
        Command::Demo { output } => {
            let demo = demo::demo(&show_progress).await?;
            print_report(&demo.report, &output, || text::demo_summary(&demo))?;
            // The demo shows differences on purpose; it succeeds when it ran.
            Ok(0)
        }
        Command::Check {
            contract,
            search,
            output,
        } => replay(&contract, None, None, &search, &output).await,
        Command::Run {
            contract,
            new,
            new_hash,
            allow,
            search,
            output,
        } => {
            let code = new.map(NewCode::File).or(new_hash.map(NewCode::Hash));
            replay(&contract, code, allow, &search, &output).await
        }
        Command::Serve { port, network } => {
            serve::serve(commands::open(network)?, port).await?;
            Ok(0)
        }
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    match execute(Cli::parse()).await {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::from(error.exit_code())
        }
    }
}
