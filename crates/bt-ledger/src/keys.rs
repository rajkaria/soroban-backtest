//! Ledger key helpers.

use bt_types::{SourceError, Xdr};
use sha2::{Digest, Sha256};
use stellar_xdr::{
    ContractDataDurability, ContractId, Hash, LedgerKey, LedgerKeyContractData, LedgerKeyTtl,
    Limits, ReadXdr, ScAddress, ScVal, WriteXdr,
};

pub fn to_xdr<T: WriteXdr>(value: &T) -> Xdr {
    value
        .to_xdr(Limits::none())
        .expect("a decoded XDR value encodes again")
}

pub fn from_xdr<T: ReadXdr>(bytes: &[u8]) -> Result<T, String> {
    T::from_xdr(bytes, Limits::none()).map_err(|e| e.to_string())
}

/// The key of a contract's instance, which every call to it reads.
pub fn instance_key(contract: &str) -> Result<LedgerKey, SourceError> {
    let id: ContractId = contract
        .parse()
        .map_err(|_| SourceError::NotFound(format!("`{contract}` is not a contract ID")))?;
    Ok(LedgerKey::ContractData(LedgerKeyContractData {
        contract: ScAddress::Contract(id),
        key: ScVal::LedgerKeyContractInstance,
        durability: ContractDataDurability::Persistent,
    }))
}

/// Contract entries keep their expiry in a separate entry, keyed by hash.
pub fn ttl_key(key: &LedgerKey) -> Option<LedgerKey> {
    match key {
        LedgerKey::ContractData(_) | LedgerKey::ContractCode(_) => {
            Some(LedgerKey::Ttl(LedgerKeyTtl {
                key_hash: Hash(Sha256::digest(to_xdr(key)).into()),
            }))
        }
        _ => None,
    }
}

pub fn is_temporary(key: &LedgerKey) -> bool {
    matches!(key, LedgerKey::ContractData(k) if k.durability == ContractDataDurability::Temporary)
}
