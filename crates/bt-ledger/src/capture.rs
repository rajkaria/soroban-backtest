//! Turns a recorded transaction into a capture that runs offline.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use async_trait::async_trait;
use bt_types::{
    closest_cause, Capture, EntryState, EntryWrite, Hash32, LedgerCtx, Limits, OnChain,
    SourceError, StateRebuild, TxCtx, TxRef, UnknownReason, Xdr, CAPTURE_SCHEMA,
};
use sha2::{Digest, Sha256};
use stellar_xdr::{
    AccountId, ConfigSettingEntry, ConfigSettingId, ContractEventBody, ContractExecutable,
    DiagnosticEvent, FeeBumpTransactionInnerTx, Hash, HostFunction, InnerTransactionResultResult,
    InvokeHostFunctionOp, InvokeHostFunctionResult, LedgerEntry, LedgerEntryChange,
    LedgerEntryData, LedgerKey, LedgerKeyConfigSetting, LedgerKeyContractCode, MuxedAccount,
    OperationBody, OperationResult, OperationResultTr, PublicKey, ScError, ScErrorCode, ScVal,
    SorobanTransactionData, Transaction, TransactionEnvelope, TransactionExt,
    TransactionResultResult,
};

use crate::cache::DiskCache;
use crate::keys::{from_xdr, instance_key, to_xdr, ttl_key};
use crate::memory::RecentLedgers;
use crate::rpc::{CurrentState, RpcLedgerSource};
use crate::state::{Rebuilder, Resolved};
use crate::view::{LedgerSource, LedgerView, TxView};
use crate::{http, ArchiveSource, Network, Rpc};

/// Ledgers, events and state of one network.
pub struct Ledgers {
    pub(crate) network: Network,
    pub(crate) rpc: Rpc,
    pub(crate) recent: Arc<RecentLedgers>,
    rebuilder: Rebuilder,
}

/// What a contract ID stands for today.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContractCode {
    Wasm(Hash32),
    /// A Stellar Asset Contract: built into the network, with no code to replace.
    BuiltIn,
    Absent,
}

/// The contract call inside a transaction.
pub(crate) struct Call<'a> {
    pub source: AccountId,
    pub operation: &'a InvokeHostFunctionOp,
    pub soroban: &'a SorobanTransactionData,
}

fn account(muxed: &MuxedAccount) -> AccountId {
    AccountId(PublicKey::PublicKeyTypeEd25519(match muxed {
        MuxedAccount::Ed25519(key) => key.clone(),
        MuxedAccount::MuxedEd25519(m) => m.ed25519.clone(),
    }))
}

impl<'a> Call<'a> {
    pub fn of(envelope: &'a TransactionEnvelope) -> Option<Self> {
        let tx: &Transaction = match envelope {
            TransactionEnvelope::TxV0(_) => return None,
            TransactionEnvelope::Tx(e) => &e.tx,
            TransactionEnvelope::TxFeeBump(e) => {
                let FeeBumpTransactionInnerTx::Tx(inner) = &e.tx.inner_tx;
                &inner.tx
            }
        };
        let TransactionExt::V1(soroban) = &tx.ext else {
            return None;
        };
        let operation = tx.operations.first()?;
        let OperationBody::InvokeHostFunction(invoke) = &operation.body else {
            return None;
        };
        let source = operation
            .source_account
            .as_ref()
            .unwrap_or(&tx.source_account);
        Some(Self {
            source: account(source),
            operation: invoke,
            soroban,
        })
    }

    pub fn footprint(&self) -> impl Iterator<Item = &'a LedgerKey> {
        let footprint = &self.soroban.resources.footprint;
        footprint
            .read_only
            .iter()
            .chain(footprint.read_write.iter())
    }
}

/// The host function's result, or the name of the code that stopped it earlier.
fn invoke_result(tx: &TxView) -> Result<&InvokeHostFunctionResult, String> {
    fn operation(results: &[OperationResult]) -> Result<&InvokeHostFunctionResult, String> {
        match results.first() {
            Some(OperationResult::OpInner(OperationResultTr::InvokeHostFunction(r))) => Ok(r),
            Some(other) => Err(format!("{:?}", other.discriminant())),
            None => Err("no operation result".into()),
        }
    }
    match &tx.result.result {
        TransactionResultResult::TxSuccess(r) | TransactionResultResult::TxFailed(r) => {
            operation(r)
        }
        TransactionResultResult::TxFeeBumpInnerSuccess(inner)
        | TransactionResultResult::TxFeeBumpInnerFailed(inner) => match &inner.result.result {
            InnerTransactionResultResult::TxSuccess(r)
            | InnerTransactionResultResult::TxFailed(r) => operation(r),
            other => Err(format!("{:?}", other.discriminant())),
        },
        other => Err(format!("{:?}", other.discriminant())),
    }
}

