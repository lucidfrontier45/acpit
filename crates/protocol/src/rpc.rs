// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! RPC requests, responses and error codes.

use std::collections::HashMap;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::event::{FileEntry, GitFileStatus};

/// Result type used across the protocol and client API.
pub type RpcResult<T> = Result<T, RpcError>;

/// Machine-readable error classification. Callers branch on the code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ErrorCode {
    // I/O and paths
    Io,
    NotFound,
    InvalidPath,
    PermissionDenied,
    // Input and limits
    InvalidArgument,
    InvalidEncoding,
    PayloadTooLarge,
    Conflict,
    // Feature and execution
    Git,
    Terminal,
    Unsupported,
    Internal,
    // Transport and interruption
    Protocol,
    Timeout,
    Disconnected,
    Cancelled,
}

/// Common error carried by responses and the client API.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RpcError {
    pub code: ErrorCode,
    pub message: String,
}

impl RpcError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    pub fn io(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Io, message)
    }

    pub fn invalid_path(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::InvalidPath, message)
    }

    pub fn invalid_argument(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::InvalidArgument, message)
    }

    pub fn unsupported(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Unsupported, message)
    }
}

impl fmt::Display for RpcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}: {}", self.code, self.message)
    }
}

impl std::error::Error for RpcError {}

impl From<std::io::Error> for RpcError {
    fn from(err: std::io::Error) -> Self {
        use std::io::ErrorKind;
        let code = match err.kind() {
            ErrorKind::NotFound => ErrorCode::NotFound,
            ErrorKind::PermissionDenied => ErrorCode::PermissionDenied,
            ErrorKind::InvalidInput => ErrorCode::InvalidArgument,
            _ => ErrorCode::Io,
        };
        Self::new(code, err.to_string())
    }
}

/// Requests sent from the client to the host engine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RpcRequest {
    // Bridge control
    Ping {
        seq: u64,
    },
    InitWorkspace {
        root: String,
    },

    // File system
    ListDir {
        path: String,
    },
    ReadTextFile {
        path: String,
    },
    WriteTextFile {
        path: String,
        content: String,
    },
    ReadBinaryFile {
        path: String,
    },

    // Git
    GitStatus,
    GitDiff {
        #[serde(default)]
        path: Option<String>,
        #[serde(default)]
        staged: bool,
    },
    GitStage {
        paths: Vec<String>,
    },
    GitUnstage {
        paths: Vec<String>,
    },
    GitCommit {
        message: String,
    },

    // Terminal
    TermOpen {
        cols: u16,
        rows: u16,
        #[serde(default)]
        cwd: Option<String>,
        #[serde(default)]
        cmd: Option<Vec<String>>,
    },
    TermResize {
        term_id: String,
        cols: u16,
        rows: u16,
    },
    TermClose {
        term_id: String,
    },

    // ACP
    AcpSpawn {
        command: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        env: HashMap<String, String>,
    },
    AcpStop,
}

/// Responses returned by the host engine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RpcResponse {
    Pong { seq: u64 },
    Ok,
    DirEntries(Vec<FileEntry>),
    TextContent(String),
    BinaryContent(#[serde(with = "serde_bytes")] Vec<u8>),
    GitStatus(Vec<GitFileStatus>),
    GitDiff(String),
    TermOpened { term_id: String },
}
