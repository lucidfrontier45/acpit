// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

use super::{CloseTab, Save, Workspace};
use crate::editor::{Editor, OverBudget};
use crate::workspace::{DiskChange, disk_change};
use gpui::{App, Context, Entity, PromptLevel, Window, prelude::*};

pub(super) struct Document {
    pub editor: Entity<Editor>,
    saved: String,
    pub saving: bool,
    pub preview: crate::markdown::Preview,
    pub conflict: Option<String>,
    refresh: Option<gpui::Task<()>>,
}

impl Document {
    pub fn new(text: String, cx: &mut Context<Workspace>) -> Self {
        let editor = cx.new(|cx| Editor::new(text.clone(), true, false, cx));
        cx.observe(&editor, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&editor, |app, _, _: &OverBudget, cx| {
            app.notify_user("File would exceed the text size limit".into(), cx);
        })
        .detach();
        Self {
            editor,
            saved: text,
            saving: false,
            preview: Default::default(),
            conflict: None,
            refresh: None,
        }
    }

    pub fn dirty(&self, cx: &App) -> bool {
        self.editor.read(cx).text() != self.saved
    }
}

impl Workspace {
    pub(super) fn reconcile(&mut self, paths: &[String], cx: &mut Context<Self>) {
        let Some(client) = self.client.clone() else {
            return;
        };
        for (path, doc) in self.tabs.iter().skip(1).zip(&mut self.files) {
            doc.preview.invalidate(path, paths);
            if !paths.is_empty()
                && !paths
                    .iter()
                    .any(|p| path.eq_ignore_ascii_case(p) || path.starts_with(&format!("{p}/")))
            {
                continue;
            }
            if doc.saving {
                continue;
            }
            let client = client.clone();
            let key = path.clone();
            let editor = doc.editor.clone();
            let read = tokio::spawn(async move { client.read_text_file(&key).await });
            doc.refresh = Some(cx.spawn(async move |this, cx| {
                let result = read
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|r| r.map_err(|e| e.to_string()));
                let _ = this.update(cx, |app, cx| {
                    let Some(doc) = app.files.iter_mut().find(|d| d.editor == editor) else {
                        return;
                    };
                    doc.conflict = match result {
                        Err(e) => Some(format!("File unavailable · {e}")),
                        Ok(text) => match disk_change(&doc.saved, editor.read(cx).text(), &text) {
                            DiskChange::Unchanged => None,
                            DiskChange::Conflict => {
                                Some("Changed on disk · Your edits are preserved".into())
                            }
                            DiskChange::MatchesEditor => {
                                doc.saved = text;
                                None
                            }
                            DiskChange::Reload => {
                                editor.update(cx, |e, cx| e.reload(text.clone(), cx));
                                doc.saved = text;
                                None
                            }
                        },
                    };
                    cx.notify();
                });
            }));
        }
    }

    pub(super) fn save(&mut self, _: &Save, window: &mut Window, cx: &mut Context<Self>) {
        if self.active == 0 || self.confirming {
            return;
        }
        let doc = &self.files[self.active - 1];
        if doc.conflict.is_some() {
            let editor = doc.editor.clone();
            let answer = window.prompt(
                PromptLevel::Warning,
                "Overwrite external changes?",
                Some(&self.tabs[self.active]),
                &["Cancel", "Overwrite"],
                cx,
            );
            self.confirming = true;
            cx.spawn(async move |this, cx| {
                let yes = matches!(answer.await, Ok(1));
                let _ = this.update(cx, |app, cx| {
                    app.confirming = false;
                    if yes && app.active > 0 && app.files[app.active - 1].editor == editor {
                        app.write(true, cx);
                    }
                });
            })
            .detach();
        } else {
            self.write(false, cx);
        }
    }

    fn write(&mut self, overwrite: bool, cx: &mut Context<Self>) {
        let Some(client) = self.client.clone() else {
            return;
        };
        let doc = &mut self.files[self.active - 1];
        if doc.saving || (!overwrite && !doc.dirty(cx)) {
            return;
        }
        let editor = doc.editor.clone();
        let snapshot = editor.read(cx).text().to_owned();
        let path = self.tabs[self.active].clone();
        let changed = path.clone();
        let baseline = doc.saved.clone();
        doc.refresh = None;
        doc.saving = true;
        let job = tokio::spawn(async move {
            if !overwrite && client.read_text_file(&path).await.as_deref() != Ok(baseline.as_str())
            {
                return Err(acpit_protocol::RpcError::new(
                    acpit_protocol::ErrorCode::Conflict,
                    "File changed on disk",
                ));
            }
            client
                .write_text_file(&path, &snapshot)
                .await
                .map(|()| snapshot)
        });
        cx.spawn(async move |this, cx| {
            let result = job
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r.map_err(|e| e.to_string()));
            let _ = this.update(cx, |app, cx| {
                let Some(doc) = app.files.iter_mut().find(|doc| doc.editor == editor) else {
                    return;
                };
                doc.saving = false;
                match result {
                    Ok(text) => {
                        doc.saved = text;
                        doc.conflict = None;
                        app.notify_user("Saved".into(), cx);
                    }
                    Err(e) => app.notify_user(format!("Save failed: {e}"), cx),
                }
                // A watcher notification may have raced our write. Recheck the final contents.
                app.reconcile(&[changed], cx);
            });
        })
        .detach();
    }

    pub(super) fn close_tab(&mut self, _: &CloseTab, window: &mut Window, cx: &mut Context<Self>) {
        self.close_at(self.active, window, cx);
    }

    pub(super) fn close_at(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index == 0 || self.confirming {
            return;
        }
        let doc = &self.files[index - 1];
        if doc.saving {
            self.notify_user("Save in progress".into(), cx);
        } else if doc.dirty(cx) {
            self.confirm_discard(Some(index), None, window, cx);
        } else {
            self.remove_tab(index, cx);
        }
    }

    fn remove_tab(&mut self, index: usize, cx: &mut Context<Self>) {
        self.files.remove(index - 1);
        self.tabs.remove(index);
        if self.active >= index {
            self.active -= 1;
        }
        self.focus_editor = true;
        cx.notify();
    }

    pub(super) fn confirm_discard(
        &mut self,
        index: Option<usize>,
        switch_to: Option<std::path::PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.confirming {
            return;
        }
        self.confirming = true;
        let detail = index.map_or("All edited files will lose their unsaved changes.", |i| {
            self.tabs[i].as_str()
        });
        let answer = window.prompt(
            PromptLevel::Warning,
            "Discard unsaved changes?",
            Some(detail),
            &["Cancel", "Discard"],
            cx,
        );
        cx.spawn(async move |this, cx| {
            let discard = matches!(answer.await, Ok(1));
            let _ = this.update(cx, |app, cx| {
                app.confirming = false;
                if discard {
                    if let Some(i) = index {
                        app.remove_tab(i, cx);
                    } else {
                        app.closing = switch_to.is_none();
                        app.transition(switch_to, cx);
                    }
                }
            });
        })
        .detach();
    }
}
