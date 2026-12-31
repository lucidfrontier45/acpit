// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

use super::*;
use crate::model::terminal::{Line, cells_for};
use rune::{GridRow, grid};
use std::rc::Rc;

fn render(line: Line) -> Rc<GridRow> {
    let style = font(13., true);
    let mut row = GridRow::new("", vec![], style);
    let mut col = 0;
    for (range, cell) in line.styles {
        let width = if cell.wide { 2 } else { 1 };
        let ch = &line.text[range];
        if cell.bg != 0x121722 {
            row = row.fill(col, col + width, srgb(cell.bg))
        }
        if ch != " " {
            let mut glyph = style;
            if cell.bold {
                glyph.weight = 700.
            }
            row = row.cell(col, width, ch.to_owned(), glyph, srgb(cell.fg));
        }
        col += width;
    }
    Rc::new(row.reading_line(line.text))
}

pub(super) fn panel(s: &AppState, k: &Kit, p: Palette) -> El {
    let tabs = row()
        .h(36.)
        .w_full()
        .center_y()
        .child(action(k, "new-shell", "+", AppState::new_shell).label("New shell"))
        .child(
            row()
                .scroll_x()
                .grow(1.)
                .children(s.shells.iter().enumerate().map(|(i, shell)| {
                    let title = if shell.agent.is_some() {
                        format!("ACP {} · Output", i + 1)
                    } else {
                        format!("Shell {}  {}", i + 1, shell.exit.as_deref().unwrap_or(""))
                    };
                    row()
                        .key(format!("shell-item:{}", shell.id))
                        .center_y()
                        .fill(srgb(if i == s.active_shell {
                            p.active
                        } else {
                            p.panel
                        }))
                        .child(action(k, &format!("shell:{i}"), &title, move |s, tx| {
                            s.active_shell = i;
                            s.focus_terminal(tx)
                        }))
                        .child(
                            action(k, &format!("shell-close:{i}"), "×", move |s, tx| {
                                s.close_shell(i, tx)
                            })
                            .label("Close shell"),
                        )
                })),
        );
    let screen = el()
        .key("terminal")
        .label("Terminal")
        .focusable(true)
        .w_full()
        .h(0.)
        .grow(1.)
        .clip_x()
        .clip_y()
        .fill(srgb(0x121722))
        .on_press(AppState::focus_terminal)
        .on_key(AppState::shell_key)
        .on_paste(|s: &mut AppState, value, _| {
            if let Some(shell) = s.shells.get(s.active_shell) {
                s.paste_shell(shell.id, value)
            }
        })
        .on_wheel(|s: &mut AppState, e, _| {
            if let Some(shell) = s.shells.get_mut(s.active_shell) {
                shell.scroll(e.dy);
                return true;
            }
            false
        })
        .on_layout(|s: &mut AppState, [_, _, w, h]| {
            let size = cells_for(w, h);
            for shell in &mut s.shells {
                if shell.grid().size != size && shell.grid_mut().resize(size) {
                    shell.grid().resize_pty(size)
                }
            }
        })
        .children(
            s.shells
                .get(s.active_shell)
                .map(|shell| grid(shell.grid().size.0, 7.7, 18., shell.rows(render))),
        );
    col()
        .key("terminal-panel")
        .w_full()
        .h(s.height)
        .max_h(s.panel_limit)
        .fill(srgb(p.panel))
        .child(
            el().key("panel-resize")
                .h(5.)
                .w_full()
                .fill(srgb(p.border))
                .hover_fill(srgb(p.accent))
                .on_drag(|s: &mut AppState, d, tx| {
                    if d.phase == rune::Phase::Down {
                        d.data = s.height.min(s.panel_limit)
                    }
                    s.height = (d.data - d.dy).clamp(100., s.panel_limit);
                    tx.instant()
                }),
        )
        .child(tabs)
        .child(screen)
}
