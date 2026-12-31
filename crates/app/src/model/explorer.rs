// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! Directory tree state: which folders are expanded, what they contain, and which loads are
//! in flight. Fetching entries is the UI runtime's job; the tree only books it.

use std::collections::HashMap;

use acpit_protocol::FileEntry;

/// Root path as the file protocol spells it.
pub(crate) const ROOT: &str = ".";

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Directory {
    /// `None` until the first listing arrives.
    pub entries: Option<Result<Vec<FileEntry>, String>>,
    /// A listing is in flight for this directory.
    pub loading: bool,
    /// The listing was invalidated while loading; load again when it lands.
    pub invalidated: bool,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Tree {
    /// Presence means expanded.
    pub(crate) directories: HashMap<String, Directory>,
}

/// Result of clicking a directory row.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Toggle {
    /// The folder was collapsed; its sub-tree is gone.
    Collapsed,
    /// The folder needs a listing before it can be shown.
    Load(String),
}

/// Content state of one directory row.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum RowState {
    Loading,
    Empty,
    Error(String),
}

/// One flattened visible row of the tree.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Row {
    pub path: String,
    pub name: String,
    pub depth: usize,
    /// A directory that can be expanded (not a symlink).
    pub directory: bool,
    pub expanded: bool,
    /// `Err` describes a folder whose listing is missing, empty or failed.
    pub state: Result<(), RowState>,
}

impl Tree {
    /// Starts a listing unless one is already in flight. Returns false when the caller must
    /// instead mark the directory invalidated (the landing listing will trigger a reload).
    pub(crate) fn begin_load(&mut self, path: &str) -> bool {
        let dir = self.directories.entry(path.to_owned()).or_default();
        if dir.loading {
            dir.invalidated = true;
            false
        } else {
            dir.loading = true;
            true
        }
    }

    /// Stores a listing. Returns true when it was invalidated meanwhile and must load again.
    /// Unknown paths (collapsed while loading) are dropped.
    pub(crate) fn finish_load(
        &mut self,
        path: &str,
        result: Result<Vec<FileEntry>, String>,
    ) -> bool {
        let Some(dir) = self.directories.get_mut(path) else {
            return false;
        };
        dir.entries = Some(result);
        dir.loading = false;
        std::mem::take(&mut dir.invalidated)
    }

    pub(crate) fn is_expanded(&self, path: &str) -> bool {
        self.directories.contains_key(path)
    }

    /// Every expanded directory, for refreshing after a watcher notification.
    pub(crate) fn expanded(&self) -> Vec<String> {
        self.directories.keys().cloned().collect()
    }

    pub(crate) fn toggle(&mut self, path: &str) -> Toggle {
        if self.directories.contains_key(path) {
            let prefix = format!("{path}/");
            self.directories
                .retain(|key, _| key != path && !key.starts_with(&prefix));
            Toggle::Collapsed
        } else {
            Toggle::Load(path.to_owned())
        }
    }

