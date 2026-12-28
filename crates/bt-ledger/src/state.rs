//! Finds the value a ledger key had when a transaction's operation started.
//!
//! The rules, in order: the transaction's own metadata; changes elsewhere in the
//! same ledger; today's value if it is older than the ledger; following
//! `lastModifiedLedgerSeq` back one change at a time; and reading the ledgers
//! around the transaction. A key that is absent today is assumed absent then.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use bt_types::{Origin, SourceError};
use futures::stream::{self, StreamExt, TryStreamExt};
use stellar_xdr::{LedgerEntry, LedgerEntryChange, LedgerEntryData, LedgerKey};

use crate::keys::{is_temporary, ttl_key};
use crate::memory::RecentLedgers;
use crate::rpc::{CurrentEntry, CurrentState};
use crate::view::{Position, Step};

/// Changes to follow before trying the ledgers right after the transaction.
const SHORT_WALK: u32 = 12;
const LONG_WALK: u32 = 200;
const NEAR: u32 = 64;
const FAR: u32 = 500;
/// Ledgers read at once by a scan, and keys walked at once.
const PARALLEL: usize = 16;

/// A key's value at the transaction's position.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resolved {
    pub entry: Option<LedgerEntry>,
    pub live_until: Option<u32>,
    pub origin: Origin,
}

/// A value known to hold for every ledger strictly between two changes.
#[derive(Clone)]
struct Span {
    after: u32,
    before: u32,
    entry: LedgerEntry,
    /// Ledger whose metadata gave the value; `None` for today's value.
    seen_in: Option<u32>,
}

#[derive(Default)]
struct Known {
    current: BTreeMap<LedgerKey, Option<CurrentEntry>>,
    spans: BTreeMap<LedgerKey, Vec<Span>>,
}

pub struct Rebuilder {
    ledgers: Arc<RecentLedgers>,
    current: Arc<dyn CurrentState>,
    known: Mutex<Known>,
}

type Value = (Option<LedgerEntry>, Origin);

/// The value before a change, if the change records it.
fn value_before(change: &LedgerEntryChange) -> Option<Option<LedgerEntry>> {
    match change {
        LedgerEntryChange::State(e) | LedgerEntryChange::Restored(e) => Some(Some(e.clone())),
        LedgerEntryChange::Created(_) => Some(None),
        LedgerEntryChange::Updated(_) | LedgerEntryChange::Removed(_) => None,
    }
}

fn value_after(change: &LedgerEntryChange) -> Option<LedgerEntry> {
    match change {
        LedgerEntryChange::Created(e)
        | LedgerEntryChange::Updated(e)
        | LedgerEntryChange::State(e)
        | LedgerEntryChange::Restored(e) => Some(e.clone()),
        LedgerEntryChange::Removed(_) => None,
    }
}

/// Rules 1 and 2: the value according to the transaction's own ledger.
fn local_value(changes: &[(Position, &LedgerEntryChange)], index: u32) -> Option<Value> {
    let operation = Position::Apply(index, Step::Operation);
    let own = changes.iter().find(|(p, _)| *p == operation);
    if let Some(value) = own.and_then(|(_, c)| value_before(c)) {
        return Some((value, Origin::OwnMeta));
    }
    if let Some((position, change)) = changes.iter().rev().find(|(p, _)| *p < operation) {
        let own = *position == Position::Apply(index, Step::Before);
        let origin = if own { Origin::OwnMeta } else { Origin::SameLedger };
        return Some((value_after(change), origin));
    }
    let next = changes.iter().find(|(p, _)| *p > operation);
    let value = next.and_then(|(_, c)| value_before(c))?;
    Some((value, Origin::SameLedger))
}

fn live_until_of(entry: &LedgerEntry) -> Option<u32> {
    match &entry.data {
        LedgerEntryData::Ttl(ttl) => Some(ttl.live_until_ledger_seq),
        _ => None,
    }
}

impl Rebuilder {
    pub fn new(ledgers: Arc<RecentLedgers>, current: Arc<dyn CurrentState>) -> Self {
        Self {
            ledgers,
            current,
            known: Mutex::default(),
        }
    }

