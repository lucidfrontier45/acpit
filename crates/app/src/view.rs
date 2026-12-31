// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

mod chat;
mod console;
mod git;
mod preview;
use crate::state::{AppState, prompt_text};
use crate::theme::{GAP, PAD, Palette, ROUND, font};
use rune::tok::type_;
use rune::{
    Color, Cx, El, FileDialogOptions, FileDialogResult, Icon, Spring, Tx, col, el, icon, row, text,
    text_input,
};
use rune_kit::{
    Button, ButtonVariant, Kit,
    shell::{PaneMotion, Sidebar, SplitView},
};
use std::borrow::Cow;
fn srgb(rgb: u32) -> Color {
    Color::srgb(rgb)
}

macro_rules! asset {
    ($name:literal) => {
        &Icon {
            name: $name,
            view: 24.,
            body: include_str!(concat!("../assets/", $name, ".svg")),
        }
    };
}
fn action(k: &Kit, key: &str, label: &str, f: impl Fn(&mut AppState, &mut Tx) + 'static) -> El {
    Button::new(label)
        .variant(ButtonVariant::Ghost)
        .on_press(f)
        .build(k)
        .key(key)
}
fn tool(
    key: &str,
    name: &str,
    image: &'static Icon,
    p: Palette,
    f: fn(&mut AppState, &mut Tx),
) -> El {
    row()
        .key(key)
        .label(name)
        .w(32.)
        .h(32.)
        .center()
        .radius(ROUND)
        .hover_fill(srgb(p.active))
        .child(icon(image, 17.).color(srgb(p.text)))
        .focusable(true)
        .on_press(f)
}
pub(crate) fn open_folder(_state: &mut AppState, tx: &mut Tx) {
    let options = FileDialogOptions {
        title: "Open folder".into(),
        confirm_label: Some("Open".into()),
        ..Default::default()
    };
    tx.open_folder(options, folder_picked);
}

fn folder_picked(state: &mut AppState, result: FileDialogResult, tx: &mut Tx) {
    match result {
        Ok(Some(root)) => state.request_switch(root, tx),
        Ok(None) => {}
        Err(error) => state.notify_at(format!("Folder dialog failed: {error}"), tx),
    }
}

fn sidebar(s: &AppState, k: &Kit, p: Palette) -> El {
    let head = row()
        .gap(4.)
        .child(action(k, "explorer", "Files", |s, _| s.git.visible = false))
        .child(action(k, "git", "Git", |s, _| s.git.visible = true));
    let bar = Sidebar::new().inset(4.).header(head).row_gap(0.);
    if s.git.visible {
        return git::panel(s, k, p, bar);
    }
    bar.label("Explorer")
        .row_height(28.)
        .virtual_rows(
            s.rows.len(),
            |s: &AppState, i| {
                let r = &s.rows[i];
                if r.state.is_ok() {
                    Cow::Borrowed(&r.path)
                } else {
                    Cow::Owned(format!(":{}", r.path))
                }
            },
            move |s: &AppState, i| {
                let r = &s.rows[i];
                let item = row()
                    .w_full()
                    .h(28.)
                    .center_y()
                    .gap(6.)
                    .px(6. + 14. * r.depth as f32)
                    .radius(ROUND);
                if r.state.is_err() {
                    return item.child(text(r.name.clone()).truncate().color(srgb(p.muted)));
                }
                let path = r.path.clone();
                let dir = r.directory;
                let glyph = if r.expanded {
                    asset!("folder-open")
                } else if dir {
                    asset!("folder")
                } else {
                    asset!("file")
                };
                item.key(format!("file:{path}"))
                    .label(r.name.clone())
                    .focusable(true)
                    .fill(srgb(if s.tabs.active_path() == Some(&path) {
                        p.active
                    } else {
                        p.background
                    }))
                    .hover_fill(srgb(p.active))
                    .child(icon(glyph, 15.).color(srgb(if dir { p.accent } else { p.muted })))
                    .child(
                        text(r.name.clone())
                            .font(type_::BODY)
                            .color(srgb(p.text))
                            .shrink()
                            .truncate(),
                    )
                    .on_press(move |s: &mut AppState, tx: &mut Tx| {
                        if dir {
                            s.toggle_dir(path.clone())
                        } else {
                            s.open_file(path.clone());
                            s.focus_editor(tx)
                        }
                    })
            },
        )
        .build(k)
}

