// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! Unified client trait used by the CLI and UI.

use std::collections::HashMap;

use acpit_protocol::{FileEntry, GitFileStatus, RpcResult};
use async_trait::async_trait;
use tokio::sync::{broadcast, mpsc};

use crate::FsChanged;
use crate::session::{AcpEvent, TerminalSession};

#[async_trait]
pub trait WorkspaceClient: Send + Sync {
    /// Absolute workspace path as seen by the agent process.
    fn acp_cwd(&self) -> std::path::PathBuf;
    async fn ping(&self, seq: u64) -> RpcResult<u64>;
    async fn shutdown(&self) -> RpcResult<()>;
    async fn subscribe_fs(&self) -> RpcResult<broadcast::Receiver<FsChanged>>;

    // File system
    async fn list_dir(&self, path: &str) -> RpcResult<Vec<FileEntry>>;
    async fn read_text_file(&self, path: &str) -> RpcResult<String>;
    async fn write_text_file(&self, path: &str, content: &str) -> RpcResult<()>;
    async fn read_binary_file(&self, path: &str) -> RpcResult<Vec<u8>>;

    // Git
    async fn git_status(&self) -> RpcResult<Vec<GitFileStatus>>;
    async fn git_diff(&self, path: Option<&str>, staged: bool) -> RpcResult<String>;
    async fn git_stage(&self, paths: Vec<String>) -> RpcResult<()>;
    async fn git_unstage(&self, paths: Vec<String>) -> RpcResult<()>;
    async fn git_commit(&self, message: &str) -> RpcResult<()>;

    // Terminal
    async fn term_open(
        &self,
        cols: u16,
        rows: u16,
        cwd: Option<String>,
        cmd: Option<Vec<String>>,
    ) -> RpcResult<TerminalSession>;

    // ACP: subscribe before spawning; one receiver per agent.
    async fn subscribe_acp(&self) -> RpcResult<mpsc::Receiver<AcpEvent>>;
    async fn acp_spawn(
        &self,
        command: String,
        args: Vec<String>,
        env: HashMap<String, String>,
    ) -> RpcResult<()>;
    async fn acp_send(&self, json: String) -> RpcResult<()>;
    async fn acp_stop(&self) -> RpcResult<()>;
}
