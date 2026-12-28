//! Types and traits shared by every Backtest crate. No I/O happens here.
//!
//! XDR values travel as raw bytes because the two linked hosts use different
//! `stellar-xdr` majors. In JSON, XDR is base64, hashes are hex and token
//! amounts are decimal strings.

mod bundle;
mod capture;
mod errors;
mod outcome;
mod report;
mod source;

pub use bundle::{read_bundle, write_bundle, BundleError};
pub use capture::*;
pub use errors::closest_cause;
pub use outcome::*;
pub use report::*;
pub use source::*;

/// XDR bytes. Base64 in JSON.
pub type Xdr = Vec<u8>;
/// A 32-byte hash. Hex in JSON.
pub type Hash32 = [u8; 32];