fn tabs(s: &AppState, k: &Kit, p: Palette) -> El {
    row()
        .key("tabs")
        .scroll_x()
        .h(38.)
        .center_y()
        .children(s.tabs.tabs.iter().enumerate().map(|(i, path)| {
            let mut name = path.rsplit('/').next().unwrap_or(path).to_owned();
            if i > 0 {
                let doc = &s.files[i - 1];
                if doc.dirty() {
                    name.push_str(" •")
                }
                if doc.state.conflict.is_some() {
                    name.push_str(" !")
                }
                if doc.state.saving {
                    name.push_str(" …")
                }
            }
            row()
                .key(format!("tab-item:{i}:{path}"))
                .center_y()
                .radius(ROUND)
                .fill(srgb(if i == s.tabs.active {
                    p.active
                } else {
                    p.panel
                }))
                .child(action(k, &format!("tab:{i}"), &name, move |s, tx| {
                    s.dismiss_diff();
                    s.select_tab(i);
                    s.focus_editor(tx)
                }))
                .children((i > 0).then(|| {
                    action(k, &format!("close:{i}"), "×", move |s, tx| {
                        s.close_at(i, tx)
                    })
                    .label(format!("Close {path}"))
                }))
        }))
}
fn body(s: &AppState, k: &Kit, p: Palette) -> El {
    if s.git.visible && s.git.diff.is_some() {
        return git::diff(s, k, p);
    }
    let Some(i) = s.tabs.doc_index() else {
        return col()
            .key("welcome")
            .grow(1.)
            .w_full()
            .center()
            .gap(PAD)
            .child(text("acpit").font(font(30., false)).color(srgb(p.text)))
            .child(
                text(s.root().map_or_else(
                    || "Open a folder to start".into(),
                    |r| format!("Choose a file in {}", r.display()),
                ))
                .color(srgb(p.muted)),
            )
            .child(
                Button::new("Open folder…")
                    .on_press(open_folder)
                    .build(k)
                    .key("welcome-open-folder"),
            );
    };
    let path = s.tabs.tabs[i + 1].clone();
    let split = s.preview && crate::state::preview::markdown_file(&path);
    let editor = text_input(&s.files[i].buffer, font(s.font, s.mono))
        .key(format!("edit:{path}"))
        .label(path.clone())
        .w_full()
        .min_h(160.)
        .padding(PAD)
        .color(srgb(p.text))
        .return_inserts_newline(true)
        .on_input_change(|s: &mut AppState, tx| {
            if let Some(i) = s.tabs.doc_index() {
                if s.files[i].buffer.text.len() > acpit_protocol::MAX_TEXT_SIZE {
                    s.notify_at(
                        "File exceeds the UTF-8 save limit. Reduce its size before saving.".into(),
                        tx,
                    )
                }
                s.parse_preview(i)
            }
        })
        .on_edit_opt(move |s: &mut AppState| {
            let idx = s.tabs.find(&path)?;
            Some(&mut s.files[idx - 1].buffer)
        });
    let content = row()
        .key("document-panes")
        .grow(1.)
        .min_h(0.)
        .w_full()
        .child(
            col()
                .key("editor")
                .w(0.)
                .grow(1.)
                .h_full()
                .scroll(Default::default())
                .child(editor),
        )
        .children(split.then(|| preview::panel(s, i, p)));
    col()
        .key("document")
        .h(0.)
        .grow(1.)
        .w_full()
        .children(
            s.files[i]
                .state
                .conflict
                .as_ref()
                .map(|msg| text(msg.clone()).color(srgb(p.accent)).wrap()),
        )
        .child(content)
}
fn dialog(s: &AppState, k: &Kit, p: Palette) -> Option<El> {
    let card = col()
        .w(400.)
        .padding(20.)
        .gap(PAD)
        .radius(ROUND)
        .fill(srgb(p.panel))
        .border(1., srgb(p.border));
    let card =
        if let Some(prompt) = &s.prompt {
            let (title, detail, confirm) = prompt_text(prompt, &s.tabs);
            card.key("prompt")
                .child(text(title).color(srgb(p.text)).font(type_::TITLE))
                .child(text(detail).color(srgb(p.muted)).wrap())
                .child(
                    row()
                        .gap(GAP)
                        .child(el().grow(1.))
                        .child(
                            action(k, "prompt-cancel", "Cancel", |s, tx| {
                                s.answer_prompt(false, tx)
                            })
                            .autofocus(),
                        )
                        .child(
                            Button::new(confirm)
                                .variant(ButtonVariant::Danger)
                                .on_press(|s: &mut AppState, tx: &mut Tx| s.answer_prompt(true, tx))
                                .build(k)
                                .key("prompt-confirm"),
                        ),
                )
        } else if s.settings {
            card.key("settings-panel")
                .child(text("Settings").font(font(19., false)).color(srgb(p.text)))
                .child(
                    row().gap(GAP).children(
                        [
                            ("System", None),
                            ("Paper", Some(false)),
                            ("Ink", Some(true)),
                        ]
                        .into_iter()
                        .map(|(name, v)| {
                            action(k, name, name, move |s, _| s.dark = v)
                                .fill(srgb(if s.dark == v { p.active } else { p.panel }))
                        }),
                    ),
                )
                .child(
                    row()
                        .center_y()
                        .gap(GAP)
                        .child(text(format!("Editor   {} pt", s.font)).color(srgb(p.text)))
                        .child(action(k, "smaller", "−", |s, _| {
                            s.font = (s.font - 1.).max(10.)
                        }))
                        .child(action(k, "larger", "+", |s, _| {
                            s.font = (s.font + 1.).min(32.)
                        }))
                        .child(action(
                            k,
                            "font",
                            if s.mono { "Monospace" } else { "System font" },
                            |s, _| s.mono = !s.mono,
                        )),
                )
                .child(
                    row()
                        .center_y()
                        .gap(GAP)
                        .child(text("Sidebar").color(srgb(p.text)))
                        .child(action(k, "narrow", "−", |s, _| {
                            s.sidebar.set_width(s.sidebar.width() - 20.)
                        }))
                        .child(action(k, "wide", "+", |s, _| {
                            s.sidebar.set_width(s.sidebar.width() + 20.)
                        }))
                        .child(text("Terminal").color(srgb(p.text)))
                        .child(action(k, "shorter", "−", |s, _| {
                            s.height = (s.height - 20.).max(100.)
                        }))
                        .child(action(k, "taller", "+", |s, _| {
                            s.height = (s.height + 20.).min(s.panel_limit)
                        })),
                )
                .child(action(k, "done", "Done", |s, _| s.settings = false).autofocus())
        } else {
            return None;
        };
    Some(
        el().key("dialog")
            .absolute(0., 0.)
            .w_full()
            .h_full()
            .center()
            .fill(Color::srgba(0x00000055))
            .modal(false, |s: &mut AppState| {
                s.settings = false;
                s.prompt = None
            })
            .child(card),
    )
}
pub(crate) fn view(s: &AppState, cx: &mut Cx<AppState>) -> El {
    let dark = s.dark.unwrap_or(cx.system_dark());
    let p = Palette::system(dark);
    let k = &Kit::neutral(dark);
    let header = row()
        .key("toolbar")
        .h(44.)
        .px(PAD)
        .center_y()
        .gap(4.)
        .fill(srgb(p.panel))
        .child(tool(
            "sidebar-toggle",
            "Toggle sidebar",
            asset!("panel-left"),
            p,
            |s, _| s.sidebar.toggle(),
        ))
        .child(action(k, "open-folder", "Open folder…", open_folder))
        .child(action(k, "save", "Save", AppState::save))
        .child(el().grow(1.))
        .child(action(k, "preview-toggle", "Preview", |s, _| {
            s.preview = !s.preview
        }))
        .child(action(
            k,
            "terminal-toggle",
            "Terminal",
            AppState::toggle_panel,
        ))
        .child(action(k, "acp-toggle", "ACP", |s, _| s.chat.pane.toggle()))
        .child(tool(
            "settings",
            "Settings",
            asset!("settings"),
            p,
            |s, _| s.settings = true,
        ));
    let main = col()
        .key("main")
        .w_full()
        .h_full()
        .fill(srgb(p.surface))
        .child(tabs(s, k, p))
        .child(body(s, k, p))
        .on_layout(|s: &mut AppState, [_, _, _, height]| s.panel_limit = (height - 115.).max(100.))
        .children(s.panel.then(|| console::panel(s, k, p)));
    let workspace = SplitView::new(main)
        .hide_sidebar_toggle()
        .titlebar(false)
        .main_min_width(260.)
        .inspector(
            &s.chat.pane,
            |s: &mut AppState| &mut s.chat.pane,
            chat::panel(s, k, p),
        )
        .sidebar(
            &s.sidebar,
            |s: &mut AppState| &mut s.sidebar,
            sidebar(s, k, p),
        )
        .pane_motion(PaneMotion::new().spring(Spring::new(0.22, 0.)))
        .reduced_motion(cx.is_reduced_motion())
        .build(k);
    let status = row()
        .key("status")
        .h(30.)
        .center_y()
        .px(PAD)
        .gap(GAP)
        .child(
            text(s.notice.as_ref().map_or(&s.status, |n| &n.text).clone())
                .font(type_::LABEL)
                .truncate()
                .shrink()
                .color(srgb(p.muted)),
        )
        .children(
            s.notice
                .as_ref()
                .map(|_| action(k, "notice-dismiss", "×", |s, _| s.dismiss_notice())),
        )
        .child(el().grow(1.))
        .child(text("UTF-8").font(type_::LABEL).color(srgb(p.muted)));
    col()
        .key("window")
        .w_full()
        .h_full()
        .fill(srgb(p.background))
        .on_key_preview(crate::state::on_key)
        .child(header)
        .child(
            col()
                .key("workspace")
                .w_full()
                .h(0.)
                .grow(1.)
                .child(workspace),
        )
        .child(status)
        .children(dialog(s, k, p))
}
