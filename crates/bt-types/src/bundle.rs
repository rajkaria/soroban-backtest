//! A file of captures. Transactions on one contract share most of their state
//! and code, so every long string is stored once and referred to by number.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

use crate::Capture;

/// Shorter strings cost less in place than a reference would save.
const SHARE_FROM: usize = 64;
/// Neither base64 nor hex uses this character.
const MARK: char = '@';

#[derive(Serialize, Deserialize)]
struct File {
    strings: Vec<String>,
    captures: Vec<Value>,
}

#[derive(Debug, Error)]
pub enum BundleError {
    #[error("the capture file is not valid: {0}")]
    Json(#[from] serde_json::Error),
    #[error("the capture file refers to missing string {0}")]
    Dangling(String),
}

fn visit(
    value: &mut Value,
    change: &mut impl FnMut(&mut String) -> Result<(), BundleError>,
) -> Result<(), BundleError> {
    match value {
        Value::String(text) => change(text),
        Value::Array(items) => items.iter_mut().try_for_each(|v| visit(v, change)),
        Value::Object(fields) => fields.values_mut().try_for_each(|v| visit(v, change)),
        _ => Ok(()),
    }
}

pub fn write_bundle(captures: &[Capture]) -> Result<Vec<u8>, BundleError> {
    let mut strings = Vec::new();
    let mut numbers: HashMap<String, usize> = HashMap::new();
    let mut stored = Vec::new();
    for capture in captures {
        let mut value = serde_json::to_value(capture)?;
        visit(&mut value, &mut |text| {
            if text.len() >= SHARE_FROM {
                let next = strings.len();
                let number = *numbers.entry(text.clone()).or_insert(next);
                if number == next {
                    strings.push(text.clone());
                }
                *text = format!("{MARK}{number}");
            }
            Ok(())
        })?;
        stored.push(value);
    }
    let file = File {
        strings,
        captures: stored,
    };
    Ok(serde_json::to_vec(&file)?)
}

pub fn read_bundle(bytes: &[u8]) -> Result<Vec<Capture>, BundleError> {
    let mut file: File = serde_json::from_slice(bytes)?;
    let strings = file.strings;
    let mut captures = Vec::new();
    for mut value in file.captures.drain(..) {
        visit(&mut value, &mut |text| {
            if let Some(number) = text.strip_prefix(MARK) {
                let shared = number.parse().ok().and_then(|n: usize| strings.get(n));
                *text = shared
                    .cloned()
                    .ok_or_else(|| BundleError::Dangling(text.clone()))?;
            }
            Ok(())
        })?;
        captures.push(serde_json::from_value(value)?);
    }
    Ok(captures)
}
