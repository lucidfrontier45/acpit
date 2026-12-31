// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! UTF-8-safe text buffer with grapheme navigation, IME marking and undo/redo history.
//!
//! Adapted from Markion v0.8.3's standalone input and UTF-8 field state (src/app/ai_input.rs
//! and src/app/mod.rs). Copyright (c) 2026 Willmove — see assets/LICENSE.markion.

use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

/// Cursor movements that need no layout information.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CaretMove {
    Left,
    Right,
    Home,
    End,
    SelectLeft,
    SelectRight,
    SelectAll,
}

/// UTF-8-safe state for an editable document.
///
/// Offsets are byte offsets clamped to char boundaries. Selections are exchanged with
/// platform input methods in UTF-16 units through the conversion helpers below.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Buffer {
    pub text: String,
    pub cursor: usize,
    pub anchor: usize,
    pub marked_range: Option<Range<usize>>,
}

impl Buffer {
    pub(crate) fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            cursor: 0,
            anchor: 0,
            marked_range: None,
        }
    }

    /// The selected byte range (empty when the caret is collapsed).
    pub(crate) fn selection(&self) -> Range<usize> {
        self.anchor.min(self.cursor)..self.anchor.max(self.cursor)
    }

    fn clamp_to_boundaries(&mut self) {
        self.cursor = clamp_boundary(&self.text, self.cursor);
        self.anchor = clamp_boundary(&self.text, self.anchor);
        self.marked_range = self.marked_range.take().map(|range| {
            clamp_boundary(&self.text, range.start)..clamp_boundary(&self.text, range.end)
        });
    }

    pub(crate) fn move_caret(&mut self, movement: CaretMove) {
        self.clamp_to_boundaries();
        let selection = self.selection();
        match movement {
            CaretMove::Left => {
                self.cursor = if selection.is_empty() {
                    previous_boundary(&self.text, self.cursor)
                } else {
                    selection.start
                };
                self.anchor = self.cursor;
            }
            CaretMove::Right => {
                self.cursor = if selection.is_empty() {
                    next_boundary(&self.text, self.cursor)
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
                self.cursor = self.text.len();
                self.anchor = self.cursor;
            }
            CaretMove::SelectLeft => {
                self.cursor = previous_boundary(&self.text, self.cursor);
            }
            CaretMove::SelectRight => {
                self.cursor = next_boundary(&self.text, self.cursor);
            }
            CaretMove::SelectAll => {
                self.anchor = 0;
                self.cursor = self.text.len();
            }
        }
        self.marked_range = None;
    }

    /// Deletes one grapheme before the caret (or the selection / marked range). Returns
    /// whether anything changed.
    pub(crate) fn backspace(&mut self) -> bool {
        self.clamp_to_boundaries();
        let had_marked = self.marked_range.is_some();
        let selection = self
            .marked_range
            .clone()
            .unwrap_or_else(|| self.selection());
        let range = if selection.is_empty() {
            previous_boundary(&self.text, self.cursor)..self.cursor
        } else {
            selection
        };
        let changed = had_marked || !range.is_empty();
        self.text.replace_range(range.clone(), "");
        self.cursor = range.start;
        self.anchor = self.cursor;
        self.marked_range = None;
        changed
    }

    /// Deletes one grapheme after the caret (or the selection / marked range).
    pub(crate) fn delete_forward(&mut self) -> bool {
        self.clamp_to_boundaries();
        let had_marked = self.marked_range.is_some();
        let selection = self
            .marked_range
            .clone()
            .unwrap_or_else(|| self.selection());
        let range = if selection.is_empty() {
            self.cursor..next_boundary(&self.text, self.cursor)
        } else {
            selection
        };
        let changed = had_marked || !range.is_empty();
        self.text.replace_range(range.clone(), "");
        self.cursor = range.start;
        self.anchor = self.cursor;
        self.marked_range = None;
        changed
    }

    pub(crate) fn selected_text(&self) -> Option<&str> {
        let range = self.selection();
        (!range.is_empty()).then(|| &self.text[range])
    }

    pub(crate) fn byte_to_utf16(&self, byte: usize) -> usize {
        self.text[..clamp_boundary(&self.text, byte)]
            .encode_utf16()
            .count()
    }

    pub(crate) fn utf16_to_byte(&self, utf16: usize) -> usize {
        let mut units = 0;
        for (byte, ch) in self.text.char_indices() {
            if units >= utf16 {
                return byte;
            }
            let next = units + ch.len_utf16();
            if next > utf16 {
                return byte;
            }
            units = next;
        }
        self.text.len()
    }

    pub(crate) fn range_from_utf16(&self, range: Range<usize>) -> Range<usize> {
        self.utf16_to_byte(range.start)..self.utf16_to_byte(range.end)
    }
}

