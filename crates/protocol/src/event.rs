// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! Shared data types and bidirectional stream events.

use serde::{Deserialize, Serialize};

/// Entry returned by ListDir. All paths are workspace-relative POSIX paths.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub size: u64,
}

/// Working tree status of a single path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitFileStatus {
    pub path: String,
    /// First character of the porcelain XY status.
    pub index: char,
    /// Second character of the porcelain XY status.
    pub worktree: char,
    /// Previous path for renames/copies, when it lies inside the workspace.
    #[serde(default)]
    pub original_path: Option<String>,
}

/// Events streamed in either direction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum StreamEvent {
    // Terminal (bidirectional)
    TermInput {
        term_id: String,
        #[serde(with = "serde_bytes")]
        data: Vec<u8>,
    },
    TermOutput {
        term_id: String,
        #[serde(with = "serde_bytes")]
        data: Vec<u8>,
    },
    TermExit {
        term_id: String,
        code: Option<i32>,
    },

    // File watcher (Bridge -> Client)
    FsChanged {
        paths: Vec<String>,
    },

    // ACP (bidirectional, JSON-RPC 2.0 passthrough)
    AcpMessage {
        json: String,
    },
    AcpExited {
        code: Option<i32>,
    },
}
