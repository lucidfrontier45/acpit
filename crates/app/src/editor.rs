// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! Multiline source editor adapted from Markion v0.8.3's standalone input
//! and UTF-8 field state (src/app/ai_input.rs and src/app/mod.rs).
//! Copyright (c) 2026 Willmove — see assets/LICENSE.markion.

use gpui::{prelude::*, *};
use std::{ops::Range, rc::Rc};
use unicode_segmentation::UnicodeSegmentation;

#[cfg(test)]
#[path = "tests/editor.rs"]
mod tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CaretMove {
    Left,
    Right,
    Home,
    End,
    SelectLeft,
    SelectRight,
    SelectAll,
}

/// UTF-8-safe state for an editable document.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Buffer {
    buffer: String,
    cursor: usize,
    anchor: usize,
    marked_range: Option<Range<usize>>,
}

impl Buffer {
    fn new(buffer: impl Into<String>) -> Self {
        let buffer = buffer.into();
        Self {
            buffer,
            cursor: 0,
            anchor: 0,
            marked_range: None,
        }
    }

    fn selection(&self) -> Range<usize> {
        self.anchor.min(self.cursor)..self.anchor.max(self.cursor)
    }

    fn clamp_to_boundaries(&mut self) {
        self.cursor = clamp_boundary(&self.buffer, self.cursor);
        self.anchor = clamp_boundary(&self.buffer, self.anchor);
        self.marked_range = self.marked_range.take().map(|range| {
            clamp_boundary(&self.buffer, range.start)..clamp_boundary(&self.buffer, range.end)
        });
    }

    fn move_caret(&mut self, movement: CaretMove) {
        self.clamp_to_boundaries();
        let selection = self.selection();
        match movement {
            CaretMove::Left => {
                self.cursor = if selection.is_empty() {
                    previous_boundary(&self.buffer, self.cursor)
                } else {
                    selection.start
                };
                self.anchor = self.cursor;
            }
            CaretMove::Right => {
                self.cursor = if selection.is_empty() {
                    next_boundary(&self.buffer, self.cursor)
                } else {
                    selection.end
                };
                self.anchor = self.cursor;
            }
            CaretMove::Home => {
                self.cursor = 0;
                self.anchor = 0;
            }
            CaretMove::End => {
                self.cursor = self.buffer.len();
                self.anchor = self.cursor;
            }
            CaretMove::SelectLeft => {
                self.cursor = previous_boundary(&self.buffer, self.cursor);
            }
            CaretMove::SelectRight => {
                self.cursor = next_boundary(&self.buffer, self.cursor);
            }
            CaretMove::SelectAll => {
                self.anchor = 0;
                self.cursor = self.buffer.len();
            }
        }
        self.marked_range = None;
    }

    fn backspace(&mut self) -> bool {
        self.clamp_to_boundaries();
        let had_marked = self.marked_range.is_some();
        let selection = self
            .marked_range
            .clone()
            .unwrap_or_else(|| self.selection());
        let range = if selection.is_empty() {
            previous_boundary(&self.buffer, self.cursor)..self.cursor
        } else {
            selection
        };
        let changed = had_marked || !range.is_empty();
        self.buffer.replace_range(range.clone(), "");
        self.cursor = range.start;
        self.anchor = self.cursor;
        self.marked_range = None;
        changed
    }

    fn delete_forward(&mut self) -> bool {
        self.clamp_to_boundaries();
        let had_marked = self.marked_range.is_some();
        let selection = self
            .marked_range
            .clone()
            .unwrap_or_else(|| self.selection());
        let range = if selection.is_empty() {
            self.cursor..next_boundary(&self.buffer, self.cursor)
        } else {
            selection
        };
        let changed = had_marked || !range.is_empty();
        self.buffer.replace_range(range.clone(), "");
        self.cursor = range.start;
        self.anchor = self.cursor;
        self.marked_range = None;
        changed
    }

