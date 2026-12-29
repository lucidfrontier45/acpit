// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! Single shared filesystem watcher with 100 ms debouncing.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use acpit_protocol::{ErrorCode, RpcError, RpcResult};
use notify::RecommendedWatcher;
use notify::RecursiveMode;
use notify_debouncer_mini::{DebounceEventResult, DebouncedEventBatch, Debouncer, new_debouncer};
use tokio::sync::broadcast;

use crate::paths::WorkspacePaths;

const DEBOUNCE: Duration = Duration::from_millis(100);
const BROADCAST_CAPACITY: usize = 1024;
const EXCLUDED_DIRS: [&str; 3] = [".git", "node_modules", "target"];

/// Owns the lazily started watcher and the FS-only broadcast channel.
pub struct WatcherManager {
    paths: Arc<WorkspacePaths>,
    sender: broadcast::Sender<Vec<String>>,
    debouncer: Mutex<Option<Debouncer<RecommendedWatcher>>>,
    start_lock: tokio::sync::Mutex<()>,
    stopped: AtomicBool,
}

impl WatcherManager {
    pub fn new(paths: Arc<WorkspacePaths>) -> Self {
        let (sender, _) = broadcast::channel(BROADCAST_CAPACITY);
        Self {
            paths,
            sender,
            debouncer: Mutex::new(None),
            start_lock: tokio::sync::Mutex::new(()),
            stopped: AtomicBool::new(false),
        }
    }

    /// Register a subscriber, starting the single watcher if needed.
    ///
    /// Returns only after the watcher has been registered on the workspace.
    pub async fn subscribe(self: &Arc<Self>) -> RpcResult<broadcast::Receiver<Vec<String>>> {
        if self.stopped.load(Ordering::SeqCst) {
            return Err(RpcError::new(ErrorCode::Cancelled, "watcher stopped"));
        }
        let _guard = self.start_lock.lock().await;
        if self.stopped.load(Ordering::SeqCst) {
            return Err(RpcError::new(ErrorCode::Cancelled, "watcher stopped"));
        }
        let already = self
            .debouncer
            .lock()
            .map(|guard| guard.is_some())
            .unwrap_or(false);
        if !already {
            let paths = self.paths.clone();
            let sender = self.sender.clone();
            let debouncer =
                tokio::task::spawn_blocking(move || -> RpcResult<Debouncer<RecommendedWatcher>> {
                    let handler_paths = paths.clone();
                    let handler_sender = sender.clone();
                    let mut debouncer =
                        new_debouncer(DEBOUNCE, move |result: DebounceEventResult| {
                            handle_debounced(result, &handler_paths, &handler_sender);
                        })
                        .map_err(|err| {
                            RpcError::new(
                                ErrorCode::Internal,
                                format!("failed to start file watcher: {err}"),
                            )
                        })?;
                    debouncer
                        .watcher()
                        .watch(paths.root(), RecursiveMode::Recursive)
                        .map_err(|err| {
                            RpcError::new(
                                ErrorCode::Io,
                                format!("failed to watch workspace root: {err}"),
                            )
                        })?;
                    Ok(debouncer)
                })
                .await
                .map_err(|err| {
                    RpcError::new(ErrorCode::Internal, format!("watcher task failed: {err}"))
                })??;
            if self.stopped.load(Ordering::SeqCst) {
                drop(debouncer);
                return Err(RpcError::new(ErrorCode::Cancelled, "watcher stopped"));
            }
            if let Ok(mut guard) = self.debouncer.lock() {
                *guard = Some(debouncer);
            }
        }
        Ok(self.sender.subscribe())
    }

    /// Stop the watcher. Subsequent subscribes fail; the channel is closed on drop.
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        if let Ok(mut guard) = self.debouncer.lock()
            && let Some(debouncer) = guard.take()
        {
            drop(debouncer);
        }
    }
}

fn handle_debounced(
    result: DebounceEventResult,
    paths: &WorkspacePaths,
    sender: &broadcast::Sender<Vec<String>>,
) {
    match result {
        Ok(DebouncedEventBatch::Events(events)) => {
            let mut changed: Vec<String> = Vec::new();
            let mut full_reload = false;
            for event in events {
                match paths.relative_posix(&event.path) {
                    Some(rel) if rel.is_empty() => full_reload = true,
                    Some(rel) => {
                        if is_excluded(&rel) {
                            continue;
                        }
                        if !changed.contains(&rel) {
                            changed.push(rel);
                        }
                    }
                    None => {}
                }
            }
            if full_reload {
                let _ = sender.send(Vec::new());
            } else if !changed.is_empty() {
                let _ = sender.send(changed);
            }
        }
        Ok(DebouncedEventBatch::Rescan) => {
            tracing::warn!("file watcher reported missed events; requesting full reload");
            let _ = sender.send(Vec::new());
        }
        Ok(_) => {}
        Err(err) => {
            tracing::warn!(error = %err, "file watcher error");
        }
    }
}

fn is_excluded(rel: &str) -> bool {
    rel.split('/')
        .any(|component| EXCLUDED_DIRS.contains(&component))
}
