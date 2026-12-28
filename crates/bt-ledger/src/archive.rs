//! The public ledger archive: one zstd file per ledger.

use std::time::Duration;

use async_trait::async_trait;
use bt_types::SourceError;
use reqwest::StatusCode;
use stellar_xdr::{LedgerCloseMetaBatch, Limits, ReadXdr};

use crate::cache::DiskCache;
use crate::http::{network_error, with_retries, Failure};
use crate::rpc::{Rpc, RpcLedgerSource};
use crate::view::{LedgerSource, LedgerView};
use crate::Network;

const PUBNET: &str =
    "https://aws-public-blockchain.s3.us-east-2.amazonaws.com/v1.1/stellar/ledgers/pubnet";
/// The archive publishes a ledger some seconds after it closes. One this close to
/// the tip is on its way, not lost.
const PUBLISHING: u32 = 200;
const WAIT: Duration = Duration::from_secs(3);
const WAITS: u32 = 20;
const LEDGERS_PER_PARTITION: u32 = 64_000;
/// Decoded ledgers are about 2 MB; anything far above that is not a ledger.
const MAX_LEDGER_BYTES: usize = 256 * 1024 * 1024;

/// Object name of a ledger. Names count down so that listings start at the newest.
pub fn archive_key(ledger: u32) -> String {
    let start = ledger - ledger % LEDGERS_PER_PARTITION;
    let end = start + (LEDGERS_PER_PARTITION - 1);
    format!(
        "{:08X}--{start}-{end}/{:08X}--{ledger}.xdr.zst",
        u32::MAX - start,
        u32::MAX - ledger
    )
}

/// Mainnet ledgers from the archive, cached on disk.
pub struct ArchiveSource {
    http: reqwest::Client,
    base: String,
    cache: DiskCache,
    rpc: RpcLedgerSource,
}

impl ArchiveSource {
    pub fn new(http: reqwest::Client, cache: DiskCache, rpc: Rpc) -> Self {
        Self {
            http,
            base: PUBNET.into(),
            cache,
            rpc: RpcLedgerSource::new(rpc, Network::Mainnet),
        }
    }

    /// A ledger the archive does not hold yet: from RPC if a server offers whole
    /// ledgers, else from the archive once it is published.
    async fn newest(&self, seq: u32) -> Result<LedgerView, SourceError> {
        if self.tip().await?.saturating_sub(seq) > PUBLISHING {
            return Err(SourceError::NoLedger(seq));
        }
        for _ in 0..WAITS {
            if let Ok(view) = self.rpc.ledger(seq).await {
                return Ok(view);
            }
            tokio::time::sleep(WAIT).await;
            match self.published(seq).await {
                Err(SourceError::NoLedger(_)) => {}
                other => return other,
            }
        }
        Err(SourceError::NoLedger(seq))
    }

    async fn published(&self, seq: u32) -> Result<LedgerView, SourceError> {
        let bytes = self.download(seq).await?;
        self.cache.write(&cache_name(seq), &bytes)?;
        decode_off_thread(seq, bytes).await
    }

    async fn download(&self, ledger: u32) -> Result<Vec<u8>, SourceError> {
        let url = format!("{}/{}", self.base, archive_key(ledger));
        with_retries(|_| async {
            let reply = self.http.get(&url).send().await;
            let reply = reply.map_err(|e| Failure::Retry(network_error(&e)))?;
            match reply.status() {
                StatusCode::OK => {}
                StatusCode::NOT_FOUND => return Err(Failure::Fatal(SourceError::NoLedger(ledger))),
                status => {
                    let error = SourceError::Network(format!("ledger archive answered {status}"));
                    return Err(Failure::Retry(error));
                }
            }
            let body = reply.bytes().await;
            Ok(body
                .map_err(|e| Failure::Retry(network_error(&e)))?
                .to_vec())
        })
        .await
    }
}

