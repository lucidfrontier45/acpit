// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! Explorer requests: directory listings, file opens and watcher refreshes.

use rune::Tx;

use super::{AppState, Document};
use crate::model::events::Event;
use crate::model::explorer::Toggle;
use crate::model::tabs::Open;

impl AppState {
    /// Requests a listing for `path` unless one is already in flight.
    pub(crate) fn load_dir(&mut self, path: String) {
        let Some(client) = self.client.clone() else {
            return;
        };
        if !self.tree.begin_load(&path) {
            return;
        }
        let target = path.clone();
        self.spawn_request(
            async move { client.list_dir(&target).await.map_err(|e| e.to_string()) },
            move |result| Event::DirListed {
                path: path.clone(),
                result,
            },
        );
    }

    pub(super) fn dir_listed(
        &mut self,
        path: String,
        result: Result<Vec<acpit_protocol::FileEntry>, String>,
        tx: &mut Tx,
    ) {
        if self.tree.finish_load(&path, result) {
            self.load_dir(path);
        }
        self.rows = self.tree.rows();
        tx.instant();
    }

    /// Reloads every expanded directory after a watcher notification.
    pub(super) fn refresh_tree(&mut self) {
        for path in self.tree.expanded() {
            self.load_dir(path);
        }
    }

    pub(crate) fn toggle_dir(&mut self, path: String) {
        match self.tree.toggle(&path) {
            Toggle::Collapsed => {}
            Toggle::Load(path) => self.load_dir(path),
        }
        self.rows = self.tree.rows();
    }

    /// Opens a document tab, reading the file if it is not open yet.
    pub(crate) fn open_file(&mut self, path: String) {
        let request = self.next_selection();
        if let Open::Existing(index) = self.tabs.open(&path) {
            self.tabs.select(index);
            return;
        }
        let Some(client) = self.client.clone() else {
            return;
        };
        let target = path.clone();
        self.spawn_request(
            async move {
                client
                    .read_text_file(&target)
                    .await
                    .map_err(|e| e.to_string())
            },
            move |result| Event::FileOpened {
                path: path.clone(),
                request,
                result,
            },
        );
    }

    pub(super) fn file_opened(
        &mut self,
        path: String,
        request: u64,
        result: Result<String, String>,
        tx: &mut Tx,
    ) {
        match result {
            Ok(text) => {
                let index = match self.tabs.open(&path) {
                    Open::Existing(index) => index,
                    Open::New => {
                        let index = self.tabs.add(path);
                        self.files.push(Document::new(text));
                        self.parse_preview(self.files.len() - 1);
                        index
                    }
                };
                // A newer selection owns the tab strip: an older read only adds its document.
                if request == self.select_id {
                    self.tabs.select(index);
                    self.focus_editor(tx);
                }
                tx.instant();
            }
            Err(error) => self.notify_at(error, tx),
        }
    }
}
