// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! Paper and Ink from Markion v0.8.3 src/model.rs (see assets/LICENSE.markion).

use gpui::{Rgba, WindowAppearance, rgb};

#[derive(Clone, Copy)]
pub struct Palette {
    pub background: Rgba,
    pub panel: Rgba,
    pub surface: Rgba,
    pub text: Rgba,
    pub muted: Rgba,
    pub border: Rgba,
    pub active: Rgba,
    pub accent: Rgba,
}

impl Palette {
    pub fn system(appearance: WindowAppearance) -> Self {
        let colors = match appearance {
            WindowAppearance::Dark | WindowAppearance::VibrantDark => [
                0x111827, 0x172033, 0x0f172a, 0xe5e7eb, 0x9ca3af, 0x334155, 0x1e3a8a, 0xbfdbfe,
            ],
            _ => [
                0xf8fafc, 0xffffff, 0xffffff, 0x0f172a, 0x64748b, 0xdbe4ee, 0xe0ecff, 0x1d4ed8,
            ],
        };
        let [
            background,
            panel,
            surface,
            text,
            muted,
            border,
            active,
            accent,
        ] = colors.map(rgb);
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

pub const UI_FONT: &str = ".SystemUIFont";
pub const EDITOR_SIZE: f32 = 14.0;
