// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! Git panel state and the rules behind the Staged/Changes lists.

use acpit_protocol::GitFileStatus;

/// Paths a staging operation must touch: a renamed path is staged together with its old
/// name, unless the old path was recreated (an edited rename then stays a rename).
pub(crate) fn index_paths(path: &str, original: Option<&str>, code: char) -> Vec<String> {
    let mut paths = vec![path.to_owned()];
    if code == 'R'
        && let Some(old) = original
    {
        paths.push(old.to_owned());
    }
    paths
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Operation {
    Stage(Vec<String>),
    Unstage(Vec<String>),
    Commit(String),
}

impl Operation {
    /// The commit message when this is a commit.
    pub(crate) fn submitted(&self) -> Option<String> {
        match self {
            Self::Commit(message) => Some(message.clone()),
            _ => None,
        }
    }
}

/// Text a diff request produced. An untracked file comes back as its raw contents, not
/// as a Git patch, so it must never reach the patch parser.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum DiffText {
    /// Unified diff from Git.
    Patch(String),
    /// Untracked file contents, shown verbatim.
    Raw(String),
}

impl DiffText {
    pub(crate) fn text(&self) -> &str {
        match self {
            Self::Patch(text) | Self::Raw(text) => text,
        }
    }
}

/// What the UI does after an operation finished.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// Staged, unstaged, or committed with a message the user has since edited.
    None,
    /// The commit landed; the message box is cleared when it still shows `submitted`.
    Committed { clear_message: bool },
    /// The panel shows the error text where the diff would be.
    Failed(String),
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct GitState {
    pub visible: bool,
    /// An operation is running; further operations and workspace switches are refused.
    pub busy: bool,
    pub entries: Vec<GitFileStatus>,
    pub error: Option<String>,
    /// Diff text (or an operation error) shown in the diff panel.
    pub diff: Option<String>,
}

impl GitState {
    pub(crate) fn apply_status(&mut self, result: Result<Vec<GitFileStatus>, String>) {
        match result {
            Ok(entries) => {
                self.entries = entries;
                self.error = None;
            }
            Err(error) => {
                self.entries.clear();
                self.error = Some(crate::model::events::git_error_text(&error));
            }
        }
    }

    /// Starts an operation unless one is running.
    pub(crate) fn begin(&mut self) -> bool {
        if self.busy {
            false
        } else {
            self.busy = true;
            true
        }
    }

    pub(crate) fn finish(
        &mut self,
        submitted: Option<&str>,
        current_message: &str,
        result: Result<(), String>,
    ) -> Outcome {
        self.busy = false;
        self.diff = None;
        match result {
            Ok(()) => match submitted {
                Some(message) => Outcome::Committed {
                    clear_message: message == current_message,
                },
                None => Outcome::None,
            },
            Err(error) => {
                self.diff = Some(error.clone());
                Outcome::Failed(error)
            }
        }
    }

    /// Entries that belong in the Staged list (index status set, untracked excluded).
    pub(crate) fn staged(entries: &[GitFileStatus]) -> Vec<&GitFileStatus> {
        entries
            .iter()
            .filter(|file| file.index != ' ' && file.index != '?')
            .collect()
    }

    /// Entries that belong in the Changes list (worktree status set).
    pub(crate) fn changes(entries: &[GitFileStatus]) -> Vec<&GitFileStatus> {
        entries.iter().filter(|file| file.worktree != ' ').collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str, index: char, worktree: char) -> GitFileStatus {
        GitFileStatus {
            path: path.into(),
            index,
            worktree,
            original_path: None,
        }
    }

    #[test]
    fn staged_and_changes_follow_the_porcelain_columns() {
        let entries = vec![
            file("a", 'M', ' '),
            file("b", ' ', 'M'),
            file("c", '?', '?'),
            file("d", 'A', 'M'),
            file("e", ' ', ' '),
        ];
        fn paths(list: Vec<&GitFileStatus>) -> Vec<&str> {
            list.into_iter().map(|f| f.path.as_str()).collect()
        }
        assert_eq!(paths(GitState::staged(&entries)), ["a", "d"]);
        assert_eq!(paths(GitState::changes(&entries)), ["b", "c", "d"]);
    }

    #[test]
    fn operations_are_serialised_and_their_outcomes_recorded() {
        let mut state = GitState::default();
        assert!(state.begin());
        assert!(!state.begin(), "no overlapping operations");
        assert_eq!(state.finish(None, "", Ok(())), Outcome::None);
        assert!(!state.busy);
        assert_eq!(
            state.finish(Some("msg"), "msg", Ok(())),
            Outcome::Committed {
                clear_message: true
            }
        );
        assert_eq!(
            state.finish(Some("msg"), "edited", Ok(())),
            Outcome::Committed {
                clear_message: false
            }
        );
        assert_eq!(
            state.finish(None, "", Err("boom".into())),
            Outcome::Failed("boom".into())
        );
        assert_eq!(state.diff.as_deref(), Some("boom"));
        state.finish(None, "", Ok(()));
        assert_eq!(state.diff, None, "a later success clears the error");
    }

    #[test]
    fn status_failures_clear_the_list_and_map_the_repository_error() {
        let mut state = GitState::default();
        state.apply_status(Ok(vec![file("a", 'M', ' ')]));
        assert_eq!(state.error, None);
        state.apply_status(Err("fatal: not a git repository".into()));
        assert!(state.entries.is_empty());
        assert_eq!(state.error.as_deref(), Some("Not a Git repository"));
        state.apply_status(Err("other".into()));
        assert_eq!(state.error.as_deref(), Some("other"));
    }

    #[test]
    fn raw_and_patch_diff_text_are_distinguished() {
        let patch = DiffText::Patch("diff --git a/x b/x".into());
        let raw = DiffText::Raw("New file: x\nbody".into());
        assert_eq!(patch.text(), "diff --git a/x b/x");
        assert_eq!(raw.text(), "New file: x\nbody");
        assert_ne!(patch, raw);
    }

    #[test]
    fn only_commits_carry_a_submitted_message() {
        assert_eq!(Operation::Commit("m".into()).submitted(), Some("m".into()));
        assert_eq!(Operation::Stage(vec!["a".into()]).submitted(), None);
    }
}
