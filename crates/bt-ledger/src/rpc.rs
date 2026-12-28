//! Stellar RPC: events, current ledger entries, and ledgers on testnet.
//!
//! Requests move to the next server when one fails or answers with something
//! that is not JSON, which is how some of them rate-limit.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use bt_types::{Hash32, SourceError};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{json, Value};
use stellar_xdr::{
    LedgerCloseMeta, LedgerEntry, LedgerEntryData, LedgerEntryExt, LedgerKey, Limits, ReadXdr,
    WriteXdr,
};

use crate::http::{network_error, with_retries, Failure};
use crate::view::{LedgerSource, LedgerView};
use crate::Network;

/// `getLedgerEntries` accepts 200 keys per request.
const KEYS_PER_REQUEST: usize = 200;
const EVENTS_PER_PAGE: usize = 1000;

/// An entry as it is now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CurrentEntry {
    /// Carries its real `last_modified_ledger_seq`.
    pub entry: LedgerEntry,
    pub live_until: Option<u32>,
}

/// Looks up entries as they are now. Keys that do not exist are left out.
#[async_trait]
pub trait CurrentState: Send + Sync {
    async fn current(
        &self,
        keys: &[LedgerKey],
    ) -> Result<BTreeMap<LedgerKey, CurrentEntry>, SourceError>;
}

pub struct Rpc {
    http: reqwest::Client,
    urls: Vec<String>,
    /// Index of the server that answered last.
    preferred: AtomicUsize,
}

#[derive(Deserialize)]
struct Reply<T> {
    result: Option<T>,
    error: Option<RpcError>,
}

#[derive(Deserialize)]
struct RpcError {
    message: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Health {
    pub latest_ledger: u32,
    pub oldest_ledger: u32,
}

#[derive(Deserialize)]
struct EventPage {
    events: Vec<EventRow>,
    cursor: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EventRow {
    ledger: u32,
    tx_hash: String,
}

#[derive(Deserialize)]
struct EntriesReply {
    entries: Option<Vec<EntryRow>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EntryRow {
    key: String,
    xdr: String,
    last_modified_ledger_seq: u32,
    live_until_ledger_seq: Option<u32>,
    ext_xdr: Option<String>,
}

#[derive(Deserialize)]
struct LedgersReply {
    ledgers: Vec<LedgerRow>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LedgerRow {
    sequence: u32,
    metadata_xdr: String,
}

fn bad(what: &str, detail: impl ToString) -> SourceError {
    SourceError::BadData {
        from: format!("RPC {what}"),
        detail: detail.to_string(),
    }
}

/// Paging cursors start with a 64-bit ID whose top half is the ledger.
fn cursor_ledger(cursor: &str) -> Option<u32> {
    let id: u64 = cursor.split('-').next()?.parse().ok()?;
    u32::try_from(id >> 32).ok()
}

impl Rpc {
    pub fn new(http: reqwest::Client, urls: Vec<String>) -> Self {
        Self {
            http,
            urls,
            preferred: AtomicUsize::new(0),
        }
    }

    async fn call<T: DeserializeOwned>(
        &self,
        method: &str,
        params: Value,
    ) -> Result<T, SourceError> {
        let mut request = json!({ "jsonrpc": "2.0", "id": 1, "method": method });
        if !params.is_null() {
            request["params"] = params;
        }
        let first = self.preferred.load(Ordering::Relaxed);
        with_retries(|attempt| {
            let index = (first + attempt as usize) % self.urls.len();
            let request = &request;
            async move {
                let url = &self.urls[index];
                let sent = self.http.post(url).json(request).send().await;
                let reply = sent.map_err(|e| Failure::Retry(network_error(&e)))?;
                let status = reply.status();
                let body = reply.bytes().await;
                let body = body.map_err(|e| Failure::Retry(network_error(&e)))?;
                if !status.is_success() {
                    let error = SourceError::Network(format!("{url} answered {status}"));
                    return Err(Failure::Retry(error));
                }
                let reply: Reply<T> = serde_json::from_slice(&body)
                    .map_err(|e| Failure::Retry(bad(method, format!("{e} ({url})"))))?;
                match (reply.result, reply.error) {
                    (Some(result), _) => {
                        self.preferred.store(index, Ordering::Relaxed);
                        Ok(result)
                    }
                    (None, Some(error)) => Err(Failure::Retry(bad(method, error.message))),
                    (None, None) => Err(Failure::Retry(bad(method, "empty reply"))),
                }
            }
        })
        .await
    }

