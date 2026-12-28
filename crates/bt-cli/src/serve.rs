//! The web page on localhost, with an API to replay any contract.
//!
//! The server listens on 127.0.0.1 only. It rejects requests whose `Host` is
//! not local and takes JSON bodies only, so no other website can start a run.

use std::sync::{Arc, Mutex};

use axum::extract::{DefaultBodyLimit, Path, Request, State};
use axum::http::{header, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine;
use bt_ledger::Ledgers;
use bt_report::to_json;
use bt_types::Hash32;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::commands::{self, NewCode, Search, MAX_WASM_BYTES};
use crate::error::CommandError;

/// Built from `web/` by `scripts/build-page.sh`.
const PAGE: &str = include_str!("../page/index.html");
const THEFT_REPORT: &str = include_str!("../page/reports/comet-theft.json");
const LIVE_REPORT: &str = include_str!("../page/reports/comet-live.json");
const TRANSACTIONS_PER_RUN: usize = 200;

struct App {
    ledgers: Ledgers,
    jobs: Mutex<Vec<Job>>,
}

struct Job {
    done: usize,
    total: usize,
    result: Option<Result<Vec<u8>, String>>,
}

#[derive(Deserialize)]
struct RunRequest {
    contract: String,
    /// New code as base64, or
    wasm: Option<String>,
    /// the hash of code already on the network. Neither runs only the original code.
    new_hash: Option<String>,
}

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum JobState {
    Running { done: usize, total: usize },
    Failed { error: String },
}

fn problem(status: StatusCode, text: &str) -> Response {
    (status, Json(json!({ "error": text }))).into_response()
}

impl App {
    fn jobs(&self) -> std::sync::MutexGuard<'_, Vec<Job>> {
        self.jobs.lock().unwrap_or_else(|e| e.into_inner())
    }
}

fn new_code(request: &RunRequest) -> Result<Option<NewCode>, String> {
    match (&request.wasm, &request.new_hash) {
        (Some(_), Some(_)) => Err("send a WASM file or a code hash, not both".into()),
        (Some(wasm), None) => {
            let wasm = base64::engine::general_purpose::STANDARD
                .decode(wasm)
                .map_err(|_| "`wasm` is not base64")?;
            Ok(Some(NewCode::Bytes(wasm)))
        }
        (None, Some(text)) => {
            let mut hash = Hash32::default();
            hex::decode_to_slice(text.trim(), &mut hash)
                .map_err(|_| "a code hash is 64 hexadecimal characters")?;
            Ok(Some(NewCode::Hash(hash)))
        }
        (None, None) => Ok(None),
    }
}

async fn start(State(app): State<Arc<App>>, Json(request): Json<RunRequest>) -> Response {
    let new = match new_code(&request) {
        Ok(new) => new,
        Err(text) => return problem(StatusCode::BAD_REQUEST, &text),
    };
    let contract = request.contract.trim().to_string();
    if let Err(error) = commands::require_contract_id(&contract) {
        return problem(StatusCode::BAD_REQUEST, &error.to_string());
    }
    let id = {
        let mut jobs = app.jobs();
        if jobs.iter().any(|job| job.result.is_none()) {
            let text = "another replay is still running; wait for it to finish";
            return problem(StatusCode::CONFLICT, text);
        }
        // Finished reports are large, so only the latest is kept.
        if let Some(last) = jobs.last_mut() {
            last.result = Some(Err("a newer replay replaced this one".into()));
        }
        jobs.push(Job {
            done: 0,
            total: 0,
            result: None,
        });
        jobs.len() - 1
    };
    let worker = app.clone();
    // Replaying is mostly computation. On a thread of its own it cannot hold up
    // the threads that serve the page and fetch ledgers.
    let runtime = tokio::runtime::Handle::current();
    let run = tokio::task::spawn_blocking(move || {
        let search = Search {
            limit: TRANSACTIONS_PER_RUN,
            from: None,
            to: None,
            scan: None,
        };
        let progress = |done, total| {
            let mut jobs = worker.jobs();
            (jobs[id].done, jobs[id].total) = (done, total);
        };
        let run = commands::run(&worker.ledgers, &contract, new, &search, &progress);
        let report = runtime.block_on(run);
        report.map(|r| to_json(&r)).map_err(|e| e.to_string())
    });
    // Waiting in a second task turns a crash into a failed job, not a stuck one.
    tokio::spawn(async move {
        let result = run.await;
        let result = result.unwrap_or_else(|_| Err("the replay stopped unexpectedly".into()));
        app.jobs()[id].result = Some(result);
    });
    (StatusCode::ACCEPTED, Json(json!({ "id": id }))).into_response()
}

