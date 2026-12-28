//! One closed ledger: its transactions and every entry change, in order.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use async_trait::async_trait;
use bt_types::{Hash32, SourceError};
use sha2::{Digest, Sha256};
use stellar_xdr::{
    ContractEvent, DiagnosticEvent, GeneralizedTransactionSet, Hash, LedgerCloseMeta,
    LedgerEntryChange, LedgerEntryChanges, LedgerHeader, LedgerKey, ScVal, TransactionEnvelope,
    TransactionMeta, TransactionPhase, TransactionResult, TransactionResultPair, TxSetComponent,
    UpgradeEntryMeta,
};

/// Reads closed ledgers.
#[async_trait]
pub trait LedgerSource: Send + Sync {
    async fn ledger(&self, seq: u32) -> Result<LedgerView, SourceError>;
    /// Newest closed ledger.
    async fn tip(&self) -> Result<u32, SourceError>;
}

/// Where in the ledger's order a change happened. The network charges all fees,
/// then applies each transaction, then refunds, then upgrades.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Position {
    Fee(u32),
    Apply(u32, Step),
    Refund(u32),
    Upgrade,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Step {
    Before,
    Operation,
    After,
}

pub struct TxView {
    pub hash: Hash32,
    pub envelope: TransactionEnvelope,
    pub result: TransactionResult,
    fee: LedgerEntryChanges,
    before: LedgerEntryChanges,
    pub operations: Vec<LedgerEntryChanges>,
    after: LedgerEntryChanges,
    refund: LedgerEntryChanges,
    pub return_value: Option<ScVal>,
    pub events: Vec<ContractEvent>,
    pub diagnostics: Vec<DiagnosticEvent>,
}

pub struct LedgerView {
    pub header: LedgerHeader,
    /// In apply order.
    pub txs: Vec<TxView>,
    upgrades: Vec<UpgradeEntryMeta>,
}

pub type History<'a> = BTreeMap<LedgerKey, Vec<(Position, &'a LedgerEntryChange)>>;

impl LedgerView {
    pub fn new(meta: LedgerCloseMeta, passphrase: &str) -> Result<Self, String> {
        let network_id: Hash32 = Sha256::digest(passphrase.as_bytes()).into();
        let (header, tx_set, processing, upgrades) = match meta {
            LedgerCloseMeta::V0(_) => return Err("ledger metadata V0 predates Soroban".into()),
            LedgerCloseMeta::V1(m) => {
                let processing: Vec<_> = m
                    .tx_processing
                    .into_vec()
                    .into_iter()
                    .map(|t| {
                        let refund = LedgerEntryChanges::default();
                        (t.result, t.fee_processing, t.tx_apply_processing, refund)
                    })
                    .collect();
                (m.ledger_header, m.tx_set, processing, m.upgrades_processing)
            }
            LedgerCloseMeta::V2(m) => {
                let processing = m
                    .tx_processing
                    .into_vec()
                    .into_iter()
                    .map(|t| {
                        let refund = t.post_tx_apply_fee_processing;
                        (t.result, t.fee_processing, t.tx_apply_processing, refund)
                    })
                    .collect();
                (m.ledger_header, m.tx_set, processing, m.upgrades_processing)
            }
        };
        let mut envelopes = HashMap::new();
        for envelope in tx_set_envelopes(tx_set) {
            let hash = envelope.hash(network_id).map_err(|e| e.to_string())?;
            envelopes.insert(hash, envelope);
        }
        let txs = processing
            .into_iter()
            .map(|(result, fee, meta, refund)| {
                let hash = result.transaction_hash.0;
                let envelope = envelopes
                    .remove(&hash)
                    .ok_or_else(|| format!("no envelope for transaction {}", hex::encode(hash)))?;
                TxView::new(envelope, result, fee, meta, refund)
            })
            .collect::<Result<Vec<_>, String>>()?;
        Ok(Self {
            header: header.header,
            txs,
            upgrades: upgrades.into_vec(),
        })
    }

    pub fn sequence(&self) -> u32 {
        self.header.ledger_seq
    }

    pub fn tx_set_hash(&self) -> &Hash {
        &self.header.scp_value.tx_set_hash
    }

    fn changes(&self) -> impl Iterator<Item = (Position, &LedgerEntryChange)> {
        fn at(
            p: Position,
            c: &LedgerEntryChanges,
        ) -> impl Iterator<Item = (Position, &LedgerEntryChange)> {
            c.0.iter().map(move |change| (p, change))
        }
        let numbered = || (0u32..).zip(&self.txs);
        let fees = numbered().flat_map(|(i, t)| at(Position::Fee(i), &t.fee));
        let applied = numbered().flat_map(|(i, t)| {
            let operation = t
                .operations
                .iter()
                .flat_map(move |c| at(Position::Apply(i, Step::Operation), c));
            at(Position::Apply(i, Step::Before), &t.before)
                .chain(operation)
                .chain(at(Position::Apply(i, Step::After), &t.after))
        });
        let refunds = numbered().flat_map(|(i, t)| at(Position::Refund(i), &t.refund));
        let upgrades = self
            .upgrades
            .iter()
            .flat_map(|u| at(Position::Upgrade, &u.changes));
        fees.chain(applied).chain(refunds).chain(upgrades)
    }

