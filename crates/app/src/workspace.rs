// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! The client is opened and shut down on Tokio, never on the GPUI event loop.

use acpit_transport::{FsChanged, LocalWorkspaceClient, WorkspaceClient};
use std::{path::PathBuf, sync::Arc};
use tokio::sync::broadcast;

pub type Client = Arc<dyn WorkspaceClient>;

#[derive(Debug, PartialEq, Eq)]
pub enum DiskChange {
    Unchanged,
    MatchesEditor,
    Reload,
    Conflict,
}

/// Compare at delivery, not when starting the read: the user may have typed meanwhile.
pub fn disk_change(saved: &str, editor: &str, disk: &str) -> DiskChange {
    if saved == disk {
        DiskChange::Unchanged
    } else if editor == disk {
        DiskChange::MatchesEditor
    } else if editor == saved {
        DiskChange::Reload
    } else {
        DiskChange::Conflict
    }
}

pub struct Connection {
    pub root: PathBuf,
    pub client: Client,
    pub changes: broadcast::Receiver<FsChanged>,
}

pub async fn replace(
    old: Option<Client>,
    root: Option<PathBuf>,
) -> Result<Option<Connection>, String> {
    if let Some(client) = old {
        client
            .shutdown()
            .await
            .map_err(|e| format!("Shutdown failed: {e}"))?;
    }
    let Some(root) = root else { return Ok(None) };
    let path = root.clone();
    let client: Client = Arc::new(
        tokio::task::spawn_blocking(move || LocalWorkspaceClient::open(path))
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?,
    );
    match client.subscribe_fs().await {
        Ok(changes) => Ok(Some(Connection {
            root,
            client,
            changes,
        })),
        Err(error) => {
            let _ = client.shutdown().await;
            Err(error.to_string())
        }
    }
}
