// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! Workspace lifecycle decisions: when a switch or shutdown may start, what blocks it,
//! and what the status line says while it runs.

/// Active console index after removing one. Used for the terminal tab strip.
pub(crate) fn remove_console<T>(consoles: &mut Vec<T>, active: usize, removed: usize) -> usize {
    consoles.remove(removed);
    if removed < active {
        active - 1
    } else {
        active.min(consoles.len().saturating_sub(1))
    }
}

/// Why a switch or close cannot proceed right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Blocker {
    /// A transition is already running, the app is closing, or a dialog is open (silent).
    Busy,
    GitBusy,
    Saving,
    /// Unsaved edits: the UI must ask before discarding them.
    Dirty,
}

/// Reason a workspace switch cannot start yet, in the order the previous UI checked them.
pub(crate) fn switch_blocker(
    busy: bool,
    closing: bool,
    confirming: bool,
    git_busy: bool,
    any_saving: bool,
    any_dirty: bool,
) -> Option<Blocker> {
    if busy || closing || confirming {
        Some(Blocker::Busy)
    } else if git_busy {
        Some(Blocker::GitBusy)
    } else if any_saving {
        Some(Blocker::Saving)
    } else if any_dirty {
        Some(Blocker::Dirty)
    } else {
        None
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum CloseDecision {
    Blocked(Blocker),
    /// Nothing to shut down: the window may close immediately.
    Quit,
    /// Shut the client down first; the window closes when that lands.
    StartClosing,
}

/// Outcome of a close request. Unsaved edits and running work veto the close; a connected
/// or transitioning workspace must be shut down before the window disappears.
pub(crate) fn close_decision(
    busy: bool,
    git_busy: bool,
    any_saving: bool,
    any_dirty: bool,
    connected: bool,
) -> CloseDecision {
    if git_busy {
        CloseDecision::Blocked(Blocker::GitBusy)
    } else if any_saving {
        CloseDecision::Blocked(Blocker::Saving)
    } else if any_dirty {
        CloseDecision::Blocked(Blocker::Dirty)
    } else if !busy && !connected {
        CloseDecision::Quit
    } else {
        CloseDecision::StartClosing
    }
}

impl Blocker {
    /// Status notice for a refused switch; `Busy` is silent.
    pub(crate) fn switch_notice(self) -> Option<&'static str> {
        match self {
            Self::Busy => None,
            Self::GitBusy => Some("Git operation in progress"),
            Self::Saving => Some("Save in progress"),
            Self::Dirty => None,
        }
    }

    /// Status notice for a refused close; `Busy` and `Dirty` are silent (a dialog opens).
    pub(crate) fn close_notice(self) -> Option<&'static str> {
        match self {
            Self::Busy | Self::Dirty => None,
            Self::GitBusy => Some("Git operation in progress"),
            Self::Saving => Some("Waiting for save. Close again when complete."),
        }
    }
}

/// Status line while a transition runs.
pub(crate) fn status_for(closing: bool) -> &'static str {
    if closing { "Closing…" } else { "Opening…" }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switch_blocker_reports_the_first_reason_in_order() {
        assert_eq!(
            switch_blocker(true, false, false, true, true, true),
            Some(Blocker::Busy)
        );
        assert_eq!(
            switch_blocker(false, true, false, true, true, true),
            Some(Blocker::Busy)
        );
        assert_eq!(
            switch_blocker(false, false, true, true, true, true),
            Some(Blocker::Busy)
        );
        assert_eq!(
            switch_blocker(false, false, false, true, true, true),
            Some(Blocker::GitBusy)
        );
        assert_eq!(
            switch_blocker(false, false, false, false, true, true),
            Some(Blocker::Saving)
        );
        assert_eq!(
            switch_blocker(false, false, false, false, false, true),
            Some(Blocker::Dirty)
        );
        assert_eq!(
            switch_blocker(false, false, false, false, false, false),
            None
        );
        assert_eq!(Blocker::Busy.switch_notice(), None);
        assert_eq!(
            Blocker::GitBusy.switch_notice(),
            Some("Git operation in progress")
        );
        assert_eq!(Blocker::Saving.switch_notice(), Some("Save in progress"));
        assert_eq!(Blocker::Dirty.switch_notice(), None);
    }

    #[test]
    fn close_is_vetoed_by_work_and_shuts_the_client_down_otherwise() {
        assert_eq!(
            close_decision(false, true, true, true, true),
            CloseDecision::Blocked(Blocker::GitBusy)
        );
        assert_eq!(
            close_decision(false, false, true, true, true),
            CloseDecision::Blocked(Blocker::Saving)
        );
        assert_eq!(
            close_decision(false, false, false, true, true),
            CloseDecision::Blocked(Blocker::Dirty)
        );
        assert_eq!(
            close_decision(false, false, false, false, false),
            CloseDecision::Quit
        );
        assert_eq!(
            close_decision(false, false, false, false, true),
            CloseDecision::StartClosing
        );
        assert_eq!(
            close_decision(true, false, false, false, false),
            CloseDecision::StartClosing
        );
        assert_eq!(
            Blocker::Saving.close_notice(),
            Some("Waiting for save. Close again when complete.")
        );
        assert_eq!(
            Blocker::GitBusy.close_notice(),
            Some("Git operation in progress")
        );
        assert_eq!(Blocker::Dirty.close_notice(), None);
        assert_eq!(status_for(true), "Closing…");
        assert_eq!(status_for(false), "Opening…");
    }
}
