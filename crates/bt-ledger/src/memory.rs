//! Recently decoded ledgers. Transactions in one ledger share a single decode.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use bt_types::SourceError;
use tokio::sync::{OnceCell, Semaphore};

use crate::view::{LedgerSource, LedgerView};

/// A decoded ledger takes tens of megabytes, so only a few are kept.
const KEEP: usize = 8;
/// Downloads and decodes running at once.
const PARALLEL: usize = 8;

type Slot = Arc<OnceCell<Arc<LedgerView>>>;

pub struct RecentLedgers {
    source: Arc<dyn LedgerSource>,
    slots: Mutex<VecDeque<(u32, Slot)>>,
    permits: Semaphore,
}

impl RecentLedgers {
    pub fn new(source: Arc<dyn LedgerSource>) -> Self {
        Self {
            source,
            slots: Mutex::default(),
            permits: Semaphore::new(PARALLEL),
        }
    }

    fn slot(&self, seq: u32) -> Slot {
        let mut slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(index) = slots.iter().position(|(s, _)| *s == seq) {
            if let Some(hit) = slots.remove(index) {
                slots.push_back(hit);
            }
        } else {
            if slots.len() == KEEP {
                slots.pop_front();
            }
            slots.push_back((seq, Slot::default()));
        }
        slots
            .back()
            .map(|(_, slot)| slot.clone())
            .unwrap_or_default()
    }

    pub async fn ledger(&self, seq: u32) -> Result<Arc<LedgerView>, SourceError> {
        let slot = self.slot(seq);
        slot.get_or_try_init(|| async {
            let _permit = self.permits.acquire().await;
            self.source.ledger(seq).await.map(Arc::new)
        })
        .await
        .cloned()
    }

    pub async fn tip(&self) -> Result<u32, SourceError> {
        self.source.tip().await
    }
}
