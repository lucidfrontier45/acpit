// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! Client-facing workspace API and local in-process implementation.

pub mod acp;
pub mod client;
pub mod local;
pub mod session;

pub use acpit_host_core::CursorReportResponder;
pub use client::WorkspaceClient;
pub use local::LocalWorkspaceClient;
pub use session::{AcpEvent, TerminalEvent, TerminalSession};

use tokio::sync::broadcast;

/// Filesystem change notification delivered to subscribers.
///
/// An empty path list means the scope is unknown and consumers must reload everything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FsChanged {
    pub paths: Vec<String>,
}

impl FsChanged {
    /// True when the consumer must treat this as a full reload.
    pub fn is_full_reload(&self) -> bool {
        self.paths.is_empty()
    }
}

/// Broadcast capacity of the FS change channel.
pub const FS_BROADCAST_CAPACITY: usize = 1024;

/// Forward host watcher paths into a client-facing FS broadcast channel.
///
/// Host-side lag is converted into an empty path list (full reload). The task ends as
/// soon as the last client receiver is dropped, releasing its host subscription, or when
/// the host channel closes.
pub(crate) fn spawn_fs_forwarder(
    mut source: broadcast::Receiver<Vec<String>>,
    capacity: usize,
) -> (broadcast::Receiver<FsChanged>, tokio::task::JoinHandle<()>) {
    let (sender, receiver) = broadcast::channel::<FsChanged>(capacity);
    let handle = tokio::spawn(async move {
        loop {
            let change = tokio::select! {
                _ = sender.closed() => break,
                change = source.recv() => match change {
                    Ok(paths) => FsChanged { paths },
                    Err(broadcast::error::RecvError::Lagged(skipped)) => {
                        tracing::warn!(skipped, "fs subscription lagged; requesting full reload");
                        FsChanged { paths: Vec::new() }
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                },
            };
            let _ = sender.send(change);
        }
    });
    (receiver, handle)
}

#[cfg(test)]
mod tests;
