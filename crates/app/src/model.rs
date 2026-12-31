// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! Framework-independent application state and decision logic for the UI.
//!
//! These rules are independent of the GUI. The reference buffer remains a test oracle
//! for the Unicode and history behavior implemented by Rune's TextEdit.

#[cfg(test)]
pub(crate) mod buffer;
pub(crate) mod document;
pub(crate) mod events;
pub(crate) mod explorer;
pub(crate) mod git;
pub(crate) mod markdown;
pub(crate) mod session;
pub(crate) mod tabs;
pub(crate) mod terminal;
