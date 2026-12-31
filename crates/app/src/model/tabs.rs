// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! Tab strip bookkeeping. Index 0 is the fixed Welcome tab; documents follow in open order.

/// Result of opening a path that is already open.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Open {
    Existing(usize),
    /// The caller must read the file and then call `Tabs::push`.
    New,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Tabs {
    pub tabs: Vec<String>,
    pub active: usize,
}

impl Default for Tabs {
    fn default() -> Self {
        Self::new()
    }
}

impl Tabs {
    pub(crate) fn new() -> Self {
        Self {
            tabs: vec!["Welcome".into()],
            active: 0,
        }
    }

    /// Whether a document tab (not the Welcome tab) is active.
    pub(crate) fn doc_index(&self) -> Option<usize> {
        self.active.checked_sub(1)
    }

    /// Path of the active document tab, if any.
    pub(crate) fn active_path(&self) -> Option<&str> {
        self.doc_index().map(|i| self.tabs[i + 1].as_str())
    }

    /// Tab index of an already open document, if any.
    pub(crate) fn find(&self, path: &str) -> Option<usize> {
        self.tabs
            .iter()
            .enumerate()
            .skip(1)
            .find_map(|(i, tab)| (tab == path).then_some(i))
    }

    pub(crate) fn open(&mut self, path: &str) -> Open {
        match self.find(path) {
            Some(i) => Open::Existing(i),
            None => Open::New,
        }
    }

    /// Adds a newly read document and makes it active. Returns its tab index.
    pub(crate) fn push(&mut self, path: String) -> usize {
        self.active = self.tabs.len();
        self.tabs.push(path);
        self.active
    }

    /// Appends a newly read document without changing the active tab. Returns its index.
    pub(crate) fn add(&mut self, path: String) -> usize {
        let active = self.active;
        let index = self.push(path);
        self.active = active;
        index
    }

    pub(crate) fn select(&mut self, index: usize) {
        self.active = index;
    }

    /// Advances to the next tab. Returns false when there is nothing to switch to.
    pub(crate) fn next(&mut self) -> bool {
        if self.tabs.len() < 2 {
            return false;
        }
        self.active = (self.active + 1) % self.tabs.len();
        true
    }

    /// Closes a document tab; the previous tab becomes active. False for the Welcome tab.
    pub(crate) fn close(&mut self, index: usize) -> bool {
        if index == 0 {
            return false;
        }
        self.tabs.remove(index);
        if self.active >= index {
            self.active -= 1;
        }
        true
    }

    pub(crate) fn truncate_to_welcome(&mut self) {
        self.tabs.truncate(1);
        self.active = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opening_selecting_and_closing_documents_keeps_active_in_range() {
        let mut tabs = Tabs::new();
        assert_eq!(tabs.doc_index(), None);
        assert_eq!(tabs.open("a.md"), Open::New);
        assert_eq!(tabs.push("a.md".into()), 1);
        assert_eq!(tabs.push("b.md".into()), 2);
        assert_eq!(tabs.active, 2);
        assert_eq!(tabs.open("a.md"), Open::Existing(1));
        tabs.select(1);
        assert_eq!(tabs.doc_index(), Some(0));

        tabs.select(2);
        assert!(
            tabs.close(2),
            "closing the active tab selects the previous one"
        );
        assert_eq!(tabs.active, 1);
        assert_eq!(tabs.tabs, vec!["Welcome", "a.md"]);
        assert!(!tabs.close(0), "the Welcome tab stays");
        tabs.push("c.md".into());
        tabs.select(1);
        assert!(
            tabs.close(2),
            "closing a tab after the active one shifts nothing"
        );
        assert_eq!(tabs.active, 1);
        tabs.push("d.md".into());
        assert_eq!(tabs.tabs, vec!["Welcome", "a.md", "d.md"]);
        assert!(tabs.close(1));
        assert_eq!(tabs.active, 1, "active after the closed tab moves left");
        assert_eq!(tabs.doc_index(), Some(0));
        assert_eq!(tabs.tabs, vec!["Welcome", "d.md"]);
        tabs.truncate_to_welcome();
        assert_eq!((tabs.tabs.len(), tabs.active), (1, 0));
    }

    #[test]
    fn adding_a_document_keeps_the_selection() {
        let mut tabs = Tabs::new();
        assert_eq!(tabs.push("a.md".into()), 1);
        assert_eq!(tabs.add("b.md".into()), 2);
        assert_eq!(tabs.active, 1, "the active tab does not move");
        assert_eq!(tabs.tabs, vec!["Welcome", "a.md", "b.md"]);
    }

    #[test]
    fn next_wraps_around_but_not_on_a_single_tab() {
        let mut tabs = Tabs::new();
        assert!(!tabs.next());
        tabs.push("a.md".into());
        tabs.push("b.md".into());
        assert_eq!(tabs.active, 2);
        assert!(tabs.next());
        assert_eq!(tabs.active, 0);
        assert!(tabs.next());
        assert_eq!(tabs.active, 1);
    }
}
