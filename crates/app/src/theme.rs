// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! Paper and Ink from Markion v0.8.3 src/model.rs (see assets/LICENSE.markion).
//! Colours are 0xRRGGBB so the palette stays independent of any UI toolkit.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    pub background: u32,
    pub panel: u32,
    pub surface: u32,
    pub text: u32,
    pub muted: u32,
    pub border: u32,
    pub active: u32,
    pub accent: u32,
}

impl Palette {
    pub const fn system(dark: bool) -> Self {
        let [
            background,
            panel,
            surface,
            text,
            muted,
            border,
            active,
            accent,
        ] = if dark {
            [
                0x111827, 0x172033, 0x0f172a, 0xe5e7eb, 0x9ca3af, 0x334155, 0x1e3a8a, 0xbfdbfe,
            ]
        } else {
            [
                0xf8fafc, 0xffffff, 0xffffff, 0x0f172a, 0x64748b, 0xdbe4ee, 0xe0ecff, 0x1d4ed8,
            ]
        };
        Self {
            background,
            panel,
            surface,
            text,
            muted,
            border,
            active,
            accent,
        }
    }
}

pub const GAP: f32 = 8.;
pub const PAD: f32 = 12.;
pub const ROUND: f32 = 6.;
pub fn font(size: f32, mono: bool) -> rune::tok::TextStyle {
    let style = rune::tok::TextStyle::new(size, 400.);
    if mono { style.mono() } else { style }
}
pub const EDITOR_SIZE: f32 = 14.0;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paper_and_ink_keep_their_colours() {
        let ink = Palette::system(true);
        assert_eq!(ink.background, 0x111827);
        assert_eq!(ink.accent, 0xbfdbfe);
        let paper = Palette::system(false);
        assert_eq!(paper.background, 0xf8fafc);
        assert_eq!(paper.accent, 0x1d4ed8);
    }
}
