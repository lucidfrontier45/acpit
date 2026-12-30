// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

use super::{Buffer, CaretMove};

#[test]
fn grapheme_navigation_and_utf16_selection_preserve_unicode() {
    let mut buffer = Buffer::new("日😀e\u{301}本");
    assert_eq!(buffer.range_from_utf16(1..3), 3..7);
    assert_eq!(buffer.byte_to_utf16(7), 3);
    assert_eq!(buffer.utf16_to_byte(2), 3);
    buffer.move_caret(CaretMove::Right);
    buffer.move_caret(CaretMove::SelectRight);
    assert_eq!(buffer.selected_text(), Some("😀"));
    buffer.delete_forward();
    buffer.move_caret(CaretMove::Right);
    buffer.backspace();
    assert_eq!(buffer.buffer, "日本");
}
