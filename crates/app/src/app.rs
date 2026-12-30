// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

mod documents;
mod explorer;
pub(crate) mod git;

use crate::workspace::{self, Client, Connection};
use gpui::{App, Context, FocusHandle, KeyBinding, Task, Window, actions, div, prelude::*, px};
use std::{path::PathBuf, time::Duration};
use tokio::sync::broadcast::error::RecvError;

use crate::{
    icons::icon,
    theme::{self, Palette},
};

actions!(
    acpit,
    [
        ToggleSidebar,
        TogglePanel,
        NextTab,
        OpenFolder,
        Save,
        CloseTab,
        ToggleSettings,
        FocusEditor,
        NewShell
    ]
);

// Markion's platform-aware shortcuts require the registry loader, not KeyBinding::new.
fn binding(cx: &App, keys: &str, action: impl gpui::Action) -> KeyBinding {
    KeyBinding::load(keys, Box::new(action), None, false, None, cx)
        .expect("invalid application shortcut")
}

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        binding(cx, "secondary-shift-b", ToggleSidebar),
        binding(cx, "secondary-j", TogglePanel),
        binding(cx, "secondary-shift-o", OpenFolder),
        binding(cx, "secondary-s", Save),
        binding(cx, "secondary-w", CloseTab),
        binding(cx, "secondary-,", ToggleSettings),
        binding(cx, "secondary-1", FocusEditor),
        binding(cx, "secondary-shift-j", NewShell),
        KeyBinding::new("ctrl-tab", NextTab, None),
    ]);
}

pub(crate) fn remove_console<T>(consoles: &mut Vec<T>, active: usize, removed: usize) -> usize {
    consoles.remove(removed);
    if removed < active {
        active - 1
    } else {
        active.min(consoles.len().saturating_sub(1))
    }
}

pub struct Workspace {
    focus: FocusHandle,
    sidebar: bool,
    panel: bool,
    settings: bool,
    appearance: Option<gpui::WindowAppearance>,
    monospace: bool,
    sidebar_width: f32,
    panel_height: f32,
    consoles: Vec<gpui::Entity<crate::terminal::Console>>,
    console: usize,
    tabs: Vec<String>,
    files: Vec<documents::Document>,
    focus_editor: bool,
    confirming: bool,
    tree: explorer::Tree,
    git: git::GitPanel,
    active: usize,
    notice: Option<String>,
    dismiss: Option<Task<()>>,
    client: Option<Client>,
    watcher: Option<Task<()>>,
    status: String,
    busy: bool,
    closing: bool,
}