async fn status(State(app): State<Arc<App>>, Path(id): Path<usize>) -> Response {
    let jobs = app.jobs();
    let Some(job) = jobs.get(id) else {
        return problem(StatusCode::NOT_FOUND, "no such replay");
    };
    match &job.result {
        None => Json(JobState::Running {
            done: job.done,
            total: job.total,
        })
        .into_response(),
        Some(Err(error)) => Json(JobState::Failed {
            error: error.clone(),
        })
        .into_response(),
        Some(Ok(report)) => json_file(report.clone()),
    }
}

fn json_file(body: impl IntoResponse) -> Response {
    ([(header::CONTENT_TYPE, "application/json")], body).into_response()
}

/// A page on another site can point its own name at 127.0.0.1; its `Host` gives it away.
async fn local_only(request: Request, next: Next) -> Response {
    let host = request.headers().get(header::HOST);
    let host = host.and_then(|h| h.to_str().ok()).unwrap_or_default();
    let name = host.rsplit_once(':').map_or(host, |(name, _)| name);
    if matches!(name, "127.0.0.1" | "localhost") {
        next.run(request).await
    } else {
        problem(
            StatusCode::FORBIDDEN,
            "this server answers only to localhost",
        )
    }
}

fn router(app: Arc<App>) -> Router {
    Router::new()
        .route("/", get(|| async { Html(PAGE) }))
        .route(
            "/reports/comet-theft.json",
            get(|| async { json_file(THEFT_REPORT) }),
        )
        .route(
            "/reports/comet-live.json",
            get(|| async { json_file(LIVE_REPORT) }),
        )
        .route(
            "/api/info",
            get(|| async { Json(json!({ "backtest": env!("CARGO_PKG_VERSION") })) }),
        )
        .route("/api/run", post(start))
        .route("/api/run/{id}", get(status))
        // Base64 adds a third; the rest is the other fields.
        .layer(DefaultBodyLimit::max(MAX_WASM_BYTES / 3 * 4 + 4096))
        .layer(middleware::from_fn(local_only))
        .with_state(app)
}

pub async fn serve(ledgers: Ledgers, port: u16) -> Result<(), CommandError> {
    let app = Arc::new(App {
        ledgers,
        jobs: Mutex::default(),
    });
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
        .await
        .map_err(|e| CommandError::Usage(format!("cannot listen on port {port}: {e}")))?;
    let address = listener.local_addr();
    let address = address.map_err(|e| CommandError::Io(e.to_string()))?;
    eprintln!("open http://{address}/ (Ctrl-C stops it)");
    axum::serve(listener, router(app))
        .with_graceful_shutdown(async {
            // Without a signal handler Ctrl-C still ends the process.
            let _ = tokio::signal::ctrl_c().await;
        })
        .await
        .map_err(|e| CommandError::Io(e.to_string()))
}

#[cfg(test)]
mod tests {
    use bt_ledger::{DiskCache, Network};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    use super::*;

    const LOCAL: &str = "127.0.0.1:8420";

    fn app() -> Arc<App> {
        let dir = std::env::temp_dir().join("backtest-serve-tests");
        let cache = DiskCache::with_limit(dir, 0);
        Arc::new(App {
            ledgers: Ledgers::open(Network::Mainnet, cache).unwrap(),
            jobs: Mutex::default(),
        })
    }

