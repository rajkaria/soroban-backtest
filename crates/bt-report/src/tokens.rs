//! Names, symbols and decimals of the tokens a capture touches.

use std::collections::BTreeMap;

use bt_types::Capture;
use sha2::{Digest, Sha256};
use stellar_xdr::{
    Asset, ContractExecutable, ContractId, ContractIdPreimage, Hash, HashIdPreimage,
    HashIdPreimageContractId, LedgerEntry, LedgerEntryData, ScVal,
};

use crate::xdr::{decode, encode, field, is_symbol};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TokenInfo {
    pub symbol: Option<String>,
    pub decimals: Option<u32>,
}

/// Token facts by asset name, plus the asset name of each asset contract.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tokens {
    info: BTreeMap<String, TokenInfo>,
    asset_contracts: BTreeMap<String, String>,
}

fn text(value: Option<&ScVal>) -> Option<String> {
    match value? {
        ScVal::String(s) => Some(s.0.to_utf8_string_lossy()),
        ScVal::Symbol(s) => Some(s.0.to_utf8_string_lossy()),
        _ => None,
    }
}

/// `native` or `CODE:ISSUER`.
pub fn asset_name(asset: &Asset) -> String {
    let named = |code: &[u8], issuer: String| {
        let code: Vec<u8> = code.iter().copied().take_while(|b| *b != 0).collect();
        format!("{}:{issuer}", String::from_utf8_lossy(&code))
    };
    match asset {
        Asset::Native => "native".into(),
        Asset::CreditAlphanum4(a) => named(&a.asset_code.0, a.issuer.to_string()),
        Asset::CreditAlphanum12(a) => named(&a.asset_code.0, a.issuer.to_string()),
    }
}

/// The contract that serves a classic asset on the given network.
fn asset_contract(network: &str, asset: &Asset) -> Option<String> {
    let preimage = HashIdPreimage::ContractId(HashIdPreimageContractId {
        network_id: Hash(Sha256::digest(network.as_bytes()).into()),
        contract_id_preimage: ContractIdPreimage::Asset(asset.clone()),
    });
    let hash = Sha256::digest(encode(&preimage)?).into();
    Some(ContractId(Hash(hash)).to_string())
}

impl Tokens {
    pub fn of(capture: &Capture) -> Self {
        let mut tokens = Self::default();
        tokens.add(capture);
        tokens
    }

    /// Learns from every contract instance in the capture that carries token metadata.
    pub fn add(&mut self, capture: &Capture) {
        for state in &capture.entries {
            let Some(entry) = state.entry.as_ref().and_then(|e| decode::<LedgerEntry>(e)) else {
                continue;
            };
            let LedgerEntryData::ContractData(data) = &entry.data else {
                if let LedgerEntryData::Trustline(line) = &entry.data {
                    self.add_classic(&capture.network, &line.asset);
                }
                continue;
            };
            let ScVal::ContractInstance(instance) = &data.val else {
                continue;
            };
            let storage = instance.storage.as_ref();
            let metadata = storage
                .and_then(|s| s.0.iter().find(|e| is_symbol(&e.key, "METADATA")))
                .map(|e| &e.val);
            let Some(metadata) = metadata else { continue };
            let contract = data.contract.to_string();
            let mut asset = contract.clone();
            if instance.executable == ContractExecutable::StellarAsset {
                if let Some(name) = text(field(metadata, "name")) {
                    self.asset_contracts.insert(contract, name.clone());
                    asset = name;
                }
            }
            let decimals = match field(metadata, "decimal") {
                Some(ScVal::U32(n)) => Some(*n),
                _ => None,
            };
            let symbol = match asset.as_str() {
                "native" => Some("XLM".into()),
                _ => text(field(metadata, "symbol")),
            };
            self.info.insert(asset, TokenInfo { symbol, decimals });
        }
    }

    fn add_classic(&mut self, network: &str, asset: &stellar_xdr::TrustLineAsset) {
        let asset = match asset {
            stellar_xdr::TrustLineAsset::CreditAlphanum4(a) => Asset::CreditAlphanum4(a.clone()),
            stellar_xdr::TrustLineAsset::CreditAlphanum12(a) => Asset::CreditAlphanum12(a.clone()),
            _ => return,
        };
        let name = asset_name(&asset);
        if let Some(contract) = asset_contract(network, &asset) {
            self.asset_contracts.insert(contract, name.clone());
        }
        let symbol = name.split(':').next().map(ToString::to_string);
        self.info.entry(name).or_insert(TokenInfo {
            symbol,
            decimals: Some(7),
        });
    }

    pub fn merge(&mut self, other: Tokens) {
        self.info.extend(other.info);
        self.asset_contracts.extend(other.asset_contracts);
    }

    /// One name per asset, whether a balance sits in a trustline or a contract.
    pub fn asset_of(&self, contract: &str) -> String {
        let known = self.asset_contracts.get(contract);
        known.cloned().unwrap_or_else(|| contract.to_string())
    }

    pub fn is_asset_contract(&self, contract: &str) -> bool {
        self.asset_contracts.contains_key(contract)
    }

    pub fn info(&self, asset: &str) -> Option<&TokenInfo> {
        self.info.get(asset)
    }
}

/// `-1234567` with 7 decimals is `-0.1234567`. Thousands are grouped.
pub fn format_amount(amount: i128, decimals: Option<u32>) -> String {
    let sign = if amount < 0 { "-" } else { "" };
    let digits = amount.unsigned_abs().to_string();
    let places = decimals.unwrap_or(0) as usize;
    let padded = format!("{digits:0>width$}", width = places + 1);
    let (whole, fraction) = padded.split_at(padded.len() - places);
    let mut grouped = String::new();
    for (index, digit) in whole.chars().enumerate() {
        if index > 0 && (whole.len() - index) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    if fraction.is_empty() || amount == 0 {
        format!("{sign}{grouped}")
    } else {
        format!("{sign}{grouped}.{fraction}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_amounts() {
        assert_eq!(format_amount(7_175_189_234_092, Some(7)), "717,518.9234092");
        assert_eq!(format_amount(-5, Some(7)), "-0.0000005");
        assert_eq!(format_amount(0, Some(7)), "0");
        assert_eq!(format_amount(1_234, None), "1,234");
        assert_eq!(
            format_amount(i128::MIN, None),
            "-170,141,183,460,469,231,731,687,303,715,884,105,728"
        );
    }

    #[test]
    fn asset_contract_matches_the_published_usdc_contract() {
        let usdc = Asset::CreditAlphanum4(stellar_xdr::AlphaNum4 {
            asset_code: stellar_xdr::AssetCode4(*b"USDC"),
            issuer: "GA5ZSEJYB37JRC5AVCIA5MOP4RHTM335X2KGX3IHOJAPP5RE34K4KZVN"
                .parse()
                .expect("valid account"),
        });
        assert_eq!(
            asset_contract("Public Global Stellar Network ; September 2015", &usdc).as_deref(),
            Some("CCW67TSZV3SSS2HXMBQ5JFGCKJNXKZM7UQUWUZPUTHXSTZLEO7SJMI75")
        );
    }
}
