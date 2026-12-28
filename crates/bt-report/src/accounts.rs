//! Who gained and lost what in one run.
//!
//! Balances are read from storage: token `Balance` entries, trustlines and
//! account entries. A token that stores balances some other way is read from
//! its `transfer`, `mint`, `burn` and `clawback` events instead.

use std::collections::{BTreeMap, BTreeSet};

use bt_types::{AccountDelta, Capture, RunOutcome, Xdr};
use stellar_xdr::{
    Asset, ContractEvent, ContractEventBody, LedgerEntry, LedgerEntryData, ScVal, TrustLineAsset,
};

use crate::tokens::{asset_name, Tokens};
use crate::xdr::{amount, decode, is_symbol};

/// Net change by address and asset.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Deltas {
    pub by_account: BTreeMap<(String, String), i128>,
    pub from_events: bool,
}

struct Holding {
    address: String,
    asset: String,
    amount: i128,
    /// Token contract, when the balance is a contract storage entry.
    contract: Option<String>,
}

/// The balance a ledger entry records, if it is one.
fn holding(entry: &LedgerEntry, tokens: &Tokens) -> Option<Holding> {
    match &entry.data {
        LedgerEntryData::Account(account) => Some(Holding {
            address: account.account_id.to_string(),
            asset: "native".into(),
            amount: account.balance.into(),
            contract: None,
        }),
        LedgerEntryData::Trustline(line) => {
            let asset = match &line.asset {
                TrustLineAsset::CreditAlphanum4(a) => Asset::CreditAlphanum4(a.clone()),
                TrustLineAsset::CreditAlphanum12(a) => Asset::CreditAlphanum12(a.clone()),
                _ => return None,
            };
            Some(Holding {
                address: line.account_id.to_string(),
                asset: asset_name(&asset),
                amount: line.balance.into(),
                contract: None,
            })
        }
        LedgerEntryData::ContractData(data) => {
            let ScVal::Vec(Some(key)) = &data.key else {
                return None;
            };
            let [name, ScVal::Address(holder)] = key.0.as_slice() else {
                return None;
            };
            if !is_symbol(name, "Balance") {
                return None;
            }
            let contract = data.contract.to_string();
            Some(Holding {
                address: holder.to_string(),
                asset: tokens.asset_of(&contract),
                amount: amount(&data.val)?,
                contract: Some(contract),
            })
        }
        _ => None,
    }
}

/// Whether an entry holds a balance, so its changes are reported as such.
pub fn is_balance(entry: &Xdr, tokens: &Tokens) -> bool {
    decode::<LedgerEntry>(entry).is_some_and(|e| {
        // An account entry also holds signers and flags, but contracts can only move its balance.
        holding(&e, tokens).is_some()
    })
}

pub fn deltas(capture: &Capture, outcome: &RunOutcome, tokens: &Tokens) -> Deltas {
    let mut deltas = Deltas::default();
    if outcome.result.is_err() {
        return deltas;
    }
    let before: BTreeMap<&Xdr, Option<&Xdr>> = capture
        .entries
        .iter()
        .map(|e| (&e.key, e.entry.as_ref()))
        .collect();
    let mut stored = BTreeSet::new();
    let mut add = |entry: Option<&Xdr>, sign: i128| {
        let entry = entry.and_then(|e| decode::<LedgerEntry>(e));
        let Some(held) = entry.and_then(|e| holding(&e, tokens)) else {
            return;
        };
        stored.extend(held.contract);
        let total = deltas
            .by_account
            .entry((held.address, held.asset))
            .or_default();
        *total = total.saturating_add(held.amount.saturating_mul(sign));
    };
    for write in &outcome.writes {
        add(before.get(&write.key).copied().flatten(), -1);
        add(write.value.as_ref(), 1);
    }
    for event in &outcome.events {
        let Some(event) = decode::<ContractEvent>(event) else {
            continue;
        };
        let Some(contract) = event.contract_id.as_ref().map(ToString::to_string) else {
            continue;
        };
        if !stored.contains(&contract) && !tokens.is_asset_contract(&contract) {
            for (address, change) in event_moves(&event) {
                let key = (address, contract.clone());
                let total = deltas.by_account.entry(key).or_default();
                *total = total.saturating_add(change);
                deltas.from_events = true;
            }
        }
    }
    deltas.by_account.retain(|_, change| *change != 0);
    deltas
}

/// Balance changes a token event describes.
fn event_moves(event: &ContractEvent) -> Vec<(String, i128)> {
    let ContractEventBody::V0(body) = &event.body;
    let Some((name, rest)) = body.topics.split_first() else {
        return Vec::new();
    };
    let Some(moved) = amount(&body.data) else {
        return Vec::new();
    };
    let addresses: Vec<String> = rest
        .iter()
        .filter_map(|topic| match topic {
            ScVal::Address(address) => Some(address.to_string()),
            _ => None,
        })
        .collect();
    // Older tokens put the admin before the holder, so the holder is the last address.
    match (name, addresses.as_slice()) {
        (name, [from, to]) if is_symbol(name, "transfer") => {
            vec![(from.clone(), moved.saturating_neg()), (to.clone(), moved)]
        }
        (name, [.., holder]) if is_symbol(name, "mint") => vec![(holder.clone(), moved)],
        (name, [.., holder]) if is_symbol(name, "burn") || is_symbol(name, "clawback") => {
            vec![(holder.clone(), moved.saturating_neg())]
        }
        _ => Vec::new(),
    }
}

/// Both runs side by side. `new` is `None` when only the original code ran.
pub fn side_by_side(original: &Deltas, new: Option<&Deltas>) -> Vec<AccountDelta> {
    let new = new.unwrap_or(original);
    let keys: BTreeSet<_> = original
        .by_account
        .keys()
        .chain(new.by_account.keys())
        .collect();
    let change = |deltas: &Deltas, key| deltas.by_account.get(key).copied().unwrap_or(0);
    keys.into_iter()
        .map(|key| AccountDelta {
            address: key.0.clone(),
            asset: key.1.clone(),
            original: change(original, key),
            new: change(new, key),
        })
        .collect()
}