impl TxView {
    /// The contract call succeeded on the network.
    pub fn succeeded(&self) -> bool {
        matches!(
            invoke_result(self),
            Ok(InvokeHostFunctionResult::Success(_))
        )
    }

    /// The account the call runs as (`G...`).
    pub fn source(&self) -> Option<String> {
        Some(Call::of(&self.envelope)?.source.to_string())
    }

    /// The transaction is a contract call that lists `key` in its footprint.
    pub(crate) fn calls(&self, key: &LedgerKey) -> bool {
        Call::of(&self.envelope).is_some_and(|call| call.footprint().any(|k| k == key))
    }
}

/// The error that explains a recorded failure, chosen by the rule the engine uses.
fn recorded_error(diagnostics: &[DiagnosticEvent]) -> Option<Xdr> {
    let errors: Vec<(bool, &ScError)> = diagnostics
        .iter()
        .filter_map(|event| {
            let ContractEventBody::V0(body) = &event.event.body;
            let [ScVal::Symbol(name), ScVal::Error(error), ..] = body.topics.as_slice() else {
                return None;
            };
            let echo = matches!(
                error,
                ScError::WasmVm(ScErrorCode::InvalidAction)
                    | ScError::Context(ScErrorCode::InvalidAction)
            );
            (name.0.as_slice() == b"error").then_some((echo, error))
        })
        .collect();
    closest_cause(errors.into_iter()).map(|e| to_xdr(&ScVal::Error(e.clone())))
}

/// Final value of every entry the call opened for writing. Expiry is left out.
fn recorded_writes(tx: &TxView) -> Vec<EntryWrite> {
    let mut last: BTreeMap<Xdr, Option<Xdr>> = BTreeMap::new();
    for change in tx.operations.iter().flat_map(|c| c.0.iter()) {
        let (key, value) = match change {
            LedgerEntryChange::Removed(key) => (key.clone(), None),
            LedgerEntryChange::Created(e)
            | LedgerEntryChange::Updated(e)
            | LedgerEntryChange::State(e)
            | LedgerEntryChange::Restored(e) => {
                let mut entry = e.clone();
                entry.last_modified_ledger_seq = 0;
                (e.to_key(), Some(to_xdr(&entry)))
            }
        };
        if !matches!(key, LedgerKey::Ttl(_)) {
            last.insert(to_xdr(&key), value);
        }
    }
    let write = |(key, value)| EntryWrite { key, value };
    last.into_iter().map(write).collect()
}

fn on_chain(tx: &TxView) -> OnChain {
    let failed = |code: String| OnChain::Failed {
        code,
        error: recorded_error(&tx.diagnostics),
    };
    match invoke_result(tx) {
        Ok(InvokeHostFunctionResult::Success(hash)) => OnChain::Success {
            result_hash: hash.0,
            return_value: tx.return_value.as_ref().map(to_xdr).unwrap_or_default(),
            events: tx.events.iter().map(to_xdr).collect(),
            writes: recorded_writes(tx),
        },
        Ok(InvokeHostFunctionResult::Trapped) => failed("TRAPPED".into()),
        Ok(InvokeHostFunctionResult::ResourceLimitExceeded) => {
            failed("RESOURCE_LIMIT_EXCEEDED".into())
        }
        Ok(InvokeHostFunctionResult::EntryArchived) => failed("ENTRY_ARCHIVED".into()),
        Ok(InvokeHostFunctionResult::InsufficientRefundableFee) => {
            failed("INSUFFICIENT_REFUNDABLE_FEE".into())
        }
        Ok(InvokeHostFunctionResult::Malformed) => failed("MALFORMED".into()),
        Err(code) => failed(code),
    }
}

/// `sha256(txSetHash || applyIndex)`, the seed validators give each transaction.
fn prng_seed(tx_set_hash: &Hash32, apply_index: u32) -> Hash32 {
    let mut hash = Sha256::new();
    hash.update(tx_set_hash);
    hash.update(u64::from(apply_index).to_be_bytes());
    hash.finalize().into()
}

/// WASM hash in a contract instance entry.
fn code_hash(entry: &LedgerEntry) -> Option<Hash32> {
    let LedgerEntryData::ContractData(data) = &entry.data else {
        return None;
    };
    let ScVal::ContractInstance(instance) = &data.val else {
        return None;
    };
    match &instance.executable {
        ContractExecutable::Wasm(hash) => Some(hash.0),
        _ => None,
    }
}

fn state(key: &LedgerKey, value: &Resolved) -> EntryState {
    EntryState {
        key: to_xdr(key),
        entry: value.entry.as_ref().map(to_xdr),
        live_until: ttl_key(key).and(value.live_until),
        origin: value.origin,
    }
}

