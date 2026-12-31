// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! Application state driven by the Rune UI and updated by bridged Tokio results.
//!
//! All workspace decisions (connection transitions, prompts, notices, documents, explorer and
//! git requests) live here so the view only builds elements and routes input.

pub(crate) mod chat;
pub(crate) mod console;
mod documents;
mod explorer;
mod git;
pub(crate) mod preview;

use std::path::PathBuf;

use rune::{Key, KeyEvent, QuitResponse, Tx};

use crate::bridge::{Bridge, Message};
use crate::model::document::DocumentState;
use crate::model::events::{Event, connect_failed_status};
use crate::model::explorer::Tree;
use crate::model::git::GitState;
use crate::model::session::{Blocker, CloseDecision, close_decision, status_for, switch_blocker};
use crate::model::tabs::Tabs;
use crate::runtime::Jobs;
use crate::workspace::{Client, Connection};
use rune::TextEdit;
use rune_kit::shell::PaneState;

/// A notice stays in the status bar this many seconds unless dismissed.
pub(crate) const NOTICE_SECONDS: f64 = 5.0;

/// One open document: the text buffer plus its save state.
pub(crate) struct Document {
    read_id: u64,
    pub(crate) preview: preview::Preview,
    pub(crate) buffer: TextEdit,
    pub(crate) state: DocumentState,
}

impl Document {
    fn new(text: String) -> Self {
        Self {
            read_id: 0,
            preview: Default::default(),
            buffer: TextEdit::new(&text),
            state: DocumentState::new(text),
        }
    }

    pub(crate) fn dirty(&self) -> bool {
        self.state.dirty(&self.buffer.text)
    }
}

/// The confirmation dialog that is currently open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Prompt {
    /// Discard one tab's edits, then close it.
    DiscardTab(usize),
    /// Discard every edit, then switch to the folder or quit when `None`.
    DiscardAll(Option<PathBuf>),
    /// Overwrite external changes of the document at this path.
    OverwriteSave(String),
}

/// Text shown by a confirmation dialog: title, detail line and confirm label.
pub(crate) fn prompt_text(prompt: &Prompt, tabs: &Tabs) -> (String, String, &'static str) {
    match prompt {
        Prompt::DiscardTab(index) => (
            "Discard unsaved changes?".into(),
            tabs.tabs.get(*index).cloned().unwrap_or_default(),
            "Discard",
        ),
        Prompt::DiscardAll(_) => (
            "Discard unsaved changes?".into(),
            "All edited files will lose their unsaved changes.".into(),
            "Discard",
        ),
        Prompt::OverwriteSave(path) => (
            "Overwrite external changes?".into(),
            path.clone(),
            "Overwrite",
        ),
    }
}

/// Explicit lifecycle of the workspace connection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    /// No client is open and no transition is running.
    Idle,
    /// A connect or switch job is in flight.
    Opening,
    /// Connected to the workspace at this root.
    Connected(PathBuf),
    /// A shutdown job is in flight; the app quits when it lands.
    ShuttingDown,
}

/// Transient status-bar message.
pub(crate) struct Notice {
    pub(crate) text: String,
    /// Logical clock (`Tx::clock`) at which the notice disappears.
    pub(crate) until: f64,
}

pub(crate) struct AppState {
    pub(crate) chat: chat::Chat,
    pub(crate) bridge: Bridge,
    sequence: u64,
    image_cache: Option<rune::ImageCache>,
    jobs: Option<Jobs>,
    /// Incremented by every workspace transition; results of older generations are dropped.
    generation: u64,
    pub(crate) phase: Phase,
    /// The user asked to quit; the app exits when the in-flight shutdown lands.
    closing: bool,
    client: Option<Client>,
    pub(crate) status: String,
    pub(crate) sidebar: PaneState,
    pub(crate) rows: Vec<crate::model::explorer::Row>,
    pub(crate) settings: bool,
    pub(crate) dark: Option<bool>,
    pub(crate) font: f32,
    pub(crate) mono: bool,
    pub(crate) preview: bool,
    pub(crate) panel: bool,
    pub(crate) height: f32,
    pub(crate) panel_limit: f32,
    pub(crate) shells: Vec<console::Console>,
    pub(crate) active_shell: usize,
    pub(crate) tree: Tree,
    pub(crate) tabs: Tabs,
    pub(crate) files: Vec<Document>,
    pub(crate) git: GitState,
    pub(crate) git_message: TextEdit,
    pub(crate) diff: rune_kit::diff::DiffState,
    status_job: Option<tokio::task::AbortHandle>,
    status_id: u64,
    diff_id: u64,
    /// Latest selection or focus intent; a file read only takes over the tab strip when it
    /// still matches.
    select_id: u64,
    pub(crate) prompt: Option<Prompt>,
    pub(crate) notice: Option<Notice>,
    /// Positional folder argument captured at launch and opened after the first frame.
    folder_arg: Option<PathBuf>,
}

