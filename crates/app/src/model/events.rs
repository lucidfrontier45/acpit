// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! Every asynchronous result reaches the UI as one of these plain values, so the UI thread
//! only ever applies data and never waits on a future.

use acpit_protocol::{FileEntry, GitFileStatus};

use crate::workspace::Connection;

/// Result of the Tokio side of a workspace switch or shutdown.
pub(crate) enum Event {
    Chat(
        crate::state::chat::Notice,
        Option<tokio::sync::OwnedSemaphorePermit>,
    ),
    /// `Ok(Some)`: connected to a root. `Ok(None)`: shut down without opening a new root.
    Connect(Result<Option<Connection>, String>),
    DirListed {
        path: String,
        result: Result<Vec<FileEntry>, String>,
    },
    FileOpened {
        path: String,
        /// Selection request the read belongs to; a newer selection makes it stale.
        request: u64,
        result: Result<String, String>,
    },
    /// The write finished; `snapshot` is what was sent and becomes the baseline on success.
    FileSaved {
        path: String,
        snapshot: String,
        result: Result<(), String>,
    },
    /// A watcher-triggered re-read of an open document.
    DiskReRead {
        id: u64,
        path: String,
        result: Result<String, String>,
    },
    Output(u64, Vec<u8>, tokio::sync::oneshot::Sender<()>),
    ShellExit(u64, String),
    Preview {
        path: String,
        revision: u64,
        result: Result<(Vec<super::markdown::Block>, super::markdown::ImageCache), String>,
    },
    GitStatus(u64, Result<Vec<GitFileStatus>, String>),
    GitOperation {
        /// The commit message that was submitted, for stage/unstage/commit results alike.
        submitted: Option<String>,
        result: Result<(), String>,
    },
    /// A diff request; `Ok` carries whether the text is a patch or raw file contents.
    Diff(u64, Result<super::git::DiffText, String>),
    /// Watcher notification; an empty list means a full reload.
    Watcher(Vec<String>),
    WatcherClosed,
}

/// Status line text after a failed switch or shutdown.
pub(crate) fn connect_failed_status(error: &str) -> String {
    format!("Disconnected · {error}")
}

/// Short text for a failed `git status` when the root is not a repository.
pub(crate) fn git_error_text(error: &str) -> String {
    if error.contains("not a git repository") {
        "Not a Git repository".into()
    } else {
        error.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_and_error_texts_match_the_previous_wording() {
        assert_eq!(connect_failed_status("boom"), "Disconnected · boom");
        assert_eq!(
            git_error_text("fatal: not a git repository"),
            "Not a Git repository"
        );
        assert_eq!(git_error_text("other"), "other");
    }
}