const SETTINGS: [ConfigSettingId; 4] = [
    ConfigSettingId::ContractComputeV0,
    ConfigSettingId::ContractCostParamsCpuInstructions,
    ConfigSettingId::ContractCostParamsMemoryBytes,
    ConfigSettingId::StateArchival,
];

fn setting_key(id: ConfigSettingId) -> LedgerKey {
    LedgerKey::ConfigSetting(LedgerKeyConfigSetting {
        config_setting_id: id,
    })
}

/// Reads the network limits out of the resolved settings.
fn limits(values: &BTreeMap<LedgerKey, Resolved>) -> Option<Limits> {
    let mut limits = Limits {
        tx_max_instructions: 0,
        tx_memory_limit: 0,
        cpu_params: Xdr::new(),
        mem_params: Xdr::new(),
        min_temp_ttl: 0,
        min_persistent_ttl: 0,
        max_entry_ttl: 0,
    };
    for id in SETTINGS {
        let entry = values.get(&setting_key(id))?.entry.as_ref()?;
        let LedgerEntryData::ConfigSetting(setting) = &entry.data else {
            return None;
        };
        match setting {
            ConfigSettingEntry::ContractComputeV0(c) => {
                limits.tx_max_instructions = u64::try_from(c.tx_max_instructions).ok()?;
                limits.tx_memory_limit = c.tx_memory_limit.into();
            }
            ConfigSettingEntry::ContractCostParamsCpuInstructions(p) => {
                limits.cpu_params = to_xdr(p);
            }
            ConfigSettingEntry::ContractCostParamsMemoryBytes(p) => limits.mem_params = to_xdr(p),
            ConfigSettingEntry::StateArchival(s) => {
                limits.min_temp_ttl = s.min_temporary_ttl;
                limits.min_persistent_ttl = s.min_persistent_ttl;
                limits.max_entry_ttl = s.max_entry_ttl;
            }
            _ => return None,
        }
    }
    Some(limits)
}

fn missing_state(error: SourceError) -> UnknownReason {
    match error {
        SourceError::NotFound(detail) => UnknownReason::StateMissing(detail),
        other => other.into(),
    }
}

impl Ledgers {
    /// Mainnet reads the archive; testnet reads ledgers over RPC.
    pub fn open(network: Network, cache: DiskCache) -> Result<Self, SourceError> {
        let client = http::client()?;
        let rpc = || {
            let urls = network.rpc_urls().iter().map(ToString::to_string);
            Rpc::new(client.clone(), urls.collect())
        };
        let source: Arc<dyn LedgerSource> = match network {
            Network::Mainnet => Arc::new(ArchiveSource::new(client.clone(), cache, rpc())),
            Network::Testnet => Arc::new(RpcLedgerSource::new(rpc(), network)),
        };
        let recent = Arc::new(RecentLedgers::new(source));
        Ok(Self {
            network,
            rpc: rpc(),
            rebuilder: Rebuilder::new(recent.clone(), Arc::new(rpc())),
            recent,
        })
    }

    pub async fn ledger(&self, seq: u32) -> Result<Arc<LedgerView>, SourceError> {
        self.recent.ledger(seq).await
    }

    /// See [`Rebuilder::search_further`]. For captures worth a long search.
    pub fn search_further(&mut self, ledgers: u32, changes: u32) {
        self.rebuilder.search_further(ledgers, changes);
    }

    pub fn network(&self) -> Network {
        self.network
    }

    pub fn rpc(&self) -> &Rpc {
        &self.rpc
    }

    /// The code a contract runs now.
    pub async fn current_code(&self, contract: &str) -> Result<ContractCode, SourceError> {
        let key = instance_key(contract)?;
        let mut found = self.rpc.current(std::slice::from_ref(&key)).await?;
        let Some(now) = found.remove(&key) else {
            return Ok(ContractCode::Absent);
        };
        Ok(match code_hash(&now.entry) {
            Some(hash) => ContractCode::Wasm(hash),
            None => ContractCode::BuiltIn,
        })
    }

    /// WASM already uploaded to the network, if it is there.
    pub async fn uploaded_wasm(&self, hash: Hash32) -> Result<Option<Vec<u8>>, SourceError> {
        let key = LedgerKey::ContractCode(LedgerKeyContractCode { hash: Hash(hash) });
        let mut found = self.rpc.current(std::slice::from_ref(&key)).await?;
        Ok(found.remove(&key).and_then(|now| match now.entry.data {
            LedgerEntryData::ContractCode(code) => Some(code.code.into_vec()),
            _ => None,
        }))
    }

