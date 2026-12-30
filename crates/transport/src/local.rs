// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! In-process WorkspaceClient backed by a shared HostCore.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use acpit_host_core::HostCore;
use acpit_protocol::{FileEntry, GitFileStatus, RpcError, RpcResult};
use async_trait::async_trait;
use tokio::sync::{broadcast, mpsc};
use tokio::task::JoinHandle;

use crate::client::WorkspaceClient;
use crate::session::{AcpEvent, TerminalSession};
use crate::{FS_BROADCAST_CAPACITY, FsChanged, spawn_fs_forwarder};

/// Local workspace client calling HostCore directly without serialization.
pub struct LocalWorkspaceClient {
    host: Arc<HostCore>,
    pub(crate) forwarders: Mutex<Vec<JoinHandle<()>>>,
}

impl LocalWorkspaceClient {
    /// Open a local workspace root.
    pub fn open(root: impl AsRef<Path>) -> RpcResult<Self> {
        let host = Arc::new(HostCore::new(root)?);
        Ok(Self::from_host(host))
    }

    /// Wrap an existing shared host.
    pub fn from_host(host: Arc<HostCore>) -> Self {
        Self {
            host,
            forwarders: Mutex::new(Vec::new()),
        }
    }

    /// Access the shared host (for diagnostics and tests).
    pub fn host(&self) -> &Arc<HostCore> {
        &self.host
    }

    fn abort_forwarders(&self) {
        if let Ok(mut handles) = self.forwarders.lock() {
            for handle in handles.drain(..) {
                handle.abort();
            }
        }
    }
}

fn acp_unsupported<T>() -> RpcResult<T> {
    Err(RpcError::unsupported(
        "ACP agent integration is not available in Phase 1a",
    ))
}

#[async_trait]
impl WorkspaceClient for LocalWorkspaceClient {
    async fn ping(&self, seq: u64) -> RpcResult<u64> {
        Ok(seq)
    }

    async fn shutdown(&self) -> RpcResult<()> {
        let result = self.host.shutdown().await;
        self.abort_forwarders();
        result
    }

    async fn subscribe_fs(&self) -> RpcResult<broadcast::Receiver<FsChanged>> {
        let source = self.host.subscribe_fs().await?;
        let (receiver, handle) = spawn_fs_forwarder(source, FS_BROADCAST_CAPACITY);
        if let Ok(mut handles) = self.forwarders.lock() {
            // Forwarders end on their own once their receiver is dropped; keep only the
            // live ones so repeated subscribe/drop cycles do not accumulate handles.
            handles.retain(|existing| !existing.is_finished());
            handles.push(handle);
        }
        Ok(receiver)
    }

    async fn list_dir(&self, path: &str) -> RpcResult<Vec<FileEntry>> {
        self.host.list_dir(path).await
    }

    async fn read_text_file(&self, path: &str) -> RpcResult<String> {
        self.host.read_text_file(path).await
    }

    async fn write_text_file(&self, path: &str, content: &str) -> RpcResult<()> {
        self.host.write_text_file(path, content).await
    }

    async fn read_binary_file(&self, path: &str) -> RpcResult<Vec<u8>> {
        self.host.read_binary_file(path).await
    }

    async fn git_status(&self) -> RpcResult<Vec<GitFileStatus>> {
        self.host.git_status().await
    }

    async fn git_diff(&self, path: Option<&str>, staged: bool) -> RpcResult<String> {
        self.host.git_diff(path, staged).await
    }

    async fn git_stage(&self, paths: Vec<String>) -> RpcResult<()> {
        self.host.git_stage(paths).await
    }

    async fn git_unstage(&self, paths: Vec<String>) -> RpcResult<()> {
        self.host.git_unstage(paths).await
    }

    async fn git_commit(&self, message: &str) -> RpcResult<()> {
        self.host.git_commit(message).await
    }

    async fn term_open(
        &self,
        cols: u16,
        rows: u16,
        cwd: Option<String>,
        cmd: Option<Vec<String>>,
    ) -> RpcResult<TerminalSession> {
        let handle = self.host.term_open(cols, rows, cwd, cmd).await?;
        Ok(TerminalSession::new(
            handle.term_id,
            self.host.clone(),
            handle.events,
            handle.finish,
        ))
    }

    async fn subscribe_acp(&self) -> RpcResult<mpsc::Receiver<AcpEvent>> {
        acp_unsupported()
    }

    async fn acp_spawn(
        &self,
        command: String,
        args: Vec<String>,
        env: HashMap<String, String>,
    ) -> RpcResult<()> {
        self.host.acp_spawn(command, args, env).await
    }

    async fn acp_send(&self, json: String) -> RpcResult<()> {
        self.host.acp_send(json).await
    }

    async fn acp_stop(&self) -> RpcResult<()> {
        self.host.acp_stop().await
    }
}

impl Drop for LocalWorkspaceClient {
    fn drop(&mut self) {
        self.abort_forwarders();
        self.host.request_shutdown_sync();
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            let host = self.host.clone();
            runtime.spawn(async move {
                let _ = host.shutdown().await;
            });
        }
    }
}
