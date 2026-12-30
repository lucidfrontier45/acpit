// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

use super::{Palette, Workspace, icon};
use acpit_protocol::FileEntry;
use gpui::{AnyElement, Context, Task, div, prelude::*, px};
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct Tree {
    // Presence means expanded. Dropping a task cancels its UI continuation.
    directories: HashMap<String, Directory>,
    opening: Option<Task<()>>,
}

#[derive(Default)]
struct Directory {
    entries: Option<Result<Vec<FileEntry>, String>>,
    loading: Option<Task<()>>,
    invalidated: bool,
}

impl Workspace {
    pub(super) fn load_dir(&mut self, path: String, cx: &mut Context<Self>) {
        let Some(client) = self.client.clone() else {
            return;
        };
        let dir = self.tree.directories.entry(path.clone()).or_default();
        if dir.loading.is_some() {
            dir.invalidated = true;
            return;
        }
        let key = path.clone();
        let job = tokio::spawn(async move { client.list_dir(&key).await });
        dir.loading = Some(cx.spawn(async move |this, cx| {
            let entries = job
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r.map_err(|e| e.to_string()));
            let _ = this.update(cx, |app, cx| {
                if let Some(dir) = app.tree.directories.get_mut(&path) {
                    dir.entries = Some(entries);
                    dir.loading = None;
                    if std::mem::take(&mut dir.invalidated) {
                        app.load_dir(path, cx);
                    }
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    pub(super) fn refresh_tree(&mut self, cx: &mut Context<Self>) {
        for path in self.tree.directories.keys().cloned().collect::<Vec<_>>() {
            self.load_dir(path, cx);
        }
    }

    fn toggle_dir(&mut self, path: String, cx: &mut Context<Self>) {
        if self.tree.directories.contains_key(&path) {
            let prefix = format!("{path}/");
            self.tree
                .directories
                .retain(|key, _| key != &path && !key.starts_with(&prefix));
            cx.notify();
        } else {
            self.load_dir(path, cx);
        }
    }

    fn open_file(&mut self, path: String, cx: &mut Context<Self>) {
        self.tree.opening = None;
        if let Some(i) = self
            .tabs
            .iter()
            .enumerate()
            .skip(1)
            .find_map(|(i, tab)| (tab == &path).then_some(i))
        {
            self.active = i;
            self.focus_editor = true;
            cx.notify();
            return;
        }
        let Some(client) = self.client.clone() else {
            return;
        };
        let key = path.clone();
        let job = tokio::spawn(async move { client.read_text_file(&key).await });
        self.tree.opening = Some(cx.spawn(async move |this, cx| {
            let result = job
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r.map_err(|e| e.to_string()));
            let _ = this.update(cx, |app, cx| match result {
                Ok(text) => {
                    app.active = app.tabs.len();
                    app.tabs.push(path);
                    app.files.push(super::documents::Document::new(text, cx));
                    app.focus_editor = true;
                    cx.notify();
                }
                Err(e) => app.notify_user(e, cx),
            });
        }));
    }

    pub(super) fn file_tree(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let mut rows = Vec::new();
        self.rows(".", 0, p, cx, &mut rows);
        div()
            .id("tree")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .children(rows)
    }

    fn rows(
        &self,
        dir: &str,
        depth: usize,
        p: Palette,
        cx: &mut Context<Self>,
        out: &mut Vec<AnyElement>,
    ) {
        let Some(node) = self.tree.directories.get(dir) else {
            return;
        };
        let row = || div().pl(px(depth as f32 * 14.)).py_1().text_color(p.muted);
        let entries = match &node.entries {
            Some(Ok(items)) if !items.is_empty() => items,
            other => {
                let message = match other {
                    None => "Loading…",
                    Some(Ok(_)) => "Empty folder",
                    Some(Err(e)) => e,
                };
                out.push(row().child(message.to_string()).into_any_element());
                return;
            }
        };
        for entry in entries {
            let expanded = self.tree.directories.contains_key(&entry.path);
            let directory = entry.is_dir && !entry.is_symlink;
            let glyph = match (directory, expanded) {
                (true, true) => "chevron-down",
                (true, false) => "chevron-right",
                _ => "file",
            };
            let path = entry.path.clone();
            let selected = self.active != 0 && self.tabs[self.active] == path;
            out.push(
                row()
                    .id(("entry", out.len()))
                    .flex()
                    .items_center()
                    .gap_1()
                    .cursor_pointer()
                    .text_color(p.text)
                    .rounded_md()
                    .hover(move |style| style.bg(p.active))
                    .when(selected, |el| el.bg(p.active).text_color(p.accent))
                    .child(icon(glyph).flex_none().text_color(p.muted))
                    .child(div().truncate().child(entry.name.clone()))
                    .when_some(
                        self.git.entries.iter().find(|s| s.path == entry.path),
                        |row, s| {
                            row.child(
                                div()
                                    .text_color(p.accent)
                                    .child(format!("{}{}", s.index, s.worktree)),
                            )
                        },
                    )
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if directory {
                            app.toggle_dir(path.clone(), cx);
                        } else {
                            app.open_file(path.clone(), cx);
                        }
                    }))
                    .into_any_element(),
            );
            if expanded && directory {
                self.rows(&entry.path, depth + 1, p, cx, out);
            }
        }
    }
}