    async fn capture_inner(&self, target: &str, tx: &TxRef) -> Result<Capture, UnknownReason> {
        let view = self.recent.ledger(tx.ledger).await?;
        let recorded = view
            .txs
            .get(tx.apply_index as usize)
            .filter(|t| t.hash == tx.hash)
            .ok_or_else(|| {
                let hash = hex::encode(tx.hash);
                UnknownReason::Source(format!("ledger {} does not hold {hash}", tx.ledger))
            })?;
        let call = Call::of(&recorded.envelope).ok_or(UnknownReason::NotACall)?;
        if !matches!(
            call.operation.host_function,
            HostFunction::InvokeContract(_)
        ) {
            // Such as the deployment of the target itself.
            return Err(UnknownReason::NotACall);
        }
        let instance = instance_key(target)?;

        let settings = SETTINGS.map(setting_key);
        let footprint: BTreeSet<LedgerKey> = call.footprint().cloned().collect();
        let keys = footprint.iter().cloned().chain(settings).collect();
        let values = self
            .rebuilder
            .resolve(&keys, tx.ledger, tx.apply_index)
            .await
            .map_err(missing_state)?;
        let limits = limits(&values)
            .ok_or_else(|| UnknownReason::StateMissing("network settings".into()))?;

        let header = &view.header;
        let capture = Capture {
            schema: CAPTURE_SCHEMA,
            network: self.network.passphrase().into(),
            target: target.into(),
            ledger: LedgerCtx {
                sequence: tx.ledger,
                close_time: header.scp_value.close_time.0,
                protocol: header.ledger_version,
                base_reserve: header.base_reserve,
                tx_set_hash: view.tx_set_hash().0,
                limits,
            },
            tx: TxCtx {
                hash: tx.hash,
                apply_index: tx.apply_index,
                source_account: to_xdr(&call.source),
                host_function: to_xdr(&call.operation.host_function),
                auth: call.operation.auth.iter().map(to_xdr).collect(),
                resources: to_xdr(&call.soroban.resources),
                prng_seed: prng_seed(&view.tx_set_hash().0, tx.apply_index),
            },
            entries: values
                .iter()
                .filter(|(key, _)| footprint.contains(key))
                .map(|(key, value)| state(key, value))
                .collect(),
            onchain: on_chain(recorded),
        };
        if upgrades_itself(&capture, &to_xdr(&instance)) {
            return Err(UnknownReason::SelfUpgrade);
        }
        Ok(capture)
    }

    /// Reads the ledgers around the transaction for every key that was only
    /// assumed absent. Returns whether any of them turned out to exist.
    async fn recheck_inner(&self, capture: &mut Capture) -> Result<bool, UnknownReason> {
        let assumed: Vec<LedgerKey> = capture
            .entries
            .iter()
            .filter(|e| e.origin.is_assumption())
            .filter_map(|e| from_xdr(&e.key).ok())
            .collect();
        if assumed.is_empty() {
            return Ok(false);
        }
        let ledger = capture.ledger.sequence;
        let found = self.rebuilder.scan_around(&assumed, ledger).await?;
        let mut changed = false;
        for (key, (entry, origin)) in found {
            let key = to_xdr(&key);
            if let Some(state) = capture.entries.iter_mut().find(|e| e.key == key) {
                let entry = entry.as_ref().map(to_xdr);
                changed |= state.entry != entry;
                state.entry = entry;
                state.origin = origin;
            }
        }
        Ok(changed)
    }
}

/// The recorded call changed the target's own code.
fn upgrades_itself(capture: &Capture, instance: &Xdr) -> bool {
    let OnChain::Success { writes, .. } = &capture.onchain else {
        return false;
    };
    let hash = |bytes: Option<&Xdr>| code_hash(&from_xdr::<LedgerEntry>(bytes?).ok()?);
    let before = capture.entries.iter().find(|e| &e.key == instance);
    let after = writes.iter().find(|w| &w.key == instance);
    match (before, after) {
        (Some(before), Some(after)) => hash(before.entry.as_ref()) != hash(after.value.as_ref()),
        _ => false,
    }
}

#[async_trait]
impl StateRebuild for Ledgers {
    async fn capture(&self, target: &str, tx: &TxRef) -> Result<Capture, UnknownReason> {
        self.capture_inner(target, tx).await
    }

    async fn fill(&self, capture: &mut Capture, missing: &[Xdr]) -> Result<(), UnknownReason> {
        let keys = missing
            .iter()
            .map(|key| from_xdr::<LedgerKey>(key))
            .collect::<Result<BTreeSet<_>, _>>()
            .map_err(UnknownReason::StateMissing)?;
        let values = self
            .rebuilder
            .resolve(&keys, capture.ledger.sequence, capture.tx.apply_index)
            .await
            .map_err(missing_state)?;
        let added = values.iter().map(|(key, value)| state(key, value));
        capture.entries.extend(added);
        Ok(())
    }

    async fn recheck(&self, capture: &mut Capture) -> Result<bool, UnknownReason> {
        self.recheck_inner(capture).await
    }
}
