//! Small XDR helpers.

use bt_types::Xdr;
use stellar_xdr::{Limits, ReadXdr, ScVal, WriteXdr};

pub fn decode<T: ReadXdr>(bytes: &[u8]) -> Option<T> {
    T::from_xdr(bytes, Limits::none()).ok()
}

pub fn encode<T: WriteXdr>(value: &T) -> Option<Xdr> {
    value.to_xdr(Limits::none()).ok()
}

pub fn is_symbol(value: &ScVal, name: &str) -> bool {
    matches!(value, ScVal::Symbol(s) if s.0.as_slice() == name.as_bytes())
}

/// Field of a map keyed by symbols.
pub fn field<'a>(value: &'a ScVal, name: &str) -> Option<&'a ScVal> {
    let ScVal::Map(Some(map)) = value else {
        return None;
    };
    map.0
        .iter()
        .find(|e| is_symbol(&e.key, name))
        .map(|e| &e.val)
}

/// An `i128`, alone or as the `amount` field of a map.
pub fn amount(value: &ScVal) -> Option<i128> {
    match value {
        ScVal::I128(parts) => Some(parts.into()),
        ScVal::Map(_) => match field(value, "amount") {
            Some(ScVal::I128(parts)) => Some(parts.into()),
            _ => None,
        },
        _ => None,
    }
}