    /// Every change to the given keys, oldest first. Only these keys are indexed.
    pub fn history(&self, keys: &BTreeSet<LedgerKey>) -> History<'_> {
        let mut history = History::new();
        for (position, change) in self.changes() {
            let key = change_key(change);
            if keys.contains(&key) {
                history.entry(key).or_default().push((position, change));
            }
        }
        history
    }
}

fn change_key(change: &LedgerEntryChange) -> LedgerKey {
    match change {
        LedgerEntryChange::Created(e)
        | LedgerEntryChange::Updated(e)
        | LedgerEntryChange::State(e)
        | LedgerEntryChange::Restored(e) => e.to_key(),
        LedgerEntryChange::Removed(key) => key.clone(),
    }
}

impl TxView {
    fn new(
        envelope: TransactionEnvelope,
        result: TransactionResultPair,
        fee: LedgerEntryChanges,
        meta: TransactionMeta,
        refund: LedgerEntryChanges,
    ) -> Result<Self, String> {
        let mut tx = TxView {
            hash: result.transaction_hash.0,
            envelope,
            result: result.result,
            fee,
            refund,
            before: LedgerEntryChanges::default(),
            operations: Vec::new(),
            after: LedgerEntryChanges::default(),
            return_value: None,
            events: Vec::new(),
            diagnostics: Vec::new(),
        };
        match meta {
            TransactionMeta::V3(m) => {
                tx.before = m.tx_changes_before;
                tx.after = m.tx_changes_after;
                tx.operations = m
                    .operations
                    .into_vec()
                    .into_iter()
                    .map(|o| o.changes)
                    .collect();
                if let Some(soroban) = m.soroban_meta {
                    tx.return_value = Some(soroban.return_value);
                    tx.events = soroban.events.into_vec();
                    tx.diagnostics = soroban.diagnostic_events.into_vec();
                }
            }
            TransactionMeta::V4(m) => {
                tx.before = m.tx_changes_before;
                tx.after = m.tx_changes_after;
                for operation in m.operations.into_vec() {
                    tx.operations.push(operation.changes);
                    tx.events.extend(operation.events.into_vec());
                }
                tx.return_value = m.soroban_meta.and_then(|s| s.return_value);
                tx.diagnostics = m.diagnostic_events.into_vec();
            }
            _ => return Err("transaction metadata older than V3".into()),
        }
        Ok(tx)
    }
}

fn tx_set_envelopes(tx_set: GeneralizedTransactionSet) -> Vec<TransactionEnvelope> {
    let GeneralizedTransactionSet::V1(tx_set) = tx_set;
    let mut envelopes = Vec::new();
    for phase in tx_set.phases.into_vec() {
        match phase {
            TransactionPhase::V0(components) => {
                for component in components.into_vec() {
                    let TxSetComponent::TxsetCompTxsMaybeDiscountedFee(group) = component;
                    envelopes.extend(group.txs.into_vec());
                }
            }
            TransactionPhase::V1(parallel) => {
                for stage in parallel.execution_stages.into_vec() {
                    for cluster in stage.0.into_vec() {
                        envelopes.extend(cluster.0.into_vec());
                    }
                }
            }
        }
    }
    envelopes
}

/// Small hand-made ledgers for tests.
#[cfg(test)]
pub(crate) mod fake {
    use super::*;

    /// Entry changes of one transaction.
    #[derive(Clone, Default)]
    pub struct FakeTx {
        pub fee: Vec<LedgerEntryChange>,
        pub before: Vec<LedgerEntryChange>,
        pub operation: Vec<LedgerEntryChange>,
        pub refund: Vec<LedgerEntryChange>,
    }

    fn changes(list: Vec<LedgerEntryChange>) -> LedgerEntryChanges {
        LedgerEntryChanges(list.try_into().expect("a short list"))
    }

    pub fn ledger(seq: u32, txs: Vec<FakeTx>) -> LedgerView {
        let txs = txs.into_iter().map(|tx| TxView {
            hash: [0; 32],
            envelope: TransactionEnvelope::default(),
            result: TransactionResult::default(),
            fee: changes(tx.fee),
            before: changes(tx.before),
            operations: vec![changes(tx.operation)],
            after: LedgerEntryChanges::default(),
            refund: changes(tx.refund),
            return_value: None,
            events: Vec::new(),
            diagnostics: Vec::new(),
        });
        LedgerView {
            header: LedgerHeader {
                ledger_seq: seq,
                ..LedgerHeader::default()
            },
            txs: txs.collect(),
            upgrades: Vec::new(),
        }
    }
}
