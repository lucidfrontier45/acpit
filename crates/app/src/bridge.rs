// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! UI-thread side of the Tokio to Rune event bridge.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use rune::Waker;

use crate::model::events::Event;

/// One asynchronous result tagged with the workspace generation it belongs to. Results from
/// an earlier generation (a workspace that was already switched away from) are discarded.
pub(crate) struct Message {
    pub(crate) generation: u64,
    pub(crate) event: Event,
}

#[derive(Default)]
struct Shared {
    queue: Mutex<Vec<Message>>,
    waker: Mutex<Option<Waker>>,
}

fn lock<T>(slot: &Mutex<T>) -> MutexGuard<'_, T> {
    slot.lock().unwrap_or_else(PoisonError::into_inner)
}

/// UI-thread owner of the queue plus optional Rune waker. Holds no Tokio types.
#[derive(Clone, Default)]
pub(crate) struct Bridge {
    shared: Arc<Shared>,
}

/// Cheap clone of Bridge for Tokio worker threads (send-only).
#[derive(Clone)]
pub(crate) struct BridgeHandle {
    shared: Arc<Shared>,
}

impl Bridge {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Stores the Rune waker used to schedule `AppSpec::poll`.
    pub(crate) fn set_waker(&self, waker: Waker) {
        *lock(&self.shared.waker) = Some(waker);
    }

    /// Takes every queued message.
    pub(crate) fn drain(&self) -> Vec<Message> {
        std::mem::take(&mut *lock(&self.shared.queue))
    }

    /// A handle sharing this bridge's queue and waker.
    pub(crate) fn handle(&self) -> BridgeHandle {
        BridgeHandle {
            shared: Arc::clone(&self.shared),
        }
    }
}

impl BridgeHandle {
    /// Pushes a message and wakes the UI thread when a waker is installed.
    pub(crate) fn send(&self, generation: u64, event: Event) {
        lock(&self.shared.queue).push(Message { generation, event });
        let waker = lock(&self.shared.waker).clone();
        if let Some(waker) = waker {
            waker();
        }
    }
}
