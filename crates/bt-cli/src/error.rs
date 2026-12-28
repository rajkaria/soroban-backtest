//! What can stop a command, and the exit code for each.

use bt_types::{BundleError, SourceError};
use thiserror::Error;

pub const EXIT_DIFFERENCES: u8 = 1;
pub const EXIT_USAGE: u8 = 2;
pub const EXIT_DATA: u8 = 3;
pub const EXIT_NOTHING_JUDGED: u8 = 4;

#[derive(Debug, Error)]
pub enum CommandError {
    #[error("{0}")]
    Usage(String),
    #[error("{0}")]
    Source(#[from] SourceError),
    #[error("{0}")]
    Bundle(#[from] BundleError),
    #[error("{0}")]
    Io(String),
}

impl CommandError {
    pub fn exit_code(&self) -> u8 {
        match self {
            CommandError::Usage(_) => EXIT_USAGE,
            CommandError::Source(_) | CommandError::Bundle(_) | CommandError::Io(_) => EXIT_DATA,
        }
    }
}