    pub async fn health(&self) -> Result<Health, SourceError> {
        self.call("getHealth", Value::Null).await
    }

    pub async fn tip(&self) -> Result<u32, SourceError> {
        Ok(self.health().await?.latest_ledger)
    }

    /// Transactions with a contract event from `contract` in ledgers `from..to`.
    /// A server searches a limited number of ledgers per page, so an empty page
    /// is not the end: only the cursor says how far it got.
    pub async fn event_txs(
        &self,
        contract: &str,
        from: u32,
        to: u32,
    ) -> Result<Vec<(u32, Hash32)>, SourceError> {
        let mut found = Vec::new();
        if from >= to {
            return Ok(found);
        }
        let filters = json!([{ "type": "contract", "contractIds": [contract] }]);
        let mut params = json!({
            "startLedger": from,
            "endLedger": to,
            "filters": filters,
            "pagination": { "limit": EVENTS_PER_PAGE },
        });
        let mut last_cursor = String::new();
        loop {
            let page: EventPage = self.call("getEvents", params).await?;
            let count = page.events.len();
            for event in page.events.iter().filter(|e| e.ledger < to) {
                let mut hash = Hash32::default();
                hex::decode_to_slice(&event.tx_hash, &mut hash).map_err(|e| bad("getEvents", e))?;
                if !found.contains(&(event.ledger, hash)) {
                    found.push((event.ledger, hash));
                }
            }
            let Some(cursor) = page.cursor.filter(|c| *c != last_cursor) else {
                break;
            };
            let reached = cursor_ledger(&cursor).ok_or_else(|| bad("getEvents", "bad cursor"))?;
            if reached >= to || (reached + 1 >= to && count < EVENTS_PER_PAGE) {
                break;
            }
            params = json!({
                "filters": filters,
                "pagination": { "limit": EVENTS_PER_PAGE, "cursor": cursor },
            });
            last_cursor = cursor;
        }
        Ok(found)
    }
}

#[async_trait]
impl CurrentState for Rpc {
    async fn current(
        &self,
        keys: &[LedgerKey],
    ) -> Result<BTreeMap<LedgerKey, CurrentEntry>, SourceError> {
        const METHOD: &str = "getLedgerEntries";
        let mut found = BTreeMap::new();
        for chunk in keys.chunks(KEYS_PER_REQUEST) {
            let encoded = chunk
                .iter()
                .map(|key| key.to_xdr_base64(Limits::none()))
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| bad(METHOD, e))?;
            let reply: EntriesReply = self.call(METHOD, json!({ "keys": encoded })).await?;
            for row in reply.entries.unwrap_or_default() {
                let key = LedgerKey::from_xdr_base64(&row.key, Limits::none())
                    .map_err(|e| bad(METHOD, e))?;
                let data = LedgerEntryData::from_xdr_base64(&row.xdr, Limits::none())
                    .map_err(|e| bad(METHOD, e))?;
                let ext = match &row.ext_xdr {
                    Some(ext) => LedgerEntryExt::from_xdr_base64(ext, Limits::none())
                        .map_err(|e| bad(METHOD, e))?,
                    None => LedgerEntryExt::V0,
                };
                let entry = LedgerEntry {
                    last_modified_ledger_seq: row.last_modified_ledger_seq,
                    data,
                    ext,
                };
                let live_until = row.live_until_ledger_seq.filter(|l| *l > 0);
                found.insert(key, CurrentEntry { entry, live_until });
            }
        }
        Ok(found)
    }
}

/// Ledgers from RPC `getLedgers`. Reaches back only as far as the server keeps them.
pub struct RpcLedgerSource {
    rpc: Rpc,
    network: Network,
}

impl RpcLedgerSource {
    pub fn new(rpc: Rpc, network: Network) -> Self {
        Self { rpc, network }
    }
}

#[async_trait]
impl LedgerSource for RpcLedgerSource {
    async fn ledger(&self, seq: u32) -> Result<LedgerView, SourceError> {
        const METHOD: &str = "getLedgers";
        let params = json!({ "startLedger": seq, "pagination": { "limit": 1 } });
        let reply: LedgersReply = self.rpc.call(METHOD, params).await?;
        let row = reply
            .ledgers
            .into_iter()
            .find(|l| l.sequence == seq)
            .ok_or(SourceError::NoLedger(seq))?;
        let passphrase = self.network.passphrase();
        tokio::task::spawn_blocking(move || {
            LedgerCloseMeta::from_xdr_base64(&row.metadata_xdr, Limits::none())
                .map_err(|e| e.to_string())
                .and_then(|meta| LedgerView::new(meta, passphrase))
                .map_err(|e| bad(METHOD, e))
        })
        .await
        .map_err(|e| bad(METHOD, e))?
    }