    fn selected_text(&self) -> Option<&str> {
        let range = self.selection();
        (!range.is_empty()).then(|| &self.buffer[range])
    }

    fn byte_to_utf16(&self, byte: usize) -> usize {
        self.buffer[..clamp_boundary(&self.buffer, byte)]
            .encode_utf16()
            .count()
    }

    fn utf16_to_byte(&self, utf16: usize) -> usize {
        let mut units = 0;
        for (byte, ch) in self.buffer.char_indices() {
            if units >= utf16 {
                return byte;
            }
            let next = units + ch.len_utf16();
            if next > utf16 {
                return byte;
            }
            units = next;
        }
        self.buffer.len()
    }

    fn range_from_utf16(&self, range: Range<usize>) -> Range<usize> {
        self.utf16_to_byte(range.start)..self.utf16_to_byte(range.end)
    }
}

fn clamp_boundary(text: &str, offset: usize) -> usize {
    let mut offset = offset.min(text.len());
    while offset > 0 && !text.is_char_boundary(offset) {
        offset -= 1;
    }
    offset
}
fn previous_boundary(text: &str, offset: usize) -> usize {
    let offset = clamp_boundary(text, offset);
    text[..offset]
        .grapheme_indices(true)
        .next_back()
        .map_or(0, |(index, _)| index)
}

fn next_boundary(text: &str, offset: usize) -> usize {
    let offset = clamp_boundary(text, offset);
    text[offset..]
        .grapheme_indices(true)
        .nth(1)
        .map_or(text.len(), |(index, _)| offset + index)
}

