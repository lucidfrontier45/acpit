// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! Git panel requests: status refresh and stage/unstage/commit operations.

use std::time::Duration;

use rune::Tx;

use super::AppState;
use crate::model::events::Event;
use crate::model::git::{DiffText, Operation, Outcome};

/// Delay before a status refresh runs so bursts of watcher events coalesce.
const REFRESH_DELAY: Duration = Duration::from_millis(250);

impl AppState {
    pub(crate) fn refresh_git(&mut self, tx: &mut Tx) {
        let Some(client) = self.client.clone() else {
            return;
        };
        let job = async move {
            tokio::time::sleep(REFRESH_DELAY).await;
            client.git_status().await.map_err(|e| e.to_string())
        };
        if let Some(previous) = self.status_job.take() {
            previous.abort()
        }
        self.status_id += 1;
        let id = self.status_id;
        let handle = self.bridge.handle();
        let generation = self.generation;
        if let Some(jobs) = &self.jobs {
            self.status_job =
                Some(jobs.spawn(async move {
                    handle.send(generation, Event::GitStatus(id, job.await))
                }));
        }
        tx.instant();
    }

    pub(crate) fn show_diff(&mut self, path: String, staged: bool, untracked: bool) {
        let Some(client) = self.client.clone() else {
            return;
        };
        if self.git.busy {
            return;
        }
        self.dismiss_diff();
        let id = self.diff_id;
        self.git.diff = Some("Loading…".into());
        self.spawn_request(
            async move {
                if untracked {
                    // Untracked files have no patch: send the contents as raw text.
                    client
                        .read_text_file(&path)
                        .await
                        .map(|text| DiffText::Raw(format!("New file: {path}\n{text}")))
                } else {
                    client
                        .git_diff(Some(&path), staged)
                        .await
                        .map(DiffText::Patch)
                }
                .map_err(|e| e.to_string())
            },
            move |result| Event::Diff(id, result),
        );
    }

    pub(crate) fn dismiss_diff(&mut self) {
        self.diff_id += 1;
        self.git.diff = None;
        self.diff.set_files(vec![]);
    }

    pub(crate) fn git_operation(&mut self, op: Operation, tx: &mut Tx) {
        let Some(client) = self.client.clone() else {
            return;
        };
        if !self.git.begin() {
            return;
        }
        self.dismiss_diff();
        let submitted = op.submitted();
        let job = async move {
            match op {
                Operation::Stage(paths) => client.git_stage(paths).await,
                Operation::Unstage(paths) => client.git_unstage(paths).await,
                Operation::Commit(message) => client.git_commit(message.trim()).await,
            }
            .map_err(|e| e.to_string())
        };
        self.spawn_request(job, move |result| Event::GitOperation {
            submitted: submitted.clone(),
            result,
        });
        tx.instant();
    }

    pub(super) fn git_finished(
        &mut self,
        submitted: Option<String>,
        result: Result<(), String>,
        tx: &mut Tx,
    ) {
        let outcome = self
            .git
            .finish(submitted.as_deref(), &self.git_message.text, result);
        if let Outcome::Committed { clear_message } = outcome {
            if clear_message {
                self.git_message = rune::TextEdit::new("");
            }
            self.notify_at("Committed".into(), tx);
        }
        self.refresh_git(tx);
        tx.instant();
    }
}