    /// Depth-first list of what the UI should show, starting at the root.
    pub(crate) fn rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        self.append_rows(ROOT, 0, &mut rows);
        rows
    }

    fn append_rows(&self, dir: &str, depth: usize, out: &mut Vec<Row>) {
        let Some(node) = self.directories.get(dir) else {
            return;
        };
        let entries = match &node.entries {
            Some(Ok(entries)) => entries,
            Some(Err(error)) => {
                out.push(Row {
                    path: dir.to_owned(),
                    name: error.clone(),
                    depth,
                    directory: false,
                    expanded: false,
                    state: Err(RowState::Error(error.clone())),
                });
                return;
            }
            None => {
                out.push(Row {
                    path: dir.to_owned(),
                    name: "Loading…".into(),
                    depth,
                    directory: false,
                    expanded: false,
                    state: Err(RowState::Loading),
                });
                return;
            }
        };
        if entries.is_empty() {
            out.push(Row {
                path: dir.to_owned(),
                name: "Empty folder".into(),
                depth,
                directory: false,
                expanded: false,
                state: Err(RowState::Empty),
            });
            return;
        }
        for entry in entries {
            let expanded = self.is_expanded(&entry.path);
            let directory = entry.is_dir && !entry.is_symlink;
            out.push(Row {
                path: entry.path.clone(),
                name: entry.name.clone(),
                depth,
                directory,
                expanded,
                state: Ok(()),
            });
            if expanded && directory {
                self.append_rows(&entry.path, depth + 1, out);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(path: &str, dir: bool) -> FileEntry {
        FileEntry {
            path: path.into(),
            name: path.rsplit('/').next().unwrap_or(path).into(),
            is_dir: dir,
            is_symlink: false,
            size: 0,
        }
    }

    #[test]
    fn loads_deduplicate_and_reloaded_when_invalidated_mid_flight() {
        let mut tree = Tree::default();
        assert!(tree.begin_load(ROOT));
        assert!(!tree.begin_load(ROOT), "second load waits for the first");
        assert!(tree.directories[ROOT].invalidated);
        assert!(
            tree.finish_load(ROOT, Ok(vec![])),
            "invalidated: load again"
        );
        assert!(!tree.directories[ROOT].loading);
        assert!(tree.begin_load(ROOT));
        assert!(!tree.finish_load(ROOT, Ok(vec![entry("src", true)])));
        assert!(
            !tree.finish_load("gone", Ok(vec![])),
            "collapsed while loading"
        );
    }

    #[test]
    fn toggle_collapses_the_whole_subtree() {
        let mut tree = Tree::default();
        tree.begin_load(ROOT);
        tree.finish_load(
            ROOT,
            Ok(vec![entry("src", true), entry("README.md", false)]),
        );
        assert_eq!(tree.toggle("src"), Toggle::Load("src".into()));
        tree.begin_load("src");
        tree.finish_load("src", Ok(vec![entry("src/main.rs", false)]));
        tree.begin_load("src/deep");
        assert!(tree.is_expanded("src/deep"));
        assert_eq!(tree.toggle("src"), Toggle::Collapsed);
        assert!(!tree.is_expanded("src"));
        assert!(
            !tree.is_expanded("src/deep"),
            "nested in-flight load is dropped"
        );
        assert_eq!(tree.expanded(), vec![ROOT.to_owned()]);
    }

    #[test]
    fn rows_are_depth_first_with_placeholder_states() {
        let mut tree = Tree::default();
        tree.begin_load(ROOT);
        let rows = tree.rows();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].state, Err(RowState::Loading));

        tree.finish_load(ROOT, Ok(vec![entry("src", true), entry("a.md", false)]));
        let rows = tree.rows();
        assert_eq!(rows.len(), 2);
        assert_eq!(
            (rows[0].depth, rows[0].directory, rows[0].expanded),
            (0, true, false)
        );
        assert_eq!((rows[1].depth, rows[1].name.as_str()), (0, "a.md"));
        assert_eq!(rows[1].state, Ok(()));

        assert_eq!(tree.toggle("src"), Toggle::Load("src".into()));
        assert!(tree.begin_load("src"), "expanding starts a listing");
        let rows = tree.rows();
        assert_eq!(rows.len(), 3);
        assert_eq!(
            rows[1].state,
            Err(RowState::Loading),
            "expanded folder waits for its listing"
        );
        tree.finish_load("src", Ok(vec![]));
        assert_eq!(tree.rows()[1].state, Err(RowState::Empty));
        tree.finish_load("src", Err("denied".into()));
        let rows = tree.rows();
        assert_eq!(rows[1].state, Err(RowState::Error("denied".into())));
        assert_eq!(rows[1].name, "denied");

        assert_eq!(tree.toggle("src"), Toggle::Collapsed);
        assert_eq!(tree.toggle("src"), Toggle::Load("src".into()));
        assert!(tree.begin_load("src"));
        tree.finish_load(
            "src",
            Ok(vec![entry("src/deep", true), entry("src/main.rs", false)]),
        );
        assert_eq!(tree.toggle("src/deep"), Toggle::Load("src/deep".into()));
        assert!(tree.begin_load("src/deep"));
        let rows = tree.rows();
        assert_eq!(rows.len(), 5);
        assert_eq!(rows[1].path, "src/deep");
        assert_eq!(rows[1].depth, 1);
        assert_eq!(rows[2].depth, 2, "nested placeholder is one level deeper");
        assert_eq!(rows[3].path, "src/main.rs");
        assert_eq!(rows[3].depth, 1);
    }
}
