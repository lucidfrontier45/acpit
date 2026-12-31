// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! Host core: filesystem, watcher, Git, PTY and ACP.

pub mod acp;
pub mod fs;
pub mod git;
pub mod paths;
pub mod terminal;

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use acpit_protocol::{ErrorCode, FileEntry, GitFileStatus, RpcError, RpcResult};
use tokio::sync::{Mutex, broadcast};

use crate::fs::WatcherManager;
use crate::git::GitEngine;
use crate::paths::WorkspacePaths;
use crate::terminal::{TerminalHandle, TerminalManager};

pub use terminal::CursorReportResponder;

/// Core execution engine for a single local workspace.
pub struct HostCore {
    paths: Arc<WorkspacePaths>,
    watcher: Arc<WatcherManager>,
    git: Arc<GitEngine>,
    terminals: Arc<TerminalManager>,
    agent: Mutex<acp::Agent>,
    shutdown_requested: AtomicBool,
    shutdown_complete: AtomicBool,
    shutdown_lock: Mutex<()>,
}

impl HostCore {
    /// Open an existing directory as the workspace root.
    pub fn new(root: impl AsRef<Path>) -> RpcResult<Self> {
        let paths = Arc::new(WorkspacePaths::new(root.as_ref())?);
        let watcher = Arc::new(WatcherManager::new(paths.clone()));
        let git = Arc::new(GitEngine::new(paths.clone()));
        let terminals = Arc::new(TerminalManager::new(paths.clone()));
        Ok(Self {
            paths,
            watcher,
            git,
            terminals,
            agent: Mutex::default(),
            shutdown_requested: AtomicBool::new(false),
            shutdown_complete: AtomicBool::new(false),
            shutdown_lock: Mutex::new(()),
        })
    }

    pub fn root(&self) -> &Path {
        self.paths.root()
    }

    pub async fn list_dir(&self, path: &str) -> RpcResult<Vec<FileEntry>> {
        self.check_running()?;
        fs::list_dir(self.paths.clone(), path.to_string()).await
    }

    pub async fn read_text_file(&self, path: &str) -> RpcResult<String> {
        self.check_running()?;
        fs::read_text_file(self.paths.clone(), path.to_string()).await
    }

    pub async fn write_text_file(&self, path: &str, content: &str) -> RpcResult<()> {
        self.check_running()?;
        fs::write_text_file(self.paths.clone(), path.to_string(), content.to_string()).await
    }

    pub async fn read_binary_file(&self, path: &str) -> RpcResult<Vec<u8>> {
        self.check_running()?;
        fs::read_binary_file(self.paths.clone(), path.to_string()).await
    }

    pub async fn subscribe_fs(&self) -> RpcResult<broadcast::Receiver<Vec<String>>> {
        self.check_running()?;
        self.watcher.subscribe().await
    }

    pub async fn git_status(&self) -> RpcResult<Vec<GitFileStatus>> {
        self.check_running()?;
        self.git.status().await
    }

    pub async fn git_diff(&self, path: Option<&str>, staged: bool) -> RpcResult<String> {
        self.check_running()?;
        self.git.diff(path, staged).await
    }

    pub async fn git_stage(&self, paths: Vec<String>) -> RpcResult<()> {
        self.check_running()?;
        self.git.stage(paths).await
    }

    pub async fn git_unstage(&self, paths: Vec<String>) -> RpcResult<()> {
        self.check_running()?;
        self.git.unstage(paths).await
    }

    pub async fn git_commit(&self, message: &str) -> RpcResult<()> {
        self.check_running()?;
        self.git.commit(message).await
    }

    pub async fn term_open(
        &self,
        cols: u16,
        rows: u16,
        cwd: Option<String>,
        cmd: Option<Vec<String>>,
    ) -> RpcResult<TerminalHandle> {
        self.check_running()?;
        self.terminals.open(cols, rows, cwd, cmd).await
    }

    pub async fn term_input(&self, term_id: &str, data: Vec<u8>) -> RpcResult<()> {
        self.check_running()?;
        self.terminals.input(term_id, data).await
    }

    pub async fn term_resize(&self, term_id: &str, cols: u16, rows: u16) -> RpcResult<()> {
        self.check_running()?;
        self.terminals.resize(term_id, cols, rows).await
    }

    pub async fn term_close(&self, term_id: &str) -> RpcResult<()> {
        self.terminals.close(term_id).await
    }

    /// Best-effort synchronous close request used by session Drop.
    pub fn term_close_sync(&self, term_id: &str) {
        self.terminals.close_sync(term_id);
    }

    pub async fn subscribe_acp(&self) -> RpcResult<tokio::sync::mpsc::Receiver<acp::AcpEvent>> {
        let mut agent = self.agent.lock().await;
        self.check_running()?;
        agent.subscribe()
    }

    pub async fn acp_spawn(
        &self,
        command: String,
        args: Vec<String>,
        env: HashMap<String, String>,
    ) -> RpcResult<()> {
        let mut agent = self.agent.lock().await;
        self.check_running()?;
        agent.start(self, command, args, env)
    }

    pub async fn acp_send(&self, json: String) -> RpcResult<()> {
        self.check_running()?;
        let sender = self.agent.lock().await.sender()?;
        acp::send(&sender, json).await
    }

    pub async fn acp_stop(&self) -> RpcResult<()> {
        self.agent.lock().await.stop().await
    }

    /// Reject new work once shutdown has been requested; cleanup paths stay exempt.
    fn check_running(&self) -> RpcResult<()> {
        if self.shutdown_requested.load(Ordering::SeqCst) {
            return Err(RpcError::new(ErrorCode::Cancelled, "host is shutting down"));
        }
        Ok(())
    }

    /// Idempotently stop the watcher and reap all terminals.
    pub async fn shutdown(&self) -> RpcResult<()> {
        self.shutdown_requested.store(true, Ordering::SeqCst);
        let _guard = self.shutdown_lock.lock().await;
        if self.shutdown_complete.load(Ordering::SeqCst) {
            return Ok(());
        }
        self.watcher.stop();
        self.acp_stop().await?;
        self.terminals.close_all().await;
        self.shutdown_complete.store(true, Ordering::SeqCst);
        Ok(())
    }

    /// Best-effort synchronous stop request used from Drop paths.
    pub fn request_shutdown_sync(&self) {
        self.shutdown_requested.store(true, Ordering::SeqCst);
        self.watcher.stop();
        self.terminals.request_close_all_sync();
        if let Ok(mut agent) = self.agent.try_lock() {
            agent.request_stop();
        }
    }

    #[cfg(test)]
    pub(crate) fn set_cleanup_timeout(&self, timeout: std::time::Duration) {
        self.terminals.set_cleanup_timeout(timeout);
    }

    #[cfg(test)]
    pub(crate) fn set_events_capacity(&self, capacity: usize) {
        self.terminals.set_events_capacity(capacity);
    }
}

impl Drop for HostCore {
    fn drop(&mut self) {
        if !self.shutdown_complete.load(Ordering::SeqCst) {
            self.request_shutdown_sync();
        }
    }
}

#[cfg(test)]
mod tests;