actions!(
    editor,
    [
        InputBackspace,
        InputDelete,
        InputLeft,
        InputRight,
        InputSelectLeft,
        InputSelectRight,
        InputSelectAll,
        InputHome,
        InputEnd,
        InputUp,
        InputDown,
        InputPaste,
        InputCopy,
        InputCut,
        InputUndo,
        InputRedo,
        InputEnter,
        InputNewline
    ]
);
pub(super) struct OverBudget;
fn is_text_key(event: &KeyDownEvent) -> bool {
    let modifiers = event.keystroke.modifiers;
    event.prefer_character_input
        || (!(modifiers.control || modifiers.alt || modifiers.platform || modifiers.function)
            && (event.keystroke.key_char.is_some() || event.keystroke.key == "space"))
}
pub(super) struct Editor {
    pub focus: FocusHandle,
    field: Buffer,
    pub multiline: bool,
    pub masked: bool,
    pub max_bytes: usize,
    undo: Vec<Buffer>,
    redo: Vec<Buffer>,
    composition: Option<Buffer>,
    lines: Vec<(usize, ShapedLine)>,
    layout_key: Option<(String, Pixels, TextRun)>,
    reveal_caret: bool,
    bounds: Option<Bounds<Pixels>>,
    selecting: bool,
    scroll: ScrollHandle,
}
impl EventEmitter<OverBudget> for Editor {}
impl Focusable for Editor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl Editor {
    pub fn new(
        text: impl Into<String>,
        multiline: bool,
        masked: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            focus: cx.focus_handle(),
            field: Buffer::new(text),
            multiline,
            masked,
            max_bytes: acpit_protocol::MAX_TEXT_SIZE,
            undo: Vec::new(),
            redo: Vec::new(),
            composition: None,
            lines: Vec::new(),
            layout_key: None,
            reveal_caret: true,
            bounds: None,
            selecting: false,
            scroll: ScrollHandle::new(),
        }
    }
    pub fn text(&self) -> &str {
        &self.field.buffer
    }
    pub fn reload(&mut self, text: String, cx: &mut Context<Self>) {
        let cursor = clamp_boundary(&text, self.field.cursor);
        self.field = Buffer::new(text);
        self.field.cursor = cursor;
        self.field.anchor = cursor;
        self.undo.clear();
        self.redo.clear();
        self.composition = None;
        self.layout_key = None;
        self.reveal_caret = true;
        cx.notify();
    }
    fn checkpoint(&mut self) {
        self.reveal_caret = true;
        self.remember(self.field.clone());
    }

    fn remember(&mut self, previous: Buffer) {
        const LIMIT: usize = 32 * 1024 * 1024;
        let mut bytes =
            self.undo.iter().map(|b| b.buffer.len()).sum::<usize>() + previous.buffer.len();
        while !self.undo.is_empty() && (bytes > LIMIT || self.undo.len() >= 100) {
            bytes -= self.undo.remove(0).buffer.len();
        }
        self.undo.push(previous);
        self.redo.clear();
    }
    pub(super) fn replace(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        marked: bool,
        selection: Option<Range<usize>>,
        cx: &mut Context<Self>,
    ) {
        let range = range
            .map(|r| self.field.range_from_utf16(r))
            .or_else(|| self.field.marked_range.clone())
            .unwrap_or_else(|| self.field.selection());
        let text = if self.multiline {
            text.to_owned()
        } else {
            text.replace(['\r', '\n'], " ")
        };
        if self.field.buffer.len() - range.len() + text.len() > self.max_bytes {
            cx.emit(OverBudget);
            return;
        }
        if marked {
            if self.composition.is_none() {
                self.composition = Some(self.field.clone());
            }
        } else if let Some(original) = self.composition.take() {
            self.remember(original);
        } else {
            self.checkpoint();
        }
        self.field.buffer.replace_range(range.clone(), &text);
        let end = range.start + text.len();
        self.field.cursor = end;
        self.field.anchor = end;
        self.field.marked_range = marked.then_some(range.start..end);
        if let Some(selected) = selection {
            let temporary = Buffer::new(text);
            let selected = temporary.range_from_utf16(selected);
            self.field.anchor = range.start + selected.start;
            self.field.cursor = range.start + selected.end;
        }
        self.reveal_caret = true;
        cx.notify();
    }
    fn vertical(&mut self, delta: isize) {
        if !self.lines.is_empty()
            && self
                .layout_key
                .as_ref()
                .is_some_and(|k| k.0 == self.field.buffer)
        {
            let row = self.caret_row();
            let next = (row as isize + delta).clamp(0, self.lines.len() as isize - 1) as usize;
            let (start, line) = &self.lines[row];
            let x = line.x_for_index(self.field.cursor.saturating_sub(*start).min(line.len()));
            let (start, line) = &self.lines[next];
            self.field.cursor =
                clamp_boundary(&self.field.buffer, *start + line.closest_index_for_x(x));
            self.field.anchor = self.field.cursor;
            self.reveal_caret = true;
            return;
        }
        let cursor = self.field.cursor;
        let start = self.field.buffer[..cursor].rfind('\n').map_or(0, |i| i + 1);
        let column = self.field.buffer[start..cursor].chars().count();
        let next = if delta < 0 {
            if start == 0 {
                return;
            }
            let end = start - 1;
            self.field.buffer[..end].rfind('\n').map_or(0, |i| i + 1)
        } else {
            let Some(end) = self.field.buffer[cursor..].find('\n') else {
                return;
            };
            cursor + end + 1
        };
        let rest = self.field.buffer[next..].split('\n').next().unwrap_or("");
        let offset = rest
            .char_indices()
            .nth(column)
            .map_or(rest.len(), |(i, _)| i);
        self.field.cursor = next + offset;
        self.field.anchor = self.field.cursor;
        self.reveal_caret = true;
    }
    fn caret_row(&self) -> usize {
        self.lines
            .iter()
            .rposition(|(start, _)| *start <= self.field.cursor)
            .unwrap_or(0)
    }
    fn shape_rows(&mut self, width: Pixels, window: &Window) {
        let style = window.text_style();
        let run = TextRun {
            len: self.field.buffer.len(),
            font: style.font(),
            color: style.color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let key = (self.field.buffer.clone(), width, run.clone());
        if self.layout_key.as_ref() == Some(&key) {
            return;
        }
        self.lines.clear();
        let mut offset = 0;
        for text in self.field.buffer.split('\n') {
            let first_row = self.lines.len();
            if self.multiline && !text.is_empty() {
                if let Ok(wrapped) = window.text_system().shape_text(
                    text.to_owned().into(),
                    px(crate::theme::EDITOR_SIZE),
                    &[TextRun {
                        len: text.len(),
                        ..run.clone()
                    }],
                    Some(width.max(px(1.))),
                    None,
                ) {
                    for line in wrapped {
                        let mut starts = vec![0];
                        starts.extend(
                            line.wrap_boundaries
                                .iter()
                                .map(|b| line.runs()[b.run_ix].glyphs[b.glyph_ix].index),
                        );
                        starts.push(text.len());
                        for range in starts.windows(2) {
                            let segment = &text[range[0]..range[1]];
                            self.lines.push((
                                offset + range[0],
                                window.text_system().shape_line(
                                    segment.to_owned().into(),
                                    px(crate::theme::EDITOR_SIZE),
                                    &[TextRun {
                                        len: segment.len(),
                                        ..run.clone()
                                    }],
                                    None,
                                ),
                            ));
                        }
                    }
                }
            } else {
                let display: String = if self.masked {
                    "*".repeat(text.len())
                } else {
                    text.into()
                };
                let len = display.len();
                self.lines.push((
                    offset,
                    window.text_system().shape_line(
                        display.into(),
                        px(crate::theme::EDITOR_SIZE),
                        &[TextRun { len, ..run.clone() }],
                        None,
                    ),
                ));
            }
            if self.lines.len() == first_row {
                self.lines.push((
                    offset,
                    window.text_system().shape_line(
                        text.to_owned().into(),
                        px(crate::theme::EDITOR_SIZE),
                        &[TextRun {
                            len: text.len(),
                            ..run.clone()
                        }],
                        None,
                    ),
                ));
            }
            offset += text.len() + 1;
        }
        self.layout_key = Some(key);
        self.reveal_caret = true;
    }
    fn index(&self, position: Point<Pixels>) -> usize {
        let Some(bounds) = self.bounds else {
            return self.field.cursor;
        };
        let row = ((f32::from(position.y - bounds.top()) / 20.).floor().max(0.) as usize)
            .min(self.lines.len().saturating_sub(1));
        let Some((start, line)) = self.lines.get(row) else {
            return 0;
        };
        let index = start + line.closest_index_for_x(position.x - bounds.left());
        clamp_boundary(&self.field.buffer, index.min(self.field.buffer.len()))
    }
}