impl AppState {
    fn base(jobs: Option<Jobs>) -> Self {
        Self {
            bridge: Bridge::new(),
            chat: Default::default(),
            jobs,
            sequence: 0,
            image_cache: None,
            generation: 0,
            phase: Phase::Idle,
            closing: false,
            client: None,
            status: "Disconnected".into(),
            sidebar: PaneState::new(246.).range(180., 480.),
            rows: Vec::new(),
            settings: false,
            dark: None,
            font: crate::theme::EDITOR_SIZE,
            mono: true,
            preview: true,
            panel: false,
            height: 264.,
            panel_limit: 600.,
            shells: vec![],
            active_shell: 0,
            tree: Tree::default(),
            tabs: Tabs::new(),
            files: Vec::new(),
            git: GitState::default(),
            git_message: TextEdit::new(""),
            diff: rune_kit::diff::DiffState::new(vec![]),
            status_job: None,
            status_id: 0,
            diff_id: 0,
            select_id: 0,
            prompt: None,
            notice: None,
            folder_arg: None,
        }
    }

    /// State with a Tokio runtime for the real app.
    pub(crate) fn new() -> Self {
        Self::base(Some(Jobs::new()))
    }

    /// State without a runtime, for tests that drive the state directly.
    #[cfg(test)]
    pub(crate) fn without_runtime() -> Self {
        Self::base(None)
    }

    /// A workspace transition is in flight.
    pub(crate) fn busy(&self) -> bool {
        matches!(self.phase, Phase::Opening | Phase::ShuttingDown)
    }

    pub(crate) fn connected(&self) -> bool {
        matches!(self.phase, Phase::Connected(_))
    }

    pub(crate) fn root(&self) -> Option<&PathBuf> {
        match &self.phase {
            Phase::Connected(root) => Some(root),
            _ => None,
        }
    }

    pub(crate) fn confirming(&self) -> bool {
        self.prompt.is_some()
    }

    pub(crate) fn any_saving(&self) -> bool {
        self.files.iter().any(|doc| doc.state.saving)
    }

    pub(crate) fn any_dirty(&self) -> bool {
        self.files.iter().any(Document::dirty)
    }

    #[cfg(test)]
    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    /// Records a selection or focus intent and returns its id.
    pub(super) fn next_selection(&mut self) -> u64 {
        self.select_id += 1;
        self.select_id
    }

    #[cfg(test)]
    pub(crate) fn selection_id(&self) -> u64 {
        self.select_id
    }

    /// Selects a tab the user picked, superseding file reads still in flight.
    pub(crate) fn select_tab(&mut self, index: usize) {
        self.next_selection();
        self.tabs.select(index);
    }

    /// Spawns a runtime request carrying the current generation.
    pub(super) fn spawn_request<F, T, M>(&self, future: F, make: M)
    where
        F: std::future::Future<Output = Result<T, String>> + Send + 'static,
        T: Send + 'static,
        M: FnOnce(Result<T, String>) -> Event + Send + 'static,
    {
        if let Some(jobs) = &self.jobs {
            jobs.spawn_request(self.bridge.handle(), self.generation, future, make);
        }
    }

    /// Shows a status-bar notice until it expires or is dismissed.
    pub(crate) fn notify_at(&mut self, message: String, tx: &mut Tx) {
        let until = tx.clock() + NOTICE_SECONDS;
        self.notice = Some(Notice {
            text: message,
            until,
        });
        tx.wake_at(until);
    }

    pub(crate) fn dismiss_notice(&mut self) {
        self.notice = None;
    }

    /// Asks to switch workspaces; blocked while work is running or unsaved edits need consent.
    pub(crate) fn request_switch(&mut self, root: PathBuf, tx: &mut Tx) {
        match switch_blocker(
            self.busy(),
            self.closing,
            self.confirming(),
            self.git.busy,
            self.any_saving(),
            self.any_dirty(),
        ) {
            Some(Blocker::Busy) => {}
            Some(Blocker::Dirty) => self.confirm_discard(None, Some(root), tx),
            Some(blocker) => {
                if let Some(notice) = blocker.switch_notice() {
                    self.notify_at(notice.into(), tx);
                }
            }
            None => self.transition(Some(root), tx),
        }
    }

