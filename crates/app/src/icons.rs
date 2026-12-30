// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! Embedded Markion icons. See assets/LICENSE.markion and assets/LICENSE.lucide.

use gpui::{AssetSource, SharedString, Svg, prelude::*, px, svg};
use std::borrow::Cow;

pub struct Icons;

macro_rules! icons {
    ($($name:literal),*) => {
        const ASSETS: &[(&str, &[u8])] = &[$((
            $name, include_bytes!(concat!("../assets/", $name, ".svg"))
        )),*];
    };
}

icons!(
    "panel-left",
    "settings",
    "x",
    "folder-open",
    "chevron-down",
    "chevron-right",
    "folder",
    "file"
);

impl AssetSource for Icons {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        Ok(ASSETS
            .iter()
            .find(|(key, _)| *key == path)
            .map(|(_, bytes)| Cow::Borrowed(*bytes)))
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(ASSETS
            .iter()
            .filter(|(key, _)| key.starts_with(path))
            .map(|(key, _)| (*key).into())
            .collect())
    }
}

pub fn icon(name: &'static str) -> Svg {
    svg().path(name).size(px(16.))
}
