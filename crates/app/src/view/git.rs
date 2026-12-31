// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

use super::*;
use crate::model::git::{GitState, Operation, index_paths};
use rune_kit::diff::DiffView;

pub(super) fn panel(s: &AppState, k: &Kit, p: Palette, bar: Sidebar) -> El {
    let mut bar = bar.label("Source control").row_gap(4.);
    if let Some(err) = &s.git.error {
        return bar
            .child(text(err.clone()).color(srgb(p.muted)).wrap())
            .build(k);
    }
    let staged = GitState::staged(&s.git.entries);
    let disabled = s.git.busy || staged.is_empty() || s.git_message.text.trim().is_empty();
    bar = bar
        .child(
            text_input(&s.git_message, type_::BODY)
                .key("message")
                .label("Commit message")
                .placeholder("Commit message", srgb(p.muted))
                .w_full()
                .padding(GAP)
                .fill(srgb(p.surface))
                .color(srgb(p.text))
                .radius(ROUND)
                .border(1., srgb(p.border))
                .on_edit(|s: &mut AppState| &mut s.git_message),
        )
        .child(
            Button::new(if s.git.busy {
                "Working…"
            } else {
                "Commit staged"
            })
            .disabled(disabled)
            .on_press(|s: &mut AppState, tx: &mut Tx| {
                s.git_operation(Operation::Commit(s.git_message.text.clone()), tx)
            })
            .build(k)
            .key("commit"),
        );
    for (indexed, files) in [(true, staged), (false, GitState::changes(&s.git.entries))] {
        let title = if indexed { "Staged" } else { "Changes" };
        bar = bar.child(
            text(format!("{title}  {}", files.len()))
                .font(type_::TITLE)
                .color(srgb(p.muted))
                .py(GAP),
        );
        for file in files {
            let path = file.path.clone();
            let code = if indexed { file.index } else { file.worktree };
            let paths = index_paths(&path, file.original_path.as_deref(), code);
            let verb = if indexed { "Unstage" } else { "Stage" };
            bar = bar.child(
                row()
                    .center_y()
                    .w_full()
                    .child(
                        text(format!("{code}  {path}"))
                            .font(type_::BODY)
                            .color(srgb(p.text))
                            .truncate()
                            .w(0.)
                            .grow(1.)
                            .key(format!("diff:{title}:{path}"))
                            .focusable(true)
                            .on_press(move |s: &mut AppState| {
                                s.show_diff(path.clone(), indexed, code == '?')
                            }),
                    )
                    .child(action(
                        k,
                        &format!("{verb}:{}", file.path),
                        verb,
                        move |s, tx| {
                            s.git_operation(
                                if indexed {
                                    Operation::Unstage(paths.clone())
                                } else {
                                    Operation::Stage(paths.clone())
                                },
                                tx,
                            )
                        },
                    )),
            );
        }
    }
    bar.build(k)
}
pub(super) fn diff(s: &AppState, k: &Kit, p: Palette) -> El {
    let body = if s.diff.files().is_empty() {
        col()
            .grow(1.)
            .scroll(Default::default())
            .padding(PAD)
            .child(
                text(s.git.diff.clone().unwrap_or_default())
                    .font(font(13., true))
                    .color(srgb(p.text))
                    .wrap(),
            )
    } else {
        DiffView::new(|s: &AppState| &s.diff, |s: &mut AppState| &mut s.diff).build(s, k)
    };
    col()
        .key("git-diff")
        .h(0.)
        .grow(1.)
        .w_full()
        .child(action(k, "diff-close", "Close diff", |s, _| {
            s.dismiss_diff()
        }))
        .child(body)
}