    /// Quit-request hook decision: unsaved edits or running work defer until resolved.
    pub(crate) fn request_quit(&mut self, tx: &mut Tx) -> QuitResponse {
        match close_decision(
            self.busy(),
            self.git.busy,
            self.any_saving(),
            self.any_dirty(),
            self.connected(),
        ) {
            CloseDecision::Quit => QuitResponse::Quit,
            CloseDecision::StartClosing => {
                self.closing = true;
                if !self.busy() {
                    self.transition(None, tx);
                }
                QuitResponse::Defer
            }
            CloseDecision::Blocked(Blocker::Dirty) => {
                self.confirm_discard(None, None, tx);
                QuitResponse::Defer
            }
            CloseDecision::Blocked(blocker) => {
                if let Some(notice) = blocker.close_notice() {
                    self.notify_at(notice.into(), tx);
                }
                QuitResponse::Defer
            }
        }
    }

    /// Starts a workspace transition: clears per-workspace view state and hands the client
    /// open/shutdown to Tokio under a fresh generation.
    pub(super) fn transition(&mut self, root: Option<PathBuf>, tx: &mut Tx) {
        self.generation += 1;
        self.phase = if root.is_some() {
            Phase::Opening
        } else {
            Phase::ShuttingDown
        };
        self.notice = None;
        self.tree = Tree::default();
        self.rows.clear();
        self.panel = false;
        self.shells.clear();
        self.chat = Default::default();
        self.active_shell = 0;
        self.git = GitState::default();
        self.git_message = TextEdit::new("");
        self.diff.set_files(vec![]);
        if let Some(job) = self.status_job.take() {
            job.abort()
        }
        self.tabs.truncate_to_welcome();
        self.files.clear();
        self.status = status_for(self.closing).into();
        let old = self.client.take();
        if let Some(jobs) = &self.jobs {
            jobs.connect(self.bridge.handle(), self.generation, old, root);
        }
        tx.instant();
    }

    fn adopt_connection(&mut self, connection: Connection, tx: &mut Tx) {
        let Connection {
            root,
            client,
            changes,
        } = connection;
        self.phase = Phase::Connected(root.clone());
        self.status = format!("Local · {}", root.display());
        if let Some(jobs) = &self.jobs {
            jobs.forward_fs(self.bridge.handle(), self.generation, changes);
        }
        self.client = Some(client);
        self.load_dir(crate::model::explorer::ROOT.to_owned());
        self.refresh_git(tx);
        tx.instant();
    }

    fn connect_result(&mut self, result: Result<Option<Connection>, String>, tx: &mut Tx) {
        match result {
            Ok(Some(connection)) => {
                self.adopt_connection(connection, tx);
                if self.closing {
                    // A connection landed after the user chose to quit: shut it down again.
                    self.transition(None, tx);
                }
            }
            Ok(None) => {
                self.phase = Phase::Idle;
                if self.closing {
                    tx.request_quit();
                }
            }
            Err(error) => {
                self.phase = Phase::Idle;
                self.status = connect_failed_status(&error);
                if self.closing {
                    tx.request_quit();
                }
            }
        }
        tx.instant();
    }

    /// Applies one bridged message. Stale generations are dropped.
    pub(super) fn apply_message(&mut self, message: Message, tx: &mut Tx) -> bool {
        let Message { generation, event } = message;
        if generation != self.generation {
            self.discard_stale(event);
            return false;
        }
        self.apply(event, tx);
        true
    }

    /// A late result of a previous workspace: shut down a connection that arrived too late.
    fn discard_stale(&mut self, event: Event) {
        if let Event::Connect(Ok(Some(connection))) = event
            && let Some(jobs) = &self.jobs
        {
            jobs.shutdown_client(connection.client);
        }
    }