pub(crate) fn clamp_boundary(text: &str, offset: usize) -> usize {
    let mut offset = offset.min(text.len());
    while offset > 0 && !text.is_char_boundary(offset) {
        offset -= 1;
    }
    offset
}

pub(crate) fn previous_boundary(text: &str, offset: usize) -> usize {
    let offset = clamp_boundary(text, offset);
    text[..offset]
        .grapheme_indices(true)
        .next_back()
        .map_or(0, |(index, _)| index)
}

pub(crate) fn next_boundary(text: &str, offset: usize) -> usize {
    let offset = clamp_boundary(text, offset);
    text[offset..]
        .grapheme_indices(true)
        .nth(1)
        .map_or(text.len(), |(index, _)| offset + index)
}

const HISTORY_ENTRIES: usize = 100;
const HISTORY_BYTES: usize = 32 * 1024 * 1024;

/// Bounded undo/redo stack of buffer snapshots.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct History {
    undo: Vec<Buffer>,
    redo: Vec<Buffer>,
}

impl History {
    pub(crate) fn remember(&mut self, previous: Buffer) {
        let mut bytes = self
            .undo
            .iter()
            .map(|buffer| buffer.text.len())
            .sum::<usize>()
            + previous.text.len();
        while !self.undo.is_empty() && (bytes > HISTORY_BYTES || self.undo.len() >= HISTORY_ENTRIES)
        {
            bytes -= self.undo.remove(0).text.len();
        }
        self.undo.push(previous);
        self.redo.clear();
    }

    /// Restores the previous snapshot into `current`. Returns false when there is nothing to undo.
    pub(crate) fn undo(&mut self, current: &mut Buffer) -> bool {
        let Some(previous) = self.undo.pop() else {
            return false;
        };
        self.redo.push(std::mem::replace(current, previous));
        true
    }

    /// Restores the next snapshot into `current`. Returns false when there is nothing to redo.
    pub(crate) fn redo(&mut self, current: &mut Buffer) -> bool {
        let Some(next) = self.redo.pop() else {
            return false;
        };
        self.undo.push(std::mem::replace(current, next));
        true
    }

    pub(crate) fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }
}