impl Workspace {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Self {
            focus,
            sidebar: true,
            panel: false,
            settings: false,
            appearance: None,
            monospace: false,
            sidebar_width: 246.,
            panel_height: 264.,
            consoles: Vec::new(),
            console: 0,
            tabs: vec!["Welcome".into()],
            files: Vec::new(),
            focus_editor: false,
            confirming: false,
            tree: explorer::Tree::default(),
            git: git::GitPanel::default(),
            active: 0,
            notice: None,
            dismiss: None,
            client: None,
            watcher: None,
            status: "Disconnected".into(),
            busy: false,
            closing: false,
        }
    }

    fn pick_folder(&mut self, _: &OpenFolder, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || self.closing || self.confirming {
            return;
        }
        let paths = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Open folder".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = paths.await;
            let _ = this.update_in(cx, |app, window, cx| match result {
                Ok(Ok(Some(mut paths))) => {
                    if let Some(root) = paths.pop() {
                        app.switch(root, window, cx);
                    }
                }
                Ok(Err(e)) => app.notify_user(e.to_string(), cx),
                _ => {}
            });
        })
        .detach();
    }

    pub fn switch(&mut self, root: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || self.closing || self.confirming {
            return;
        }
        if self.git.busy {
            self.notify_user("Git operation in progress".into(), cx);
            return;
        }
        if self.files.iter().any(|doc| doc.saving) {
            self.notify_user("Save in progress".into(), cx);
        } else if self.files.iter().any(|doc| doc.dirty(cx)) {
            self.confirm_discard(None, Some(root), window, cx);
        } else {
            self.transition(Some(root), cx);
        }
    }

    pub fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.git.busy {
            self.notify_user("Git operation in progress".into(), cx);
            return false;
        }
        if self.files.iter().any(|doc| doc.saving) {
            self.notify_user("Waiting for save. Close again when complete.".into(), cx);
            return false;
        }
        if self.files.iter().any(|doc| doc.dirty(cx)) {
            self.confirm_discard(None, None, window, cx);
            return false;
        }
        if !self.busy && self.client.is_none() {
            return true;
        }
        self.closing = true;
        if !self.busy {
            self.transition(None, cx);
        }
        false
    }

    fn transition(&mut self, root: Option<PathBuf>, cx: &mut Context<Self>) {
        self.busy = true;
        self.watcher = None;
        self.dismiss = None;
        self.notice = None;
        self.focus_editor = true;
        self.consoles.clear();
        self.console = 0;
        self.panel = false;
        self.tree = explorer::Tree::default();
        self.git = git::GitPanel::default();
        self.tabs.truncate(1);
        self.files.clear();
        self.active = 0;
        self.status = if self.closing {
            "Closing…"
        } else {
            "Opening…"
        }
        .into();
        let job = tokio::spawn(workspace::replace(self.client.take(), root));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = job.await.map_err(|e| e.to_string()).and_then(|r| r);
            let _ = this.update(cx, |app, cx| {
                app.busy = false;
                match result {
                    Ok(Some(connection)) => app.connected(connection, cx),
                    Ok(None) => {}
                    Err(e) => app.status = format!("Disconnected · {e}"),
                }
                if app.closing {
                    if app.client.is_some() {
                        app.transition(None, cx);
                    } else {
                        cx.quit();
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn connected(
        &mut self,
        Connection {
            root,
            client,
            mut changes,
        }: Connection,
        cx: &mut Context<Self>,
    ) {
        self.status = format!("Local · {}", root.display());
        self.client = Some(client);
        self.load_dir(".".into(), cx);
        self.refresh_git(cx);
        self.watcher = Some(cx.spawn(async move |this, cx| {
            loop {
                let change = changes.recv().await;
                let closed = matches!(change, Err(RecvError::Closed));
                if this
                    .update(cx, |app, cx| {
                        if closed {
                            app.status = "File watcher disconnected".into();
                        } else {
                            app.refresh_tree(cx);
                            app.refresh_git(cx);
                            let paths = change
                                .as_ref()
                                .map_or(&[][..], |event| event.paths.as_slice());
                            app.reconcile(paths, cx);
                        }
                        cx.notify();
                    })
                    .is_err()
                    || closed
                {
                    break;
                }
            }
        }));
    }

    fn notify_user(&mut self, message: String, cx: &mut Context<Self>) {
        self.notice = Some(message);
        self.dismiss = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(5)).await;
            let _ = this.update(cx, |this, cx| {
                this.notice = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn toggle_sidebar(&mut self, _: &ToggleSidebar, _: &mut Window, cx: &mut Context<Self>) {
        self.sidebar = !self.sidebar;
        cx.notify();
    }

    fn toggle_panel(&mut self, _: &TogglePanel, window: &mut Window, cx: &mut Context<Self>) {
        self.panel = !self.panel;
        if self.panel && self.consoles.is_empty() {
            self.new_console(window, cx);
        } else if self.panel {
            self.focus_console(window, cx);
        } else {
            self.focus_editor = true;
        }
        cx.notify();
    }

    fn focus_console(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(term) = self.consoles.get(self.console) {
            let focus = term.read(cx).focus.clone();
            window.focus(&focus, cx);
        }
    }

    fn new_console(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(client) = self.client.clone() else {
            self.notify_user("Open a workspace to start a shell".into(), cx);
            return;
        };
        self.console = self.consoles.len();
        self.consoles
            .push(cx.new(|cx| crate::terminal::Console::new(client, cx)));
        self.focus_console(window, cx);
        cx.notify();
    }

    fn next_tab(&mut self, _: &NextTab, _: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.len() < 2 {
            self.notify_user("No other tabs open".into(), cx);
            return;
        }
        self.active = (self.active + 1) % self.tabs.len();
        self.focus_editor = true;
        cx.notify();
    }

    fn tab_bar(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .h(px(38.))
            .bg(p.background)
            .border_b_1()
            .border_color(p.border)
            .children(self.tabs.iter().enumerate().map(|(i, title)| {
                div()
                    .id(("tab", i))
                    .flex()
                    .items_center()
                    .px_4()
                    .cursor_pointer()
                    .when(i == self.active, |tab| {
                        tab.bg(p.surface)
                            .text_color(p.accent)
                            .border_b_2()
                            .border_color(p.accent)
                    })
                    .child(title.clone())
                    .when(i > 0, |tab| {
                        let doc = &self.files[i - 1];
                        tab.gap_2().when(doc.dirty(cx), |tab| tab.child("●")).child(
                            div()
                                .id(("close", i))
                                .child(icon("x").text_color(p.muted))
                                .on_click(cx.listener(move |app, _, window, cx| {
                                    cx.stop_propagation();
                                    app.close_at(i, window, cx);
                                })),
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.active = i;
                        this.focus_editor = true;
                        cx.notify();
                    }))
            }))
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::system(self.appearance.unwrap_or_else(|| window.appearance()));
        if std::mem::take(&mut self.focus_editor) {
            if self.active == 0 {
                window.focus(&self.focus, cx);
            } else {
                let focus = self.files[self.active - 1].editor.read(cx).focus.clone();
                window.focus(&focus, cx);
            }
        }
        let icon = |name| icon(name).flex_none().text_color(p.muted);
        let row = || div().flex().items_center().gap_2();
        let button = |id: &'static str| {
            row()
                .id(id)
                .px_2()
                .py_1()
                .rounded_md()
                .cursor_pointer()
                .hover(move |style| style.bg(p.active).text_color(p.accent))
        };
        let sidebar = div()
            .flex()
            .flex_col()
            .w(px(self.sidebar_width))
            .flex_shrink_0()
            .bg(p.panel)
            .border_r_1()
            .border_color(p.border)
            .p_3()
            .child(
                row()
                    .child(icon("folder-open"))
                    .child(button("files").child("Explorer").on_click(cx.listener(
                        |app, _, _, cx| {
                            app.git.visible = false;
                            cx.notify();
                        },
                    )))
                    .child(
                        button("git")
                            .child(format!("Git ({})", self.git.entries.len()))
                            .on_click(cx.listener(|app, _, _, cx| {
                                if app.client.is_some() {
                                    app.git.visible = true;
                                    app.refresh_git(cx);
                                    cx.notify();
                                }
                            })),
                    ),
            )
            .child(button("choose-folder").child("Open folder…").on_click(
                cx.listener(|this, _, window, cx| this.pick_folder(&OpenFolder, window, cx)),
            ))
            .child(if self.git.visible {
                self.git_panel(p, cx)
            } else {
                self.file_tree(p, cx).into_any_element()
            });
        let mut preview = None;
        if self.active > 0
            && let Some(client) = self.client.clone()
        {
            let path = self.tabs[self.active].clone();
            if matches!(
                path.to_ascii_lowercase().rsplit('.').next(),
                Some("md" | "markdown")
            ) {
                let doc = &mut self.files[self.active - 1];
                let editor = doc.editor.clone();
                let source = editor.read(cx).text().to_string();
                doc.preview.update(path, &source, client, cx, move |app| {
                    app.files
                        .iter_mut()
                        .find(|doc| doc.editor == editor)
                        .map(|doc| &mut doc.preview)
                });
                preview = Some(doc.preview.render(p, &self.tabs[self.active]));
            }
        }
        let main = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .bg(p.surface)
            .child(self.tab_bar(p, cx))
            .when(self.active > 0, |view| {
                view.when_some(
                    self.files[self.active - 1].conflict.clone(),
                    |view, message| {
                        view.child(div().bg(p.active).text_color(p.accent).p_2().child(format!(
                            "{message} · Save to overwrite, or close and reopen to reload."
                        )))
                    },
                )
            })
            .when(self.active > 0, |view| {
                view.child(
                    div()
                        .flex()
                        .flex_1()
                        .min_h_0()
                        .child(
                            div()
                                .id("source")
                                .font_family(if self.monospace {
                                    "Consolas"
                                } else {
                                    theme::UI_FONT
                                })
                                .flex_1()
                                .min_w_0()
                                .min_h_0()
                                .p_4()
                                .child(self.files[self.active - 1].editor.clone()),
                        )
                        .children(preview),
                )
            })
            .when(self.active == 0, |view| {
                view.child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap_3()
                        .child(div().text_3xl().child("acpit"))
                        .child(div().text_color(p.muted).child("Workspace"))
                        .child(
                            button("open-folder")
                                .bg(p.active)
                                .text_color(p.accent)
                                .child(icon("folder-open"))
                                .child("Open folder…")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.pick_folder(&OpenFolder, window, cx)
                                })),
                        ),
                )
            })
            .children(self.diff_panel(p, cx))
            .when(self.panel, |view| {
                view.child(
                    div()
                        .h(px(self.panel_height))
                        .flex()
                        .flex_col()
                        .flex_shrink_0()
                        .border_t_1()
                        .border_color(p.border)
                        .bg(p.panel)
                        .child(
                            row()
                                .px_2()
                                .child("Terminal")
                                .children(self.consoles.iter().enumerate().map(|(i, _)| {
                                    row()
                                        .id(("console", i))
                                        .px_2()
                                        .cursor_pointer()
                                        .when(i == self.console, |e| e.bg(p.active))
                                        .child(format!("Shell {}", i + 1))
                                        .on_click(cx.listener(move |app, _, window, cx| {
                                            app.console = i;
                                            app.focus_console(window, cx);
                                            cx.notify();
                                        }))
                                        .child(div().id(("end", i)).child(icon("x")).on_click(
                                            cx.listener(move |app, _, window, cx| {
                                                cx.stop_propagation();
                                                app.console = remove_console(
                                                    &mut app.consoles,
                                                    app.console,
                                                    i,
                                                );
                                                app.focus_console(window, cx);
                                                if app.consoles.is_empty() {
                                                    app.focus_editor = true;
                                                }
                                                cx.notify();
                                            }),
                                        ))
                                }))
                                .child(button("new-console").child("+").on_click(
                                    cx.listener(|app, _, window, cx| app.new_console(window, cx)),
                                )),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_h_0()
                                .children(self.consoles.get(self.console).cloned()),
                        ),
                )
            });
        let status = row()
            .justify_between()
            .h(px(28.))
            .px_2()
            .bg(p.background)
            .text_sm()
            .text_color(p.muted)
            .border_t_1()
            .border_color(p.border)
            .child(
                row()
                    .child(button("toggle-sidebar").child(icon("panel-left")).on_click(
                        cx.listener(|this, _, window, cx| {
                            this.toggle_sidebar(&ToggleSidebar, window, cx)
                        }),
                    ))
                    .child(self.status.clone()),
            )
            .when_some(self.notice.clone(), |row, message| {
                row.child(
                    button("dismiss")
                        .text_color(p.accent)
                        .child(message)
                        .child(icon("x"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.dismiss = None;
                            this.notice = None;
                            cx.notify();
                        })),
                )
            })
            .child(
                row()
                    .child(
                        button("settings")
                            .child(icon("settings"))
                            .on_click(cx.listener(|app, _, _, cx| {
                                app.settings = !app.settings;
                                cx.notify();
                            })),
                    )
                    .child(
                        button("toggle-panel")
                            .child("Terminal")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.toggle_panel(&TogglePanel, window, cx)
                            })),
                    ),
            );
        div()
            .size_full()
            .flex()
            .flex_col()
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::pick_folder))
            .on_action(cx.listener(Self::save))
            .on_action(cx.listener(Self::close_tab))
            .on_action(cx.listener(Self::toggle_sidebar))
            .on_action(cx.listener(Self::toggle_panel))
            .on_action(cx.listener(Self::next_tab))
            .on_action(cx.listener(|app, _: &ToggleSettings, _, cx| {
                app.settings = !app.settings;
                cx.notify();
            }))
            .on_action(cx.listener(|app, _: &FocusEditor, _, cx| {
                app.focus_editor = true;
                cx.notify();
            }))
            .on_action(cx.listener(|app, _: &NewShell, window, cx| {
                app.panel = true;
                app.new_console(window, cx);
            }))
            .font_family(theme::UI_FONT)
            .text_size(px(theme::EDITOR_SIZE))
            .text_color(p.text)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .when(self.sidebar, |view| view.child(sidebar))
                    .child(main),
            )
            .when(self.settings, |root| {
                root.child(
                    row()
                        .bg(p.panel)
                        .px_3()
                        .py_1()
                        .child(
                            button("appearance")
                                .child(match self.appearance {
                                    None => "Theme: System",
                                    Some(gpui::WindowAppearance::Light) => "Theme: Paper",
                                    _ => "Theme: Ink",
                                })
                                .on_click(cx.listener(|app, _, _, cx| {
                                    app.appearance = match app.appearance {
                                        None => Some(gpui::WindowAppearance::Light),
                                        Some(gpui::WindowAppearance::Light) => {
                                            Some(gpui::WindowAppearance::Dark)
                                        }
                                        _ => None,
                                    };
                                    cx.notify();
                                })),
                        )
                        .child(
                            button("font")
                                .child(if self.monospace {
                                    "Editor: Consolas"
                                } else {
                                    "Editor: System"
                                })
                                .on_click(cx.listener(|app, _, _, cx| {
                                    app.monospace = !app.monospace;
                                    cx.notify();
                                })),
                        )
                        .child("Sidebar")
                        .children(
                            [(false, -32.), (false, 32.), (true, -36.), (true, 36.)]
                                .into_iter()
                                .enumerate()
                                .map(|(i, (panel, delta))| {
                                    row().when(i == 2, |r| r.child("Terminal")).child(
                                        div()
                                            .id(("size", i))
                                            .px_2()
                                            .bg(p.active)
                                            .rounded_md()
                                            .cursor_pointer()
                                            .child(if delta < 0. { "−" } else { "+" })
                                            .on_click(cx.listener(move |app, _, _, cx| {
                                                if panel {
                                                    app.panel_height = (app.panel_height + delta)
                                                        .clamp(120., 640.);
                                                } else {
                                                    app.sidebar_width = (app.sidebar_width + delta)
                                                        .clamp(214., 600.);
                                                }
                                                cx.notify();
                                            })),
                                    )
                                }),
                        ),
                )
            })
            .child(status)
    }
}
