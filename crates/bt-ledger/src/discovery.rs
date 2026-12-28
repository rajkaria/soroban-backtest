//! Finds a contract's past transactions.
//!
//! Events list successful calls that emitted something. Every ledger read on
//! the way is also searched for other calls to the contract, which adds failed
//! and silent ones. Only `scan` reads every ledger.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use async_trait::async_trait;
use bt_types::{Coverage, Discovery, Found, Hash32, SourceError, TxRef};
use futures::stream::{self, StreamExt, TryStreamExt};
use stellar_xdr::LedgerKey;

use crate::capture::Ledgers;
use crate::keys::instance_key;

/// Ledgers one `getEvents` page covers.
const WINDOW: u32 = 10_000;
const PARALLEL: usize = 8;

impl Ledgers {
    /// Calls to `target` in each of the given ledgers.
    async fn calls_in(
        &self,
        target: &LedgerKey,
        ledgers: impl IntoIterator<Item = u32>,
    ) -> Result<Vec<TxRef>, SourceError> {
        let per_ledger: Vec<Vec<TxRef>> = stream::iter(ledgers)
            .map(|seq| async move {
                let view = self.ledger(seq).await?;
                let calls = (0u32..).zip(&view.txs).filter(|(_, tx)| tx.calls(target));
                let refs = calls.map(|(apply_index, tx)| TxRef {
                    ledger: seq,
                    apply_index,
                    hash: tx.hash,
                });
                Ok::<_, SourceError>(refs.collect())
            })
            .buffered(PARALLEL)
            .try_collect()
            .await?;
        Ok(per_ledger.into_iter().flatten().collect())
    }

    /// Reads every ledger in the range. The only complete search.
    pub async fn scan(
        &self,
        target: &str,
        range: Range<u32>,
        limit: usize,
    ) -> Result<Found, SourceError> {
        let mut txs = self.calls_in(&instance_key(target)?, range.clone()).await?;
        let left_out = keep_newest(&mut txs, limit);
        Ok(Found {
            coverage: Coverage {
                from_ledger: range.start,
                to_ledger: range.end.saturating_sub(1),
                complete: true,
                chosen: false,
                found_by_events: 0,
                found_in_same_ledgers: 0,
                left_out,
            },
            txs,
        })
    }
}

/// Drops all but the newest `limit` and returns how many went.
fn keep_newest(txs: &mut Vec<TxRef>, limit: usize) -> u32 {
    let extra = txs.len().saturating_sub(limit);
    txs.drain(..extra);
    extra as u32
}

#[async_trait]
impl Discovery for Ledgers {
    async fn find(
        &self,
        target: &str,
        range: Range<u32>,
        limit: usize,
    ) -> Result<Found, SourceError> {
        let instance = instance_key(target)?;
        let mut by_ledger: BTreeMap<u32, BTreeSet<Hash32>> = BTreeMap::new();
        let mut count = 0;
        let mut start = range.end;
        while start > range.start && count < limit {
            let end = start;
            start = end.saturating_sub(WINDOW).max(range.start);
            for (ledger, hash) in self.rpc.event_txs(target, start, end).await? {
                if by_ledger.entry(ledger).or_default().insert(hash) {
                    count += 1;
                }
            }
        }
        // Newest ledgers first, only as many as the limit needs.
        let mut ledgers = Vec::new();
        let mut covered = 0;
        for (ledger, hashes) in by_ledger.iter().rev() {
            if covered >= limit {
                start = start.max(ledger + 1);
                break;
            }
            covered += hashes.len();
            ledgers.push(*ledger);
        }
        ledgers.reverse();
        let mut txs = self.calls_in(&instance, ledgers).await?;
        let left_out = keep_newest(&mut txs, limit) + (count - covered) as u32;
        let known = |t: &&TxRef| {
            by_ledger
                .get(&t.ledger)
                .is_some_and(|h| h.contains(&t.hash))
        };
        let found_by_events = txs.iter().filter(known).count() as u32;
        Ok(Found {
            coverage: Coverage {
                from_ledger: start,
                to_ledger: range.end.saturating_sub(1),
                complete: false,
                chosen: false,
                found_by_events,
                found_in_same_ledgers: txs.len() as u32 - found_by_events,
                left_out,
            },
            txs,
        })
    }
}