    fn known(&self) -> std::sync::MutexGuard<'_, Known> {
        self.known.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Values of `keys` for the transaction at `index` of `ledger`. Keys that
    /// cannot be resolved are returned as errors naming the key.
    pub async fn resolve(
        &self,
        keys: &BTreeSet<LedgerKey>,
        ledger: u32,
        index: u32,
    ) -> Result<BTreeMap<LedgerKey, Resolved>, SourceError> {
        let mut values: BTreeMap<LedgerKey, Value> = BTreeMap::new();
        let mut ttls: BTreeMap<LedgerKey, u32> = BTreeMap::new();
        {
            let ttl_keys = keys.iter().filter_map(ttl_key);
            let wanted = keys.iter().cloned().chain(ttl_keys).collect();
            let view = self.ledgers.ledger(ledger).await?;
            let history = view.history(&wanted);
            for key in keys {
                if let Some(value) = history.get(key).and_then(|h| local_value(h, index)) {
                    values.insert(key.clone(), value);
                }
                let ttl = ttl_key(key).and_then(|k| local_value(history.get(&k)?, index)?.0);
                if let Some(live_until) = ttl.as_ref().and_then(live_until_of) {
                    ttls.insert(key.clone(), live_until);
                }
            }
        }
        let pending: Vec<LedgerKey> = keys
            .iter()
            .filter(|k| !values.contains_key(*k))
            .cloned()
            .collect();
        self.load_current(&pending).await?;
        values.extend(self.resolve_elsewhere(&pending, ledger).await?);

        let known = self.known();
        let resolved = values.into_iter().map(|(key, (entry, origin))| {
            let now = known.current.get(&key).and_then(|c| c.as_ref()?.live_until);
            let live_until = ttls.get(&key).copied().or(now);
            // A temporary entry past its expiry is gone, even while still stored.
            let expired = is_temporary(&key) && live_until.is_some_and(|l| l < ledger);
            let resolved = Resolved {
                entry: entry.filter(|_| !expired),
                live_until,
                origin,
            };
            (key, resolved)
        });
        Ok(resolved.collect())
    }

    async fn load_current(&self, keys: &[LedgerKey]) -> Result<(), SourceError> {
        let unknown: Vec<LedgerKey> = {
            let known = self.known();
            let is_new = |k: &&LedgerKey| !known.current.contains_key(k);
            keys.iter().filter(is_new).cloned().collect()
        };
        if unknown.is_empty() {
            return Ok(());
        }
        let mut found = self.current.current(&unknown).await?;
        let mut known = self.known();
        for key in unknown {
            let entry = found.remove(&key);
            known.current.insert(key, entry);
        }
        Ok(())
    }

    async fn resolve_elsewhere(
        &self,
        keys: &[LedgerKey],
        ledger: u32,
    ) -> Result<BTreeMap<LedgerKey, Value>, SourceError> {
        let mut values = BTreeMap::new();
        let mut stuck = self.walk_all(keys, ledger, SHORT_WALK, &mut values).await?;
        if !stuck.is_empty() {
            let near = self.scan_forward(&stuck, ledger, NEAR).await?;
            stuck.retain(|k| !near.contains_key(k));
            values.extend(near);
            stuck = self.walk_all(&stuck, ledger, LONG_WALK, &mut values).await?;
        }
        if !stuck.is_empty() {
            let far = self.scan_around(&stuck, ledger).await?;
            stuck.retain(|k| !far.contains_key(k));
            values.extend(far);
        }
        match stuck.first() {
            None => Ok(values),
            Some(key) => Err(SourceError::NotFound(format!(
                "no value found at ledger {ledger} for {} and {} more keys",
                describe(key),
                stuck.len() - 1
            ))),
        }
    }

    /// Rules 3, 4 and 6 for many keys. Returns the keys that need a scan.
    async fn walk_all(
        &self,
        keys: &[LedgerKey],
        ledger: u32,
        steps: u32,
        values: &mut BTreeMap<LedgerKey, Value>,
    ) -> Result<Vec<LedgerKey>, SourceError> {
        let walked: Vec<(LedgerKey, Option<Value>)> = stream::iter(keys.to_vec())
            .map(|key| async move {
                let value = self.walk(&key, ledger, steps).await?;
                Ok::<_, SourceError>((key, value))
            })
            .buffer_unordered(PARALLEL)
            .try_collect()
            .await?;
        let mut stuck = Vec::new();
        for (key, value) in walked {
            match value {
                Some(value) => {
                    values.insert(key, value);
                }
                None => stuck.push(key),
            }
        }
        stuck.sort();
        Ok(stuck)
    }

    /// The earliest known value that was set at or after `ledger`, or the value
    /// itself when one is known to cover the ledger.
    fn nearest(&self, key: &LedgerKey, ledger: u32) -> Option<Result<Span, u32>> {
        let known = self.known();
        let spans = known.spans.get(key);
        if let Some(span) = spans
            .into_iter()
            .flatten()
            .find(|s| s.after < ledger && ledger < s.before)
        {
            return Some(Ok(span.clone()));
        }
        let later = spans.into_iter().flatten().map(|s| s.after);
        let now = known.current.get(key)?.as_ref()?;
        let changed = now.entry.last_modified_ledger_seq;
        if changed < ledger {
            return Some(Ok(Span {
                after: changed,
                before: u32::MAX,
                entry: now.entry.clone(),
                seen_in: None,
            }));
        }
        let first = later.filter(|after| *after >= ledger).chain([changed]).min();
        first.map(Err)
    }

