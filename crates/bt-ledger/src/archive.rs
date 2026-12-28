//! The public ledger archive: one zstd file per ledger.

use async_trait::async_trait;
use bt_types::SourceError;
use reqwest::StatusCode;
use stellar_xdr::{LedgerCloseMetaBatch, Limits, ReadXdr};

use crate::cache::DiskCache;
use crate::http::{network_error, with_retries, Failure};
use crate::rpc::Rpc;
use crate::view::{LedgerSource, LedgerView};
use crate::Network;

const PUBNET: &str = "https://aws-public-blockchain.s3.us-east-2.amazonaws.com/v1.1/stellar/ledgers/pubnet";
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
    cache: DiskCache,
    rpc: Rpc,
}

impl ArchiveSource {
    pub fn new(http: reqwest::Client, cache: DiskCache, rpc: Rpc) -> Self {
        Self { http, cache, rpc }
    }

    async fn download(&self, ledger: u32) -> Result<Vec<u8>, SourceError> {
        let url = format!("{PUBNET}/{}", archive_key(ledger));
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
            Ok(body.map_err(|e| Failure::Retry(network_error(&e)))?.to_vec())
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
        let name = format!("{seq}.xdr.zst");
        if let Some(bytes) = self.cache.read(&name) {
            // A damaged cache file is downloaded again.
            if let Ok(view) = decode_off_thread(seq, bytes).await {
                return Ok(view);
            }
        }
        let bytes = self.download(seq).await?;
        self.cache.write(&name, &bytes)?;
        decode_off_thread(seq, bytes).await
    }

    async fn tip(&self) -> Result<u32, SourceError> {
        self.rpc.tip().await
    }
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
    use super::archive_key;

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