pub(super) fn bind(cx: &mut App) {
    let input_context = Rc::new(
        gpui::KeyBindingContextPredicate::parse("Editor").expect("valid input keybinding context"),
    );
    let shortcut = |keys: &str, action: Box<dyn gpui::Action>| {
        KeyBinding::load(keys, action, Some(input_context.clone()), false, None, cx)
            .expect("input shortcut must parse")
    };
    cx.bind_keys([
        KeyBinding::new("backspace", InputBackspace, Some("Editor")),
        KeyBinding::new("delete", InputDelete, Some("Editor")),
        KeyBinding::new("left", InputLeft, Some("Editor")),
        KeyBinding::new("right", InputRight, Some("Editor")),
        KeyBinding::new("shift-left", InputSelectLeft, Some("Editor")),
        KeyBinding::new("shift-right", InputSelectRight, Some("Editor")),
        shortcut("secondary-a", Box::new(InputSelectAll)),
        KeyBinding::new("home", InputHome, Some("Editor")),
        KeyBinding::new("end", InputEnd, Some("Editor")),
        KeyBinding::new("up", InputUp, Some("Editor")),
        KeyBinding::new("down", InputDown, Some("Editor")),
        shortcut("secondary-v", Box::new(InputPaste)),
        shortcut("secondary-c", Box::new(InputCopy)),
        shortcut("secondary-x", Box::new(InputCut)),
        shortcut("secondary-z", Box::new(InputUndo)),
        shortcut("secondary-shift-z", Box::new(InputRedo)),
        shortcut("secondary-y", Box::new(InputRedo)),
        KeyBinding::new("enter", InputEnter, Some("Editor")),
        KeyBinding::new("shift-enter", InputNewline, Some("Editor")),
    ]);
}
impl EntityInputHandler for Editor {
    fn text_for_range(
        &mut self,
        r: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let r = self.field.range_from_utf16(r);
        *actual = Some(self.field.byte_to_utf16(r.start)..self.field.byte_to_utf16(r.end));
        Some(self.field.buffer[r].into())
    }
    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let r = self.field.selection();
        Some(UTF16Selection {
            range: self.field.byte_to_utf16(r.start)..self.field.byte_to_utf16(r.end),
            reversed: self.field.cursor < self.field.anchor,
        })
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.field
            .marked_range
            .clone()
            .map(|r| self.field.byte_to_utf16(r.start)..self.field.byte_to_utf16(r.end))
    }
    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.field.marked_range = None;
        if let Some(original) = self.composition.take() {
            self.remember(original);
        }
        cx.notify();
    }
    fn replace_text_in_range(
        &mut self,
        r: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.replace(r, text, false, None, cx);
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        r: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.replace(r, text, true, selected, cx);
    }
    fn bounds_for_range(
        &mut self,
        r: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let offset = self.field.utf16_to_byte(r.start);
        let bounds = self.bounds?;
        let (row, (start, line)) = self
            .lines
            .iter()
            .enumerate()
            .rev()
            .find(|(_, (start, _))| *start <= offset)?;
        Some(Bounds::new(
            point(
                bounds.left() + line.x_for_index(offset - start),
                bounds.top() + px(row as f32 * 20.),
            ),
            size(px(2.), px(20.)),
        ))
    }
    fn character_index_for_point(
        &mut self,
        p: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.field.byte_to_utf16(self.index(p)))
    }
}
impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = self.bounds.map_or(px(280.), |b| b.size.width);
        self.shape_rows(width, window);
        if self.reveal_caret {
            let row = self.caret_row();
            let y = px(row as f32 * 20.);
            let viewport = self.scroll.bounds().size.height.max(px(36.));
            let mut offset = self.scroll.offset();
            if y + offset.y < px(0.) {
                offset.y = -y;
            }
            if y + px(20.) + offset.y > viewport {
                offset.y = viewport - y - px(20.);
            }
            if self.multiline {
                offset.x = px(0.);
            } else if let Some((start, line)) = self.lines.get(row) {
                let x = line.x_for_index(self.field.cursor - start);
                let viewport = self.scroll.bounds().size.width.max(px(36.));
                if x + offset.x < px(0.) {
                    offset.x = -x;
                }
                if x + px(4.) + offset.x > viewport {
                    offset.x = viewport - x - px(4.);
                }
            }
            self.scroll.set_offset(offset);
            self.reveal_caret = false;
        }
        let input = cx.entity();
        let paint_input = input.clone();
        let height = px(self.lines.len().max(1) as f32 * 20. + 12.);
        div()
            .id("editor")
            .key_context("Editor")
            .track_focus(&self.focus)
            .tab_index(0)
            .w_full()
            .h_full()
            .min_h(px(36.))
            .overflow_y_scroll()
            .overflow_x_hidden()
            .when(!self.multiline, |d| d.overflow_x_scroll())
            .track_scroll(&self.scroll)
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(|s, _: &InputBackspace, _, cx| {
                s.checkpoint();
                s.field.backspace();
                cx.stop_propagation();
                cx.notify();
            }))
            .on_action(cx.listener(|s, _: &InputDelete, _, cx| {
                s.checkpoint();
                s.field.delete_forward();
                cx.stop_propagation();
                cx.notify();
            }))
            .on_action(cx.listener(|s, _: &InputLeft, _, cx| {
                s.field.move_caret(CaretMove::Left);
                s.reveal_caret = true;
                cx.stop_propagation();
                cx.notify();
            }))
            .on_action(cx.listener(|s, _: &InputRight, _, cx| {
                s.field.move_caret(CaretMove::Right);
                s.reveal_caret = true;
                cx.stop_propagation();
                cx.notify();
            }))
            .on_action(cx.listener(|s, _: &InputSelectLeft, _, cx| {
                s.field.move_caret(CaretMove::SelectLeft);
                s.reveal_caret = true;
                cx.stop_propagation();
                cx.notify();
            }))
            .on_action(cx.listener(|s, _: &InputSelectRight, _, cx| {
                s.field.move_caret(CaretMove::SelectRight);
                s.reveal_caret = true;
                cx.stop_propagation();
                cx.notify();
            }))
            .on_action(cx.listener(|s, _: &InputSelectAll, _, cx| {
                s.field.move_caret(CaretMove::SelectAll);
                s.reveal_caret = true;
                cx.stop_propagation();
                cx.notify();
            }))
            .on_action(cx.listener(|s, _: &InputHome, _, cx| {
                s.field.move_caret(CaretMove::Home);
                s.reveal_caret = true;
                cx.stop_propagation();
                cx.notify();
            }))
            .on_action(cx.listener(|s, _: &InputEnd, _, cx| {
                s.field.move_caret(CaretMove::End);
                s.reveal_caret = true;
                cx.stop_propagation();
                cx.notify();
            }))
            .on_action(cx.listener(|s, _: &InputUp, _, cx| {
                s.vertical(-1);
                cx.stop_propagation();
                cx.notify();
            }))
            .on_action(cx.listener(|s, _: &InputDown, _, cx| {
                s.vertical(1);
                cx.stop_propagation();
                cx.notify();
            }))
            .on_action(cx.listener(|s, _: &InputPaste, _, cx| {
                if let Some(t) = cx.read_from_clipboard().and_then(|c| c.text()) {
                    s.replace(None, &t, false, None, cx);
                }
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|s, _: &InputCopy, _, cx| {
                if !s.masked
                    && let Some(t) = s.field.selected_text()
                {
                    cx.write_to_clipboard(ClipboardItem::new_string(t.into()));
                }
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|s, _: &InputCut, _, cx| {
                if !s.masked {
                    if let Some(t) = s.field.selected_text() {
                        cx.write_to_clipboard(ClipboardItem::new_string(t.into()));
                    }
                    s.replace(None, "", false, None, cx);
                }
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|s, _: &InputUndo, _, cx| {
                if s.field.marked_range.is_none()
                    && let Some(old) = s.undo.pop()
                {
                    s.redo.push(s.field.clone());
                    s.field = old;
                    s.reveal_caret = true;
                    cx.notify();
                }
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|s, _: &InputRedo, _, cx| {
                if s.field.marked_range.is_none()
                    && let Some(old) = s.redo.pop()
                {
                    s.undo.push(s.field.clone());
                    s.field = old;
                    s.reveal_caret = true;
                    cx.notify();
                }
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|s, _: &InputEnter, _, cx| {
                if s.field.marked_range.is_none() && s.multiline {
                    s.replace(None, "\n", false, None, cx);
                }
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|s, _: &InputNewline, _, cx| {
                if s.field.marked_range.is_none() && s.multiline {
                    s.replace(None, "\n", false, None, cx);
                }
                cx.stop_propagation();
            }))
            .on_key_down(cx.listener(|_, event: &KeyDownEvent, _, cx| {
                // Printable keys must reach the platform text handler (WM_CHAR on Windows).
                if !is_text_key(event)
                    && !matches!(
                        event.keystroke.key.as_str(),
                        "tab" | "s" | "w" | "o" | "j" | "b"
                    )
                    && event.keystroke.key != "escape"
                {
                    cx.stop_propagation();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, event: &MouseDownEvent, w, cx| {
                    w.focus(&s.focus, cx);
                    s.selecting = true;
                    s.field.cursor = s.index(event.position);
                    if !event.modifiers.shift {
                        s.field.anchor = s.field.cursor;
                    }
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|s, event: &MouseMoveEvent, _, cx| {
                if s.selecting && event.dragging() {
                    s.field.cursor = s.index(event.position);
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|s, _, _, _| s.selecting = false),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|s, _, _, _| s.selecting = false),
            )
            .child(
                canvas(
                    move |bounds, window, cx| {
                        let lines = input.update(cx, |s, cx| {
                            let previous = s.lines.len();
                            let previous_width = s.layout_key.as_ref().map(|key| key.1);
                            s.shape_rows(bounds.size.width, window);
                            if previous != s.lines.len()
                                || previous_width != Some(bounds.size.width)
                            {
                                cx.notify();
                            }
                            s.lines.clone()
                        });
                        (bounds, lines)
                    },
                    move |_, (bounds, lines), window, cx| {
                        let s = paint_input.read(cx);
                        let focus = s.focus.clone();
                        let selection = s.field.selection();
                        let cursor = s.field.cursor;
                        let marked = s.field.marked_range.clone();
                        let color = window.text_style().color;
                        let caret_row = s.caret_row();
                        window.handle_input(
                            &focus,
                            ElementInputHandler::new(bounds, paint_input.clone()),
                            cx,
                        );
                        for (row, (start, line)) in lines.iter().enumerate() {
                            let origin = point(bounds.left(), bounds.top() + px(row as f32 * 20.));
                            let end = *start + line.len();
                            let a = selection.start.max(*start).min(end);
                            let b = selection.end.max(*start).min(end);
                            if a < b {
                                window.paint_quad(fill(
                                    Bounds::new(
                                        point(origin.x + line.x_for_index(a - start), origin.y),
                                        size(
                                            line.x_for_index(b - start)
                                                - line.x_for_index(a - start),
                                            px(20.),
                                        ),
                                    ),
                                    rgba(0x5588cc55),
                                ));
                            }
                            let _ = line.paint(
                                origin,
                                px(20.),
                                gpui::TextAlign::Left,
                                None,
                                window,
                                cx,
                            );
                            if focus.is_focused(window) && row == caret_row {
                                window.paint_quad(fill(
                                    Bounds::new(
                                        point(
                                            origin.x + line.x_for_index(cursor - start),
                                            origin.y,
                                        ),
                                        size(px(1.5), px(20.)),
                                    ),
                                    color,
                                ));
                            }
                            if let Some(r) = &marked {
                                let a = r.start.max(*start).min(end);
                                let b = r.end.max(*start).min(end);
                                if a < b {
                                    window.paint_quad(fill(
                                        Bounds::new(
                                            point(
                                                origin.x + line.x_for_index(a - start),
                                                origin.y + px(18.),
                                            ),
                                            size(
                                                line.x_for_index(b - start)
                                                    - line.x_for_index(a - start),
                                                px(1.),
                                            ),
                                        ),
                                        color,
                                    ));
                                }
                            }
                        }
                        paint_input.update(cx, |s, _| {
                            s.bounds = Some(bounds);
                            s.lines = lines;
                        });
                    },
                )
                .w_full()
                .when(!self.multiline, |d| {
                    d.min_w(
                        self.lines
                            .first()
                            .map_or(px(0.), |(_, line)| line.width + px(4.)),
                    )
                })
                .h(height),
            )
    }
}