fn decode(ledger: u32, compressed: &[u8]) -> Result<LedgerView, SourceError> {
    let bad = |detail: String| SourceError::BadData {
        from: format!("ledger {ledger} in the archive"),
        detail,
    };
    let raw = zstd::bulk::decompress(compressed, MAX_LEDGER_BYTES)
        .or_else(|_| zstd::decode_all(compressed))
        .map_err(|e| bad(e.to_string()))?;
    let limits = Limits {
        depth: 1000,
        len: raw.len(),
    };
    let batch = LedgerCloseMetaBatch::from_xdr(&raw, limits).map_err(|e| bad(e.to_string()))?;
    let meta = batch
        .ledger_close_metas
        .into_vec()
        .into_iter()
        .next()
        .ok_or_else(|| bad("the file is empty".into()))?;
    let view = LedgerView::new(meta, Network::Mainnet.passphrase()).map_err(bad)?;
    if view.sequence() != ledger {
        return Err(bad(format!("it holds ledger {}", view.sequence())));
    }
    Ok(view)
}

#[async_trait]
impl LedgerSource for ArchiveSource {
    async fn ledger(&self, seq: u32) -> Result<LedgerView, SourceError> {
        if let Some(bytes) = self.cache.read(&cache_name(seq)) {
            // A damaged cache file is downloaded again.
            if let Ok(view) = decode_off_thread(seq, bytes).await {
                return Ok(view);
            }
        }
        match self.published(seq).await {
            Err(SourceError::NoLedger(_)) => self.newest(seq).await,
            other => other,
        }
    }

    async fn tip(&self) -> Result<u32, SourceError> {
        self.rpc.tip().await
    }
}

fn cache_name(seq: u32) -> String {
    format!("{seq}.xdr.zst")
}

async fn decode_off_thread(seq: u32, bytes: Vec<u8>) -> Result<LedgerView, SourceError> {
    tokio::task::spawn_blocking(move || decode(seq, &bytes))
        .await
        .map_err(|e| SourceError::BadData {
            from: format!("ledger {seq}"),
            detail: e.to_string(),
        })?
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use stellar_xdr::{
        GeneralizedTransactionSet, LedgerCloseMeta, LedgerCloseMetaV2, LedgerHeaderHistoryEntry,
        TransactionSetV1, WriteXdr,
    };

    use super::*;
    use crate::fake_server::serve;
    use crate::http;

    fn empty_ledger(seq: u32) -> String {
        let mut ledger_header = LedgerHeaderHistoryEntry::default();
        ledger_header.header.ledger_seq = seq;
        let meta = LedgerCloseMeta::V2(LedgerCloseMetaV2 {
            ledger_header,
            tx_set: GeneralizedTransactionSet::V1(TransactionSetV1::default()),
            ..LedgerCloseMetaV2::default()
        });
        meta.to_xdr_base64(Limits::none()).unwrap()
    }

    fn reply(result: serde_json::Value) -> (u16, String) {
        (200, json!({ "id": 1, "result": result }).to_string())
    }

    async fn source(tip: u32, replies: Vec<(u16, String)>) -> ArchiveSource {
        let archive = serve(vec![(404, String::new())]).await;
        let mut all = vec![reply(json!({ "latestLedger": tip, "oldestLedger": 1 }))];
        all.extend(replies);
        let client = http::client().unwrap();
        let rpc = Rpc::new(client.clone(), vec![serve(all).await.url]);
        let cache = DiskCache::with_limit(std::env::temp_dir().join("backtest-no-cache"), 0);
        ArchiveSource {
            base: archive.url,
            ..ArchiveSource::new(client, cache, rpc)
        }
    }

    #[tokio::test]
    async fn a_ledger_not_published_yet_comes_from_rpc() {
        let row = json!({ "sequence": 500, "metadataXdr": empty_ledger(500) });
        let source = source(510, vec![reply(json!({ "ledgers": [row] }))]).await;
        assert_eq!(source.ledger(500).await.unwrap().sequence(), 500);
    }

    #[tokio::test]
    async fn an_old_ledger_the_archive_lacks_is_an_error() {
        let error = source(5000, vec![]).await.ledger(500).await.err();
        assert!(matches!(error, Some(SourceError::NoLedger(500))));
    }

    #[test]
    fn names_match_the_published_archive() {
        assert_eq!(
            archive_key(66_221_405),
            "FC0E3BFF--66176000-66239999/FC0D8AA2--66221405.xdr.zst"
        );
        assert_eq!(
            archive_key(64_112_891),
            "FC2E75FF--64064000-64127999/FC2DB704--64112891.xdr.zst"
        );
    }
}