    fn apply(&mut self, event: Event, tx: &mut Tx) {
        match event {
            Event::Connect(result) => self.connect_result(result, tx),
            Event::Chat(notice, _permit) => self.chat_notice(notice),
            Event::DirListed { path, result } => self.dir_listed(path, result, tx),
            Event::FileOpened {
                path,
                request,
                result,
            } => self.file_opened(path, request, result, tx),
            Event::FileSaved {
                path,
                snapshot,
                result,
            } => self.file_saved(path, snapshot, result, tx),
            Event::DiskReRead { path, id, result } => self.disk_reread(path, id, result, tx),
            Event::GitStatus(id, result) => {
                if id != self.status_id {
                    return;
                }
                self.git.apply_status(result);
                tx.instant();
            }
            Event::GitOperation { submitted, result } => self.git_finished(submitted, result, tx),
            Event::Diff(id, result) => {
                if id != self.diff_id {
                    return;
                }
                // Only a Git patch goes through the parser: raw file contents render as text.
                let (files, text) = match result {
                    Ok(diff) => {
                        let files = match &diff {
                            crate::model::git::DiffText::Patch(patch) => {
                                rune_kit::diff::parse(patch)
                            }
                            crate::model::git::DiffText::Raw(_) => Vec::new(),
                        };
                        (files, diff.text().to_owned())
                    }
                    Err(error) => (Vec::new(), error),
                };
                self.diff.set_files(files);
                self.git.diff = Some(text);
                tx.instant();
            }
            Event::Output(id, data, ack) => {
                if let Some(shell) = self.shells.iter_mut().find(|shell| shell.id == id) {
                    shell.grid_mut().advance(&data);
                    let _ = ack.send(());
                }
            }
            Event::ShellExit(id, status) => {
                if let Some(shell) = self.shells.iter_mut().find(|shell| shell.id == id) {
                    shell.exit = Some(status)
                }
            }
            Event::Preview {
                path,
                revision,
                result,
            } => self.preview_ready(path, revision, result, tx),
            Event::Watcher(paths) => {
                self.invalidate_previews(&paths);
                self.refresh_tree();
                self.refresh_git(tx);
                self.reconcile(&paths, tx);
                tx.instant();
            }
            Event::WatcherClosed => {
                self.status = "File watcher disconnected".into();
                tx.instant();
            }
        }
    }

    /// Dialog answer: index 1 confirms, anything else cancels.
    pub(crate) fn answer_prompt(&mut self, confirmed: bool, tx: &mut Tx) {
        self.prompt_answered(Some(usize::from(confirmed)), tx);
    }
}

/// Builds the initial state and captures an optional positional folder argument.
pub(crate) fn init() -> AppState {
    let mut state = AppState::new();
    state.folder_arg = positional_folder();
    state
}

fn positional_folder() -> Option<PathBuf> {
    rune::extra_args()
        .iter()
        .find(|arg| !arg.starts_with("--"))
        .map(PathBuf::from)
}

/// Installs the Rune waker used by Tokio tasks to schedule `poll`.
pub(crate) fn set_waker(state: &mut AppState, waker: rune::Waker) {
    state.image_cache = Some(rune::ImageCache::new(waker.clone()));
    state.bridge.set_waker(waker);
}

/// Runs after the first frame: opens the positional folder, if any.
pub(crate) fn on_ready(state: &mut AppState, tx: &mut Tx) {
    if let Some(root) = state.folder_arg.take() {
        state.request_switch(root, tx);
    }
}

/// Drains bridged events; returns true only when something landed or a notice expired.
pub(crate) fn poll(state: &mut AppState, _seconds: f64, tx: &mut Tx) -> bool {
    let now = tx.clock();
    let mut changed = false;
    for message in state.bridge.drain() {
        changed |= state.apply_message(message, tx);
    }
    if let Some(notice) = &state.notice
        && now >= notice.until
    {
        state.notice = None;
        changed = true;
    }
    if let Some(notice) = &state.notice {
        tx.wake_at(notice.until);
    }
    if changed {
        tx.instant();
    }
    changed
}

/// Quit-request hook: routes the close request through the state transition rules.
pub(crate) fn on_quit_request(state: &mut AppState, tx: &mut Tx) -> QuitResponse {
    state.request_quit(tx)
}

pub(crate) fn on_key(s: &mut AppState, e: &KeyEvent, tx: &mut Tx) -> bool {
    if s.confirming() {
        if e.key == Key::Escape {
            s.answer_prompt(false, tx);
            return true;
        }
        return false;
    }
    if s.settings {
        if e.key == Key::Escape || e.is_command(',') {
            s.settings = false;
            return true;
        }
        return false;
    }
    if e.mods.alt {
        return false;
    }
    match (&e.key, e.mods.shift) {
        (Key::Command('b'), true) => s.sidebar.toggle(),
        (Key::Command('o'), true) => crate::view::open_folder(s, tx),
        (Key::Command('s'), false) => s.save(tx),
        (Key::Command('w'), false) => s.close_active(tx),
        (Key::Command(','), false) => s.settings = true,
        (Key::Command('j'), false) => s.toggle_panel(tx),
        (Key::Command('j'), true) => s.new_shell(tx),
        (Key::Command('1'), false) => {
            s.next_selection();
            s.dismiss_diff();
            s.focus_editor(tx)
        }
        (Key::Tab, _) if e.mods.ctrl => {
            if s.tabs.next() {
                s.next_selection();
                s.dismiss_diff();
                s.focus_editor(tx)
            }
        }
        _ => return false,
    }
    true
}
impl AppState {
    pub(crate) fn focus_editor(&self, tx: &mut Tx) {
        if let Some(path) = self.tabs.active_path() {
            tx.focus(format!("edit:{path}"), false)
        }
    }
}
