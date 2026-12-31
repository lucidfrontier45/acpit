// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! Open documents: saving, external-change reconciliation and tab closing.

use std::path::PathBuf;

use rune::Tx;

use super::{AppState, Document, Prompt};
use crate::model::document::{DiskOutcome, affected};
use crate::model::events::Event;
use rune::TextEdit;

impl AppState {
    fn document(&mut self, path: &str) -> Option<&mut Document> {
        let index = self.tabs.find(path)?;
        self.files.get_mut(index - 1)
    }

    /// Re-reads open documents a watcher notification touched and reconciles the result.
    pub(super) fn reconcile(&mut self, paths: &[String], tx: &mut Tx) {
        let Some(client) = self.client.clone() else {
            return;
        };
        for index in 0..self.files.len() {
            let Some(path) = self.tabs.tabs.get(index + 1).cloned() else {
                continue;
            };
            if !affected(paths, &path) || self.files[index].state.saving {
                continue;
            }
            self.sequence += 1;
            let id = self.sequence;
            self.files[index].read_id = id;
            let client = client.clone();
            let target = path.clone();
            self.spawn_request(
                async move {
                    client
                        .read_text_file(&target)
                        .await
                        .map_err(|e| e.to_string())
                },
                move |result| Event::DiskReRead {
                    id,
                    path: path.clone(),
                    result,
                },
            );
        }
        tx.instant();
    }

    pub(super) fn disk_reread(
        &mut self,
        path: String,
        id: u64,
        result: Result<String, String>,
        tx: &mut Tx,
    ) {
        let Some(doc) = self.document(&path) else {
            return;
        };
        if doc.read_id != id || doc.state.saving {
            return;
        }
        match doc.state.apply_disk(&doc.buffer.text, result) {
            DiskOutcome::Reload(text) => {
                doc.buffer = TextEdit::new(&text);
                if let Some(index) = self.tabs.find(&path) {
                    self.parse_preview(index - 1)
                }
            }
            DiskOutcome::None | DiskOutcome::AdoptSaved | DiskOutcome::Conflict => {}
        }
        tx.instant();
    }

    /// The Save command: asks before overwriting a document with external changes.
    pub(crate) fn save(&mut self, tx: &mut Tx) {
        if self.tabs.doc_index().is_none() || self.confirming() {
            return;
        }
        if self.files[self.tabs.active - 1].state.conflict.is_some() {
            let path = self.tabs.tabs[self.tabs.active].clone();
            self.prompt = Some(Prompt::OverwriteSave(path));
            tx.instant();
        } else {
            self.write(false, tx);
        }
    }

    fn write(&mut self, overwrite: bool, tx: &mut Tx) {
        let Some(client) = self.client.clone() else {
            return;
        };
        let Some(index) = self.tabs.doc_index() else {
            return;
        };
        let doc = &mut self.files[index];
        if doc.state.saving || (!overwrite && !doc.dirty()) {
            return;
        }
        let snapshot = doc.buffer.text.clone();
        let path = self.tabs.tabs[self.tabs.active].clone();
        let baseline = doc.state.saved.clone();
        doc.state.saving = true;
        let written = snapshot.clone();
        let target = path.clone();
        let future = async move {
            if !overwrite
                && client.read_text_file(&target).await.as_deref() != Ok(baseline.as_str())
            {
                return Err(acpit_protocol::RpcError::new(
                    acpit_protocol::ErrorCode::Conflict,
                    "File changed on disk",
                )
                .to_string());
            }
            client
                .write_text_file(&target, &snapshot)
                .await
                .map_err(|e| e.to_string())
        };
        self.spawn_request(future, move |result| Event::FileSaved {
            path: path.clone(),
            snapshot: written.clone(),
            result,
        });
        tx.instant();
    }

    pub(super) fn file_saved(
        &mut self,
        path: String,
        snapshot: String,
        result: Result<(), String>,
        tx: &mut Tx,
    ) {
        let Some(doc) = self.document(&path) else {
            return;
        };
        let message = match result {
            Ok(()) => {
                doc.state.saved_ok(snapshot);
                "Saved".to_owned()
            }
            Err(error) => {
                doc.state.save_failed();
                format!("Save failed: {error}")
            }
        };
        self.notify_at(message, tx);
        // A watcher notification may have raced our write. Recheck the final contents.
        self.reconcile(&[path], tx);
    }

    /// Closes the active document tab.
    pub(crate) fn close_active(&mut self, tx: &mut Tx) {
        let active = self.tabs.active;
        self.close_at(active, tx);
    }

    pub(crate) fn close_at(&mut self, index: usize, tx: &mut Tx) {
        if index == 0 || self.confirming() {
            return;
        }
        let doc = &self.files[index - 1];
        if doc.state.saving {
            self.notify_at("Save in progress".into(), tx);
        } else if doc.dirty() {
            self.confirm_discard(Some(index), None, tx);
        } else {
            self.remove_tab(index, tx);
        }
    }

    fn remove_tab(&mut self, index: usize, tx: &mut Tx) {
        self.files.remove(index - 1);
        self.tabs.close(index);
        self.next_selection();
        tx.instant();
    }

    pub(super) fn confirm_discard(
        &mut self,
        index: Option<usize>,
        switch_to: Option<PathBuf>,
        tx: &mut Tx,
    ) {
        if self.confirming() {
            return;
        }
        self.prompt = Some(match (index, switch_to) {
            (Some(i), _) => Prompt::DiscardTab(i),
            (_, target) => Prompt::DiscardAll(target),
        });
        tx.instant();
    }

    pub(super) fn prompt_answered(&mut self, answer: Option<usize>, tx: &mut Tx) {
        let confirmed = answer == Some(1);
        match self.prompt.take() {
            // Only the document the dialog was about may be overwritten.
            Some(Prompt::OverwriteSave(path))
                if confirmed && self.tabs.active_path() == Some(path.as_str()) =>
            {
                self.write(true, tx)
            }
            Some(Prompt::DiscardTab(i)) if confirmed => self.remove_tab(i, tx),
            Some(Prompt::DiscardAll(target)) if confirmed => {
                self.closing = target.is_none();
                self.transition(target, tx);
            }
            _ => {
                tx.instant();
            }
        }
    }
}
