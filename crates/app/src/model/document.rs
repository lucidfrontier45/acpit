// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! Per-document save state: what is on disk, what is being written, and how an external
//! change is reconciled with the editor.

use crate::workspace::{DiskChange, disk_change};

/// Whether a watcher notification touches `key` or something below it. Empty change lists
/// (a full reload) touch everything.
pub(crate) fn affected(changes: &[String], key: &str) -> bool {
    changes.is_empty()
        || changes.iter().any(|change| {
            key.eq_ignore_ascii_case(change) || key.starts_with(&format!("{change}/"))
        })
}

/// What the UI must do after an external change was re-read.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum DiskOutcome {
    /// Nothing to do: unchanged, or the re-read failed (the conflict banner explains).
    None,
    /// The editor already holds the disk contents; only the saved baseline moves.
    AdoptSaved,
    /// The user did not edit the document, so the new disk contents replace the editor text.
    Reload(String),
    /// Both sides changed; the editor keeps the user's edits and the banner asks what to do.
    Conflict,
}

/// Save state of one open document. The editor text itself lives in the view layer.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct DocumentState {
    /// Last content known to be on disk (or last written).
    pub saved: String,
    /// A write is in flight; switching, closing and re-reads wait for it.
    pub saving: bool,
    /// Banner text shown above the editor while the disk and the editor disagree.
    pub conflict: Option<String>,
}

impl DocumentState {
    pub(crate) fn new(saved: String) -> Self {
        Self {
            saved,
            saving: false,
            conflict: None,
        }
    }

    pub(crate) fn dirty(&self, editor_text: &str) -> bool {
        editor_text != self.saved
    }

    /// Reconciles a fresh disk read with the editor. The comparison happens at delivery
    /// time, not when the read started: the user may have typed meanwhile.
    pub(crate) fn apply_disk(
        &mut self,
        editor_text: &str,
        result: Result<String, String>,
    ) -> DiskOutcome {
        let text = match result {
            Ok(text) => text,
            Err(error) => {
                self.conflict = Some(format!("File unavailable · {error}"));
                return DiskOutcome::None;
            }
        };
        self.conflict = None;
        match disk_change(&self.saved, editor_text, &text) {
            DiskChange::Unchanged => DiskOutcome::None,
            DiskChange::MatchesEditor => {
                self.saved = text;
                DiskOutcome::AdoptSaved
            }
            DiskChange::Reload => {
                self.saved = text.clone();
                DiskOutcome::Reload(text)
            }
            DiskChange::Conflict => {
                self.conflict = Some("Changed on disk · Your edits are preserved".into());
                DiskOutcome::Conflict
            }
        }
    }

    /// A write finished: the snapshot is now the saved baseline and the conflict clears.
    pub(crate) fn saved_ok(&mut self, snapshot: String) {
        self.saved = snapshot;
        self.conflict = None;
        self.saving = false;
    }

    /// A write failed: the saved baseline and any conflict banner stay as they were.
    pub(crate) fn save_failed(&mut self) {
        self.saving = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dirty_compares_the_editor_with_the_saved_baseline() {
        let state = DocumentState::new("base".into());
        assert!(!state.dirty("base"));
        assert!(state.dirty("base "));
    }

    #[test]
    fn external_changes_are_reconciled_at_delivery_time() {
        let mut state = DocumentState::new("base".into());
        assert_eq!(
            state.apply_disk("base", Ok("new".into())),
            DiskOutcome::Reload("new".into())
        );
        assert_eq!(state.saved, "new");
        assert_eq!(state.conflict, None);

        let mut state = DocumentState::new("base".into());
        assert_eq!(
            state.apply_disk("mine", Ok("new".into())),
            DiskOutcome::Conflict
        );
        assert_eq!(
            state.conflict.as_deref(),
            Some("Changed on disk · Your edits are preserved")
        );

        let mut state = DocumentState::new("base".into());
        state.conflict = Some("stale".into());
        assert_eq!(
            state.apply_disk("new", Ok("new".into())),
            DiskOutcome::AdoptSaved
        );
        assert_eq!(state.saved, "new");
        assert_eq!(state.conflict, None);

        let mut state = DocumentState::new("base".into());
        assert_eq!(
            state.apply_disk("base", Ok("base".into())),
            DiskOutcome::None
        );
        assert_eq!(state.conflict, None);
    }

    #[test]
    fn unreadable_files_raise_a_banner_without_reloading() {
        let mut state = DocumentState::new("base".into());
        assert_eq!(
            state.apply_disk("mine", Err("denied".into())),
            DiskOutcome::None
        );
        assert_eq!(state.conflict.as_deref(), Some("File unavailable · denied"));
        assert_eq!(state.saved, "base");
    }

    #[test]
    fn save_results_update_the_baseline_only_on_success() {
        let mut state = DocumentState::new("base".into());
        state.conflict = Some("banner".into());
        state.saving = true;
        state.save_failed();
        assert!(!state.saving);
        assert_eq!(state.saved, "base");
        assert_eq!(state.conflict.as_deref(), Some("banner"));
        state.saved_ok("mine".into());
        assert_eq!(state.saved, "mine");
        assert_eq!(state.conflict, None);
        assert!(!state.dirty("mine"));
    }

    #[test]
    fn affected_matches_the_path_or_a_child_case_insensitively() {
        assert!(affected(&[], "anything"));
        assert!(affected(&["src".into()], "src/main.rs"));
        assert!(affected(&["SRC".into()], "src"));
        assert!(affected(&["src/main.rs".into()], "src/main.rs"));
        assert!(!affected(&["src".into()], "src2"));
        assert!(!affected(&["src/main.rs".into()], "src"));
    }
}
