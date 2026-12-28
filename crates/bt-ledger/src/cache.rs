//! Compressed ledgers on disk, capped in size, oldest deleted first.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use bt_types::SourceError;

const MAX_BYTES: u64 = 2 * 1024 * 1024 * 1024;

pub struct DiskCache {
    dir: PathBuf,
    max_bytes: u64,
    /// Bytes on disk, or `UNKNOWN` until the folder is first measured.
    bytes: AtomicU64,
}

const UNKNOWN: u64 = u64::MAX;

/// `BACKTEST_CACHE`, or the OS cache folder.
pub fn default_cache_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("BACKTEST_CACHE") {
        return dir.into();
    }
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let base = if cfg!(target_os = "macos") {
        home.map(|h| h.join("Library/Caches"))
    } else {
        std::env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .or_else(|| home.map(|h| h.join(".cache")))
    };
    base.unwrap_or_else(std::env::temp_dir).join("backtest")
}

fn failed(what: &str, path: &Path, error: std::io::Error) -> SourceError {
    SourceError::Cache(format!("cannot {what} {}: {error}", path.display()))
}

impl DiskCache {
    pub fn new(dir: PathBuf) -> Self {
        Self::with_limit(dir, MAX_BYTES)
    }

    pub fn with_limit(dir: PathBuf, max_bytes: u64) -> Self {
        Self {
            dir,
            max_bytes,
            bytes: AtomicU64::new(UNKNOWN),
        }
    }

    pub fn read(&self, name: &str) -> Option<Vec<u8>> {
        std::fs::read(self.dir.join(name)).ok()
    }

    /// Writes through a temporary file, so a stopped run never leaves half a ledger.
    pub fn write(&self, name: &str, bytes: &[u8]) -> Result<(), SourceError> {
        std::fs::create_dir_all(&self.dir).map_err(|e| failed("create", &self.dir, e))?;
        let path = self.dir.join(name);
        let partial = self
            .dir
            .join(format!("{name}.{}.partial", std::process::id()));
        std::fs::write(&partial, bytes).map_err(|e| failed("write", &partial, e))?;
        std::fs::rename(&partial, &path).map_err(|e| failed("write", &path, e))?;
        let added = bytes.len() as u64;
        let known = self.bytes.load(Ordering::Relaxed);
        if known == UNKNOWN || known.saturating_add(added) > self.max_bytes {
            self.trim()
        } else {
            self.bytes.fetch_add(added, Ordering::Relaxed);
            Ok(())
        }
    }

    /// Measures the folder and, when it is over the limit, deletes the oldest
    /// ledgers until it is a tenth below it.
    fn trim(&self) -> Result<(), SourceError> {
        let mut files: Vec<(SystemTime, u64, PathBuf)> = std::fs::read_dir(&self.dir)
            .map_err(|e| failed("read", &self.dir, e))?
            .flatten()
            .filter(|f| f.file_name().to_string_lossy().ends_with(".zst"))
            .filter_map(|f| {
                let meta = f.metadata().ok()?;
                Some((meta.modified().ok()?, meta.len(), f.path()))
            })
            .collect();
        let mut total: u64 = files.iter().map(|f| f.1).sum();
        if total > self.max_bytes {
            files.sort();
            for (_, size, path) in files {
                if total <= self.max_bytes / 10 * 9 {
                    break;
                }
                // Another Backtest process may have deleted it already.
                let _ = std::fs::remove_file(path);
                total -= size;
            }
        }
        self.bytes.store(total, Ordering::Relaxed);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::DiskCache;

    #[test]
    fn oldest_ledgers_go_first_when_the_cache_is_full() {
        let dir = std::env::temp_dir().join(format!("backtest-cache-{}", std::process::id()));
        let cache = DiskCache::with_limit(dir.clone(), 250);
        for name in ["1.xdr.zst", "2.xdr.zst", "3.xdr.zst"] {
            cache.write(name, &[0; 100]).unwrap();
            // File times must differ for "oldest" to mean something.
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(cache.read("1.xdr.zst").is_none());
        assert!(cache.read("2.xdr.zst").is_some());
        assert!(cache.read("3.xdr.zst").is_some());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
