// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! Tokio runtime and workspace client jobs feeding the event bridge.

use std::future::Future;
use std::path::PathBuf;

use acpit_transport::FsChanged;
use tokio::runtime::Runtime;
use tokio::sync::broadcast::error::RecvError;

use crate::bridge::BridgeHandle;
use crate::model::events::Event;
use crate::workspace::{self, Client};

/// Owns the multi-thread Tokio runtime the workspace client runs on.
pub(crate) struct Jobs {
    rt: Option<Runtime>,
}

impl Jobs {
    pub(crate) fn new() -> Self {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_time()
            .build()
            .expect("build tokio runtime");
        Self { rt: Some(rt) }
    }

    pub(crate) fn spawn(
        &self,
        task: impl Future<Output = ()> + Send + 'static,
    ) -> tokio::task::AbortHandle {
        self.runtime().spawn(task).abort_handle()
    }

    fn runtime(&self) -> &Runtime {
        self.rt.as_ref().expect("tokio runtime alive")
    }

    /// Shuts the previous client down (if any) and opens `root` (None: shutdown only) on the
    /// runtime, reporting `Event::Connect` under `generation`.
    pub(crate) fn connect(
        &self,
        bridge: BridgeHandle,
        generation: u64,
        old: Option<Client>,
        root: Option<PathBuf>,
    ) {
        self.spawn_request(
            bridge,
            generation,
            workspace::replace(old, root),
            Event::Connect,
        );
    }

    /// Shuts a client down whose connection is no longer wanted, ignoring the result.
    pub(crate) fn shutdown_client(&self, client: Client) {
        self.runtime().spawn(async move {
            let _ = client.shutdown().await;
        });
    }

    /// Forwards file-watcher notifications from `changes` to the bridge until it closes.
    pub(crate) fn forward_fs(
        &self,
        bridge: BridgeHandle,
        generation: u64,
        mut changes: tokio::sync::broadcast::Receiver<FsChanged>,
    ) {
        self.runtime().spawn(async move {
            loop {
                match changes.recv().await {
                    Ok(change) => {
                        let paths = if change.is_full_reload() {
                            Vec::new()
                        } else {
                            change.paths
                        };
                        bridge.send(generation, Event::Watcher(paths));
                    }
                    Err(RecvError::Lagged(_)) => {
                        bridge.send(generation, Event::Watcher(Vec::new()));
                    }
                    Err(RecvError::Closed) => {
                        bridge.send(generation, Event::WatcherClosed);
                        break;
                    }
                }
            }
        });
    }

    /// Runs `future` and reports its result under `generation`; the UI side drops it when the
    /// workspace moved on.
    pub(crate) fn spawn_request<F, T, M>(
        &self,
        bridge: BridgeHandle,
        generation: u64,
        future: F,
        make: M,
    ) where
        F: Future<Output = Result<T, String>> + Send + 'static,
        T: Send + 'static,
        M: FnOnce(Result<T, String>) -> Event + Send + 'static,
    {
        self.runtime().spawn(async move {
            let result = future.await;
            bridge.send(generation, make(result));
        });
    }
}

impl Drop for Jobs {
    fn drop(&mut self) {
        if let Some(rt) = self.rt.take() {
            rt.shutdown_background();
        }
    }
}