    async fn tip(&self) -> Result<u32, SourceError> {
        self.rpc.tip().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake_server::{serve, Server};
    use crate::http;

    fn rpc(server: &Server) -> Rpc {
        Rpc::new(http::client().unwrap(), vec![server.url.clone()])
    }

    fn ok(result: Value) -> (u16, String) {
        (
            200,
            json!({ "jsonrpc": "2.0", "id": 1, "result": result }).to_string(),
        )
    }

    fn cursor(ledger: u64) -> String {
        format!("{:019}-4294967295", (ledger << 32) - 1 + (1 << 32))
    }

    #[tokio::test]
    async fn rate_limits_and_html_replies_are_retried() {
        let server = serve(vec![
            (429, "slow down".into()),
            (200, "<html>busy</html>".into()),
            ok(json!({ "latestLedger": 7, "oldestLedger": 1 })),
        ])
        .await;
        assert_eq!(rpc(&server).tip().await.unwrap(), 7);
        assert_eq!(server.requests.lock().unwrap().len(), 3);
    }

    #[tokio::test]
    async fn an_empty_page_does_not_end_paging() {
        let hash = "ab".repeat(32);
        let server = serve(vec![
            ok(json!({ "events": [], "cursor": cursor(150) })),
            ok(json!({
                "events": [{ "ledger": 190, "txHash": hash }, { "ledger": 190, "txHash": hash }],
                "cursor": cursor(199),
            })),
        ])
        .await;
        let found = rpc(&server).event_txs("C", 100, 200).await.unwrap();
        assert_eq!(found, vec![(190, [0xab; 32])]);
        let requests = server.requests.lock().unwrap();
        assert_eq!(requests[0]["params"]["startLedger"], 100);
        assert_eq!(requests[1]["params"]["pagination"]["cursor"], cursor(150));
    }

    #[tokio::test]
    async fn the_next_server_is_tried_after_a_failure() {
        let good = serve(vec![ok(json!({ "latestLedger": 9, "oldestLedger": 1 }))]).await;
        let urls = vec!["http://127.0.0.1:1".into(), good.url.clone()];
        let rpc = Rpc::new(http::client().unwrap(), urls);
        assert_eq!(rpc.tip().await.unwrap(), 9);
        assert_eq!(rpc.preferred.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn cursors_name_their_ledger() {
        assert_eq!(
            cursor_ledger("0284450658902343679-4294967295"),
            Some(66_228_829)
        );
        assert_eq!(cursor_ledger("nonsense"), None);
    }
}