    /// Sends one request over a real socket and returns the whole reply.
    async fn send(app: &Arc<App>, request: String) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let server = axum::serve(listener, router(app.clone()));
        let server = tokio::spawn(async move { server.await });
        client.write_all(request.as_bytes()).await.unwrap();
        let mut reply = Vec::new();
        // A refused body can end in a reset after the reply was sent.
        let _ = client.read_to_end(&mut reply).await;
        server.abort();
        String::from_utf8(reply).unwrap()
    }

    fn get(path: &str, host: &str) -> String {
        format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n")
    }

    fn post(body: &str, content_type: &str) -> String {
        format!(
            "POST /api/run HTTP/1.1\r\nHost: {LOCAL}\r\nConnection: close\r\n\
             Content-Type: {content_type}\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
    }

    fn run_request(wasm: &str) -> String {
        let pool = "CAS3FL6TLZKDGGSISDBWGGPXT3NRR4DYTZD7YOD3HMYO6LTJUVGRVEAM";
        format!(r#"{{"contract":"{pool}","wasm":"{wasm}"}}"#)
    }

    #[track_caller]
    fn assert_status(reply: &str, status: u16) {
        assert!(reply.starts_with(&format!("HTTP/1.1 {status} ")), "{reply}");
    }

    #[tokio::test]
    async fn the_page_and_its_reports_are_served() {
        let app = app();
        for path in [
            "/",
            "/reports/comet-theft.json",
            "/reports/comet-live.json",
            "/api/info",
        ] {
            assert_status(&send(&app, get(path, LOCAL)).await, 200);
        }
        for report in [THEFT_REPORT, LIVE_REPORT] {
            serde_json::from_str::<bt_types::Report>(report).unwrap();
        }
    }

    #[tokio::test]
    async fn another_host_name_is_refused() {
        let reply = send(&app(), get("/api/info", "evil.example:8420")).await;
        assert_status(&reply, 403);
    }

    #[tokio::test]
    async fn a_form_from_another_site_cannot_start_a_replay() {
        let app = app();
        let reply = send(&app, post(r#"{"contract":"C"}"#, "text/plain")).await;
        assert_status(&reply, 415);
        assert!(app.jobs().is_empty());
    }

    #[tokio::test]
    async fn a_large_body_is_refused() {
        let body = format!(r#"{{"contract":"C","wasm":"{}"}}"#, "A".repeat(400_000));
        let reply = send(&app(), post(&body, "application/json")).await;
        assert_status(&reply, 413);
    }

    #[tokio::test]
    async fn only_one_replay_runs_at_a_time() {
        let app = app();
        app.jobs().push(Job {
            done: 1,
            total: 2,
            result: None,
        });
        let reply = send(&app, post(&run_request("AA=="), "application/json")).await;
        assert_status(&reply, 409);
        let state = send(&app, get("/api/run/0", LOCAL)).await;
        assert!(
            state.ends_with(r#"{"status":"running","done":1,"total":2}"#),
            "{state}"
        );
    }

    #[tokio::test]
    async fn a_bad_contract_id_is_refused_at_once() {
        let app = app();
        let reply = send(&app, post(r#"{"contract":"GABC"}"#, "application/json")).await;
        assert_status(&reply, 400);
        assert!(reply.contains("is not a contract ID"), "{reply}");
        assert!(app.jobs().is_empty());
    }

    #[tokio::test]
    async fn a_failed_replay_gives_its_reason() {
        let app = app();
        let reply = send(&app, post(&run_request("AA=="), "application/json")).await;
        assert_status(&reply, 202);
        let state = loop {
            let state = send(&app, get("/api/run/0", LOCAL)).await;
            if !state.contains("running") {
                break state;
            }
        };
        assert!(state.contains("is not a WASM file"), "{state}");
        assert_status(&send(&app, get("/api/run/7", LOCAL)).await, 404);
    }

    #[test]
    fn new_code_is_a_file_or_a_hash() {
        let request = |wasm: Option<&str>, hash: Option<&str>| RunRequest {
            contract: String::new(),
            wasm: wasm.map(Into::into),
            new_hash: hash.map(Into::into),
        };
        assert!(matches!(new_code(&request(None, None)), Ok(None)));
        assert!(matches!(
            new_code(&request(Some("AGFzbQ=="), None)),
            Ok(Some(NewCode::Bytes(_)))
        ));
        assert!(new_code(&request(Some("not base64!"), None)).is_err());
        assert!(new_code(&request(None, Some("abc"))).is_err());
        assert!(new_code(&request(Some("AGFzbQ=="), Some(&"00".repeat(32)))).is_err());
    }
}