/// Applies a keyboard or IME text replacement to `field`.
///
/// `range_utf16` (platform selection), the marked range, or the current selection is replaced
/// in that order of preference. Marked text opens a composition checkpoint so the whole
/// composition becomes one undo step. Returns false when the result would exceed
/// `max_bytes`; nothing changes then.
#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_replace(
    field: &mut Buffer,
    history: &mut History,
    composition: &mut Option<Buffer>,
    multiline: bool,
    max_bytes: usize,
    range_utf16: Option<Range<usize>>,
    text: &str,
    marked: bool,
    selection_utf16: Option<Range<usize>>,
) -> bool {
    let range = range_utf16
        .map(|range| field.range_from_utf16(range))
        .or_else(|| field.marked_range.clone())
        .unwrap_or_else(|| field.selection());
    let text = if multiline {
        text.to_owned()
    } else {
        text.replace(['\r', '\n'], " ")
    };
    if field.text.len() - range.len() + text.len() > max_bytes {
        return false;
    }
    if marked {
        if composition.is_none() {
            *composition = Some(field.clone());
        }
    } else if let Some(original) = composition.take() {
        history.remember(original);
    } else {
        history.remember(field.clone());
    }
    field.text.replace_range(range.clone(), &text);
    let end = range.start + text.len();
    field.cursor = end;
    field.anchor = end;
    field.marked_range = marked.then_some(range.start..end);
    if let Some(selected) = selection_utf16 {
        let temporary = Buffer::new(text);
        let selected = temporary.range_from_utf16(selected);
        field.anchor = range.start + selected.start;
        field.cursor = range.start + selected.end;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edit(
        field: &mut Buffer,
        history: &mut History,
        composition: &mut Option<Buffer>,
        text: &str,
    ) {
        assert!(apply_replace(
            field,
            history,
            composition,
            true,
            usize::MAX,
            None,
            text,
            false,
            None
        ));
    }

    #[test]
    fn typing_is_one_undo_step_per_edit_and_redo_restores() {
        let mut field = Buffer::new("a");
        let mut history = History::default();
        let mut composition = None;
        field.move_caret(CaretMove::End);
        edit(&mut field, &mut history, &mut composition, "b");
        edit(&mut field, &mut history, &mut composition, "c");
        assert_eq!(field.text, "abc");
        assert!(history.undo(&mut field));
        assert_eq!(field.text, "ab");
        assert!(history.undo(&mut field));
        assert_eq!(field.text, "a");
        assert!(!history.undo(&mut field));
        assert!(history.redo(&mut field));
        assert!(history.redo(&mut field));
        assert_eq!(field.text, "abc");
        assert!(!history.redo(&mut field));
    }

    #[test]
    fn composition_is_a_single_undo_step_and_selection_follows_it() {
        let mut field = Buffer::new("");
        let mut history = History::default();
        let mut composition = None;
        assert!(apply_replace(
            &mut field,
            &mut history,
            &mut composition,
            true,
            usize::MAX,
            None,
            "にほん",
            true,
            None
        ));
        assert_eq!(field.marked_range, Some(0..9));
        assert!(
            history.undo.is_empty(),
            "marked text is not an undo step until it commits"
        );
        assert!(apply_replace(
            &mut field,
            &mut history,
            &mut composition,
            true,
            usize::MAX,
            None,
            "日本",
            false,
            Some(0..1)
        ));
        assert_eq!(field.text, "日本");
        assert_eq!(field.marked_range, None);
        assert_eq!(
            field.selection(),
            0..3,
            "selection from the platform in UTF-16"
        );
        assert_eq!(history.undo.len(), 1, "the composition is one step");
        assert!(history.undo(&mut field));
        assert_eq!(field.text, "");
    }

    #[test]
    fn budget_and_single_line_rules_are_enforced() {
        let mut field = Buffer::new("ab");
        let mut history = History::default();
        let mut composition = None;
        assert!(!apply_replace(
            &mut field,
            &mut history,
            &mut composition,
            true,
            3,
            None,
            "cd",
            false,
            None
        ));
        assert_eq!(field.text, "ab", "over budget leaves the text untouched");
        assert!(history.undo.is_empty());
        assert!(apply_replace(
            &mut field,
            &mut history,
            &mut composition,
            false,
            usize::MAX,
            Some(0..2),
            "x\r\ny",
            false,
            None
        ));
        assert_eq!(field.text, "x  y", "single-line fields flatten line breaks");
    }

    #[test]
    fn history_is_bounded_by_entry_count_and_bytes() {
        let mut history = History::default();
        for _ in 0..(HISTORY_ENTRIES + 10) {
            history.remember(Buffer::new("x"));
        }
        assert_eq!(history.undo.len(), HISTORY_ENTRIES);
        let mut history = History::default();
        let big = "x".repeat(HISTORY_BYTES / 4 + 1);
        for _ in 0..10 {
            history.remember(Buffer::new(big.clone()));
        }
        assert_eq!(history.undo.len(), 3, "keeps at most 32 MiB of snapshots");
        history.clear();
        assert!(history.undo.is_empty());
    }
}