    async fn walk(
        &self,
        key: &LedgerKey,
        ledger: u32,
        steps: u32,
    ) -> Result<Option<Value>, SourceError> {
        let mut changed_in = match self.nearest(key, ledger) {
            None => return Ok(Some((None, Origin::AssumedAbsent))),
            Some(Ok(span)) => {
                let origin = match span.seen_in {
                    Some(ledger) => Origin::Walked { ledger },
                    None => Origin::Current,
                };
                return Ok(Some((Some(span.entry), origin)));
            }
            Some(Err(changed_in)) => changed_in,
        };
        let only = BTreeSet::from([key.clone()]);
        for _ in 0..steps {
            // The transaction's own ledger was already searched.
            if changed_in <= ledger {
                return Ok(None);
            }
            let view = self.ledgers.ledger(changed_in).await?;
            let history = view.history(&only);
            let first = history.get(key).and_then(|h| h.first());
            let previous = match first.map(|(_, change)| *change) {
                Some(LedgerEntryChange::State(e) | LedgerEntryChange::Restored(e)) => e,
                // Absent just before this ledger, so most likely absent earlier too.
                Some(LedgerEntryChange::Created(_)) => {
                    return Ok(Some((None, Origin::AssumedAbsent)));
                }
                _ => return Ok(None),
            };
            let after = previous.last_modified_ledger_seq;
            if after >= changed_in {
                return Ok(None);
            }
            let span = Span {
                after,
                before: changed_in,
                entry: previous.clone(),
                seen_in: Some(changed_in),
            };
            self.known()
                .spans
                .entry(key.clone())
                .or_default()
                .push(span);
            if after < ledger {
                let origin = Origin::Walked { ledger: changed_in };
                return Ok(Some((Some(previous.clone()), origin)));
            }
            changed_in = after;
        }
        Ok(None)
    }

    /// Reads forward: the first change to a key records the value before it.
    async fn scan_forward(
        &self,
        keys: &[LedgerKey],
        ledger: u32,
        distance: u32,
    ) -> Result<BTreeMap<LedgerKey, Value>, SourceError> {
        let end = self.ledgers.tip().await?.min(ledger + distance);
        self.scan(keys, ledger + 1..end + 1, |changes| {
            value_before(changes.first()?.1)
        })
        .await
    }

    /// Reads backwards: the last change to a key records the value after it.
    async fn scan_backward(
        &self,
        keys: &[LedgerKey],
        ledger: u32,
        distance: u32,
    ) -> Result<BTreeMap<LedgerKey, Value>, SourceError> {
        self.scan(keys, (ledger.saturating_sub(distance)..ledger).rev(), |changes| {
            Some(value_after(changes.last()?.1))
        })
        .await
    }

    /// Rule 5 at its widest, for keys nothing else could settle.
    pub async fn scan_around(
        &self,
        keys: &[LedgerKey],
        ledger: u32,
    ) -> Result<BTreeMap<LedgerKey, Value>, SourceError> {
        let mut values = self.scan_forward(keys, ledger, FAR).await?;
        let left: Vec<LedgerKey> = keys
            .iter()
            .filter(|k| !values.contains_key(*k))
            .cloned()
            .collect();
        if !left.is_empty() {
            values.extend(self.scan_backward(&left, ledger, FAR).await?);
        }
        Ok(values)
    }

    async fn scan(
        &self,
        keys: &[LedgerKey],
        ledgers: impl Iterator<Item = u32>,
        pick: impl Fn(&[(Position, &LedgerEntryChange)]) -> Option<Option<LedgerEntry>>,
    ) -> Result<BTreeMap<LedgerKey, Value>, SourceError> {
        let mut left: BTreeSet<LedgerKey> = keys.iter().cloned().collect();
        let mut values = BTreeMap::new();
        let mut views = stream::iter(ledgers)
            .map(|seq| async move { self.ledgers.ledger(seq).await })
            .buffered(PARALLEL);
        while let Some(view) = views.next().await {
            let view = view?;
            for (key, changes) in view.history(&left) {
                if let Some(entry) = pick(&changes) {
                    let ledger = view.sequence();
                    left.remove(&key);
                    values.insert(key, (entry, Origin::Nearby { ledger }));
                }
            }
            if left.is_empty() {
                break;
            }
        }
        Ok(values)
    }
}

/// A short name for a key, for messages.
pub fn describe(key: &LedgerKey) -> String {
    match key {
        LedgerKey::ContractData(k) => format!("a storage entry of {}", k.contract),
        LedgerKey::ContractCode(k) => format!("contract code {}", hex::encode(k.hash.0)),
        LedgerKey::Account(k) => format!("account {}", k.account_id),
        LedgerKey::Trustline(k) => format!("a trustline of {}", k.account_id),
        LedgerKey::ConfigSetting(k) => format!("network setting {:?}", k.config_setting_id),
        other => format!("a {:?} entry", other.discriminant()),
    }
}
