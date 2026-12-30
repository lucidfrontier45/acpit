// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

use super::{Palette, Workspace};
use crate::editor::Editor;
use acpit_protocol::GitFileStatus;
use gpui::{prelude::*, *};
use std::time::Duration;

#[derive(Default)]
pub(super) struct GitPanel {
    pub visible: bool,
    pub busy: bool,
    pub entries: Vec<GitFileStatus>,
    error: Option<String>,
    status: Option<Task<()>>,
    diff_job: Option<Task<()>>,
    diff: Option<String>,
    message: Option<Entity<Editor>>,
}

pub(crate) fn index_paths(path: &str, original: Option<&str>, code: char) -> Vec<String> {
    let mut paths = vec![path.to_owned()];
    if code == 'R'
        && let Some(old) = original
    {
        paths.push(old.to_owned());
    }
    paths
}

enum Operation {
    Stage(Vec<String>),
    Unstage(Vec<String>),
    Commit(String),
}

impl Workspace {
    pub(super) fn refresh_git(&mut self, cx: &mut Context<Self>) {
        let Some(client) = self.client.clone() else {
            return;
        };
        self.git.status = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(250))
                .await;
            let status = tokio::spawn(async move { client.git_status().await })
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r.map_err(|e| e.to_string()));
            let _ = this.update(cx, |app, cx| {
                match status {
                    Ok(entries) => {
                        app.git.entries = entries;
                        app.git.error = None;
                    }
                    Err(e) => {
                        app.git.entries.clear();
                        app.git.error = Some(if e.contains("not a git repository") {
                            "Not a Git repository".into()
                        } else {
                            e
                        });
                    }
                }
                cx.notify();
            });
        }));
    }

    fn git_operation(&mut self, op: Operation, cx: &mut Context<Self>) {
        if self.git.busy {
            return;
        }
        let Some(client) = self.client.clone() else {
            return;
        };
        self.git.busy = true;
        let submitted = match &op {
            Operation::Commit(message) => Some(message.clone()),
            _ => None,
        };
        let job = tokio::spawn(async move {
            match op {
                Operation::Stage(paths) => client.git_stage(paths).await,
                Operation::Unstage(paths) => client.git_unstage(paths).await,
                Operation::Commit(msg) => client.git_commit(msg.trim()).await,
            }
        });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = job
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r.map_err(|e| e.to_string()));
            let _ = this.update(cx, |app, cx| {
                app.git.busy = false;
                app.git.diff_job = None;
                app.git.diff = None;
                match result {
                    Ok(()) if submitted.is_some() => {
                        if app.git.message.as_ref().map(|e| e.read(cx).text())
                            == submitted.as_deref()
                        {
                            app.git.message = None;
                        }
                        app.notify_user("Committed".into(), cx);
                    }
                    Ok(()) => {}
                    Err(e) => app.git.diff = Some(e),
                }
                app.refresh_git(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn show_diff(&mut self, path: String, staged: bool, untracked: bool, cx: &mut Context<Self>) {
        let Some(client) = self.client.clone() else {
            return;
        };
        let job = tokio::spawn(async move {
            if untracked {
                client
                    .read_text_file(&path)
                    .await
                    .map(|s| format!("New file: {path}\n{s}"))
            } else {
                client.git_diff(Some(&path), staged).await
            }
        });
        self.git.diff_job = Some(cx.spawn(async move |this, cx| {
            let result = job
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r.map_err(|e| e.to_string()));
            let _ = this.update(cx, |app, cx| {
                app.git.diff = Some(result.unwrap_or_else(|e| e));
                cx.notify();
            });
        }));
    }

    pub(super) fn git_panel(&mut self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        if let Some(e) = &self.git.error {
            return div().p_2().child(e.clone()).into_any_element();
        }
        let editor = self
            .git
            .message
            .get_or_insert_with(|| cx.new(|cx| Editor::new("", false, false, cx)))
            .clone();
        let mut panel = div()
            .id("changes")
            .flex_1()
            .overflow_y_scroll()
            .child(div().text_color(p.muted).child("Commit message"))
            .child(
                div()
                    .my_1()
                    .border_1()
                    .border_color(p.border)
                    .p_1()
                    .h(px(48.))
                    .child(editor.clone()),
            )
            .child(
                div()
                    .id("commit")
                    .cursor_pointer()
                    .p_1()
                    .rounded_md()
                    .bg(p.active)
                    .text_color(p.accent)
                    .child(if self.git.busy {
                        "Working…"
                    } else {
                        "Commit staged"
                    })
                    .on_click(cx.listener(move |app, _, _, cx| {
                        let msg = editor.read(cx).text().to_owned();
                        if msg.trim().is_empty() {
                            app.notify_user("Enter a commit message".into(), cx);
                        } else {
                            app.git_operation(Operation::Commit(msg), cx);
                        }
                    })),
            );
        for staged in [true, false] {
            panel = panel.child(div().mt_3().text_color(p.muted).child(if staged {
                "Staged"
            } else {
                "Changes"
            }));
            for (i, file) in self.git.entries.iter().enumerate() {
                let code = if staged { file.index } else { file.worktree };
                if code == ' ' || staged && code == '?' {
                    continue;
                }
                let path = file.path.clone();
                let paths = index_paths(&path, file.original_path.as_deref(), code);
                let id = 2 * i + usize::from(staged);
                panel = panel.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .py_1()
                        .child(
                            div()
                                .id(("diff", id))
                                .flex_1()
                                .truncate()
                                .cursor_pointer()
                                .hover(move |s| s.text_color(p.accent))
                                .child(format!("{code} {path}"))
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    app.show_diff(path.clone(), staged, code == '?', cx);
                                })),
                        )
                        .child(
                            div()
                                .id(("index", id))
                                .cursor_pointer()
                                .text_color(p.accent)
                                .child(if staged { "Unstage" } else { "Stage" })
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    app.git_operation(
                                        if staged {
                                            Operation::Unstage(paths.clone())
                                        } else {
                                            Operation::Stage(paths.clone())
                                        },
                                        cx,
                                    );
                                })),
                        ),
                );
            }
        }
        panel.into_any_element()
    }

    pub(super) fn diff_panel(&self, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.git.visible {
            return None;
        }
        let diff = self.git.diff.as_ref()?;
        Some(
            div()
                .h(px(280.))
                .border_t_1()
                .border_color(p.border)
                .flex()
                .flex_col()
                .child(
                    div()
                        .id("close-diff")
                        .p_2()
                        .cursor_pointer()
                        .text_color(p.accent)
                        .child("Diff  ×")
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.git.diff = None;
                            cx.notify();
                        })),
                )
                .child(
                    div()
                        .id("diff")
                        .flex_1()
                        .overflow_y_scroll()
                        .px_3()
                        .font_family("Consolas")
                        .child(diff.clone()),
                )
                .into_any_element(),
        )
    }
}
