// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! Workspace runtime state machine and Tokio bridge tests (Phase 1c-3).

use std::path::PathBuf;
use std::time::{Duration, Instant};

use rune::{QuitResponse, Tx};

use crate::model::events::Event;
use crate::state::{self, AppState, Phase, Prompt, poll};

const TIMEOUT: Duration = Duration::from_secs(5);

/// Polls the bridge until `condition` holds or the timeout elapses.
fn wait_until(state: &mut AppState, condition: impl Fn(&AppState) -> bool) -> bool {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let mut tx = Tx::at(0.0);
        poll(state, 0.0, &mut tx);
        if condition(state) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn opened_document(state: &mut AppState, path: &str, text: &str) {
    let request = state.selection_id();
    let mut tx = Tx::at(0.0);
    state.bridge.handle().send(
        state.generation(),
        Event::FileOpened {
            path: path.into(),
            request,
            result: Ok(text.into()),
        },
    );
    assert!(poll(state, 0.0, &mut tx));
}

#[test]
fn stale_results_of_a_previous_generation_are_discarded() {
    let mut state = AppState::without_runtime();
    let mut tx = Tx::at(0.0);
    state.request_switch(PathBuf::from("first"), &mut tx);
    let first = state.generation();
    assert_eq!(state.phase, Phase::Opening);

    state.bridge.handle().send(first, Event::Connect(Ok(None)));
    assert!(poll(&mut state, 0.0, &mut tx));
    assert_eq!(state.phase, Phase::Idle);

    state.request_switch(PathBuf::from("second"), &mut tx);
    let second = state.generation();
    assert_eq!(second, first + 1);
    assert_eq!(state.status, "Opening…");

    // A late event tagged with the previous generation must not reach the view.
    state.bridge.handle().send(first, Event::WatcherClosed);
    assert!(!poll(&mut state, 0.0, &mut tx));
    assert_eq!(state.status, "Opening…");
}

#[test]
fn dirty_documents_need_confirmation_before_switching() {
    let mut state = AppState::without_runtime();
    let mut tx = Tx::at(0.0);
    opened_document(&mut state, "a.md", "base");
    state.files[0].buffer.text = "edited".into();
    assert!(state.any_dirty());

    let target = PathBuf::from("other");
    state.request_switch(target.clone(), &mut tx);
    assert_eq!(state.prompt, Some(Prompt::DiscardAll(Some(target.clone()))));
    assert_eq!(state.phase, Phase::Idle);
    assert_eq!(state.files.len(), 1, "nothing is discarded before consent");

    state.answer_prompt(false, &mut tx);
    assert_eq!(state.prompt, None);
    assert_eq!(state.phase, Phase::Idle);
    assert_eq!(state.files.len(), 1);

    state.request_switch(target, &mut tx);
    state.answer_prompt(true, &mut tx);
    assert_eq!(state.phase, Phase::Opening);
    assert!(state.files.is_empty());
    assert_eq!(state.tabs.tabs, vec!["Welcome".to_owned()]);
    assert_eq!(state.status, "Opening…");
}

#[test]
fn closing_a_dirty_tab_asks_before_discarding_edits() {
    let mut state = AppState::without_runtime();
    let mut tx = Tx::at(0.0);
    opened_document(&mut state, "a.md", "base");
    state.files[0].buffer.text = "edited".into();

    state.close_active(&mut tx);
    assert_eq!(state.prompt, Some(Prompt::DiscardTab(1)));
    state.answer_prompt(false, &mut tx);
    assert_eq!(state.files.len(), 1);

    state.close_active(&mut tx);
    state.answer_prompt(true, &mut tx);
    assert!(state.files.is_empty());
    assert_eq!(state.tabs.tabs, vec!["Welcome".to_owned()]);
}

#[test]
fn notices_expire_on_the_logical_clock() {
    let mut state = AppState::without_runtime();
    let mut tx = Tx::at(10.0);
    state.notify_at("hello".into(), &mut tx);
    assert_eq!(state.notice.as_ref().map(|n| n.until), Some(15.0));

    let mut early = Tx::at(14.5);
    assert!(!poll(&mut state, 0.0, &mut early));
    assert!(state.notice.is_some());

    let mut due = Tx::at(15.0);
    assert!(poll(&mut state, 0.0, &mut due));
    assert!(state.notice.is_none());
}

#[test]
fn escape_cancels_an_open_prompt() {
    let mut state = AppState::without_runtime();
    let mut tx = Tx::at(0.0);
    opened_document(&mut state, "a.md", "base");
    state.files[0].buffer.text = "edited".into();
    state.close_active(&mut tx);
    assert!(state.confirming());

    let event = rune::KeyEvent {
        key: rune::Key::Escape,
        mods: rune::Mods::default(),
    };
    assert!(state::on_key(&mut state, &event, &mut tx));
    assert!(!state.confirming());
    assert_eq!(state.files.len(), 1);
}

#[test]
fn opening_a_folder_lists_it_and_reports_external_changes() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.md"), "base").unwrap();
    let mut state = AppState::new();
    let mut tx = Tx::at(0.0);

    state.request_switch(dir.path().to_owned(), &mut tx);
    assert!(wait_until(&mut state, AppState::connected));
    assert_eq!(state.root(), Some(&dir.path().to_owned()));
    assert_eq!(state.status, format!("Local · {}", dir.path().display()));
    assert!(wait_until(&mut state, |s| {
        s.tree.rows().iter().any(|row| row.path == "a.md")
    }));

    state.open_file("a.md".into());
    assert!(wait_until(&mut state, |s| s.files.len() == 1));
    assert_eq!(state.files[0].buffer.text, "base");
    assert!(!state.files[0].dirty());

    // An external change is re-read and adopted while the editor is clean.
    std::fs::write(dir.path().join("a.md"), "changed").unwrap();
    assert!(wait_until(&mut state, |s| {
        s.files
            .first()
            .is_some_and(|doc| doc.buffer.text == "changed")
    }));
    assert!(!state.files[0].dirty());

    // Own edits survive an external change and raise the conflict banner.
    state.files[0].buffer.text = "mine".into();
    std::fs::write(dir.path().join("a.md"), "theirs").unwrap();
    assert!(wait_until(&mut state, |s| {
        s.files
            .first()
            .is_some_and(|doc| doc.state.conflict.is_some())
    }));
    assert_eq!(state.files[0].buffer.text, "mine");
}

#[test]
fn switching_workspaces_discards_the_previous_state() {
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    std::fs::write(first.path().join("a.md"), "first").unwrap();
    let mut state = AppState::new();
    let mut tx = Tx::at(0.0);

    state.request_switch(first.path().to_owned(), &mut tx);
    assert!(wait_until(&mut state, AppState::connected));
    state.open_file("a.md".into());
    assert!(wait_until(&mut state, |s| s.files.len() == 1));

    let old_generation = state.generation();
    state.request_switch(second.path().to_owned(), &mut tx);
    assert!(state.files.is_empty());
    assert!(state.tree.rows().is_empty());
    assert!(wait_until(&mut state, |s| {
        s.connected() && s.generation() != old_generation
    }));
    assert_eq!(state.root(), Some(&second.path().to_owned()));
    assert!(state.files.is_empty());
}

#[test]
fn saving_writes_edits_to_disk() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.md"), "base").unwrap();
    let mut state = AppState::new();
    let mut tx = Tx::at(0.0);

    state.request_switch(dir.path().to_owned(), &mut tx);
    assert!(wait_until(&mut state, AppState::connected));
    state.open_file("a.md".into());
    assert!(wait_until(&mut state, |s| s.files.len() == 1));
    state.files[0].buffer.text = "edited".into();
    state.save(&mut tx);
    assert!(state.files[0].state.saving);
    assert!(wait_until(&mut state, |s| {
        !s.files.is_empty() && !s.files[0].state.saving && !s.files[0].dirty()
    }));
    assert_eq!(
        std::fs::read_to_string(dir.path().join("a.md")).unwrap(),
        "edited"
    );
}

#[test]
fn quit_shuts_a_connected_workspace_down_before_exiting() {
    let dir = tempfile::tempdir().unwrap();
    let mut state = AppState::new();
    let mut tx = Tx::at(0.0);

    state.request_switch(dir.path().to_owned(), &mut tx);
    assert!(wait_until(&mut state, AppState::connected));

    assert_eq!(state.request_quit(&mut tx), QuitResponse::Defer);
    assert_eq!(state.phase, Phase::ShuttingDown);
    assert_eq!(state.status, "Closing…");
    assert!(wait_until(&mut state, |s| s.phase == Phase::Idle));
    // The shutdown result asked to quit again; the hook now allows it.
    assert_eq!(state.request_quit(&mut tx), QuitResponse::Quit);
}

#[test]
fn quit_is_vetoed_while_documents_are_unsaved() {
    let mut state = AppState::without_runtime();
    let mut tx = Tx::at(0.0);
    opened_document(&mut state, "a.md", "base");
    state.files[0].buffer.text = "edited".into();

    assert_eq!(state.request_quit(&mut tx), QuitResponse::Defer);
    assert_eq!(state.prompt, Some(Prompt::DiscardAll(None)));
    assert_eq!(state.phase, Phase::Idle);

    state.answer_prompt(true, &mut tx);
    assert_eq!(state.phase, Phase::ShuttingDown);
    assert_eq!(state.status, "Closing…");
    assert!(state.files.is_empty());
}
#[test]
fn git_workflow_serializes_operations_and_protects_switches() {
    use crate::model::git::{GitState, Operation};
    let repo = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(repo.path())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    };
    git(&["init", "-q"]);
    git(&["config", "user.name", "Test"]);
    git(&["config", "user.email", "test@example.org"]);
    git(&["config", "commit.gpgsign", "false"]);
    std::fs::write(repo.path().join("note.md"), "# Initial").unwrap();
    git(&["add", "note.md"]);
    git(&["commit", "-qm", "base"]);
    std::fs::write(repo.path().join("note.md"), "# New").unwrap();
    let mut s = AppState::new();
    let mut tx = Tx::at(0.);
    s.request_switch(repo.path().into(), &mut tx);
    assert!(wait_until(&mut s, |s| !s.git.entries.is_empty()));
    s.show_diff("note.md".into(), false, false);
    assert!(wait_until(&mut s, |s| !s.diff.files().is_empty()));
    for stage in [true, false, true] {
        let paths = vec!["note.md".into()];
        s.git_operation(
            if stage {
                Operation::Stage(paths)
            } else {
                Operation::Unstage(paths)
            },
            &mut tx,
        );
        assert!(s.git.busy);
        let generation = s.generation();
        s.request_switch(repo.path().into(), &mut tx);
        assert_eq!(s.generation(), generation);
        assert_eq!(s.request_quit(&mut tx), QuitResponse::Defer);
        assert!(wait_until(&mut s, |s| !s.git.busy
            && GitState::staged(&s.git.entries).len() == usize::from(stage)));
    }
    s.git_message = rune::TextEdit::new("update");
    s.git_operation(Operation::Commit("update".into()), &mut tx);
    assert!(wait_until(&mut s, |s| !s.git.busy && s.git.entries.is_empty()));
    assert_eq!(git(&["log", "-1", "--format=%s"]).trim(), "update");
    assert!(s.git_message.text.is_empty());
    s.request_quit(&mut tx);
    assert!(wait_until(&mut s, |s| s.phase == Phase::Idle));
}

#[test]
fn two_shells_receive_independent_output_and_close_on_switch() {
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let mut s = AppState::new();
    let mut tx = Tx::at(0.);
    s.request_switch(first.path().into(), &mut tx);
    assert!(wait_until(&mut s, AppState::connected));
    for marker in ["first_shell", "second_shell"] {
        s.new_shell(&mut tx);
        let id = s.shells[s.active_shell].id;
        s.paste_shell(id, &format!("echo {marker}\n"));
    }
    assert!(wait_until(&mut s, |s| s
        .shells
        .iter()
        .zip(["first_shell", "second_shell"])
        .all(|(c, m)| c
            .grid()
            .rows()
            .iter()
            .any(|l| l.text.trim() == m))));
    s.close_shell(0, &mut tx);
    assert_eq!(s.active_shell, 0);
    s.request_switch(second.path().into(), &mut tx);
    assert!(s.shells.is_empty());
    assert!(wait_until(&mut s, AppState::connected));
    s.request_quit(&mut tx);
    assert!(wait_until(&mut s, |s| s.phase == Phase::Idle));
}

#[test]
fn a_late_file_read_does_not_take_over_the_selected_tab() {
    let mut state = AppState::without_runtime();
    let mut tx = Tx::at(0.0);
    opened_document(&mut state, "a.md", "A");
    opened_document(&mut state, "b.md", "B");
    assert_eq!(state.tabs.active_path(), Some("b.md"));

    // Start opening C, then select B again before the read lands.
    state.open_file("c.md".into());
    let request = state.selection_id();
    state.select_tab(2);
    assert_eq!(state.tabs.active_path(), Some("b.md"));
    state.bridge.handle().send(
        state.generation(),
        Event::FileOpened {
            path: "c.md".into(),
            request,
            result: Ok("C".into()),
        },
    );
    assert!(poll(&mut state, 0.0, &mut tx));
    assert_eq!(state.tabs.tabs, vec!["Welcome", "a.md", "b.md", "c.md"]);
    assert_eq!(
        state.tabs.active_path(),
        Some("b.md"),
        "the older read adds its document without stealing the selection"
    );

    // A read that still matches the latest selection activates its tab.
    state.open_file("d.md".into());
    let request = state.selection_id();
    state.bridge.handle().send(
        state.generation(),
        Event::FileOpened {
            path: "d.md".into(),
            request,
            result: Ok("D".into()),
        },
    );
    assert!(poll(&mut state, 0.0, &mut tx));
    assert_eq!(state.tabs.active_path(), Some("d.md"));
}

#[test]
fn closed_document_does_not_accept_old_disk_reads() {
    let mut state = AppState::without_runtime();
    let mut tx = Tx::at(0.);
    opened_document(&mut state, "note.txt", "before");
    state.close_active(&mut tx);
    opened_document(&mut state, "note.txt", "current");
    state.bridge.handle().send(
        0,
        Event::DiskReRead {
            path: "note.txt".into(),
            id: 1,
            result: Ok("obsolete".into()),
        },
    );
    poll(&mut state, 0., &mut tx);
    assert_eq!(state.files[0].buffer.text, "current");
}

#[test]
fn unrelated_watcher_notifications_do_not_starve_the_preview() {
    use crate::model::markdown::Block;
    let dir = tempfile::tempdir().unwrap();
    let mut state = AppState::new();
    let mut tx = Tx::at(0.);
    state.request_switch(dir.path().to_owned(), &mut tx);
    assert!(wait_until(&mut state, AppState::connected));
    opened_document(&mut state, "example.md", "# Heading\n\nBody");
    state.parse_preview(0);

    // Unrelated notifications keep arriving every 30 ms; the preview must still appear.
    let deadline = Instant::now() + Duration::from_millis(1500);
    while Instant::now() < deadline && state.files[0].preview.blocks.is_empty() {
        state.bridge.handle().send(
            state.generation(),
            Event::Watcher(vec!["activity.log".into()]),
        );
        poll(&mut state, 0.0, &mut tx);
        std::thread::sleep(Duration::from_millis(30));
    }
    assert!(
        matches!(
            state.files[0].preview.blocks.first(),
            Some(Block::Text(title, 1)) if title.text == "Heading"
        ),
        "the running parse must not be restarted by unrelated notifications"
    );
    state.request_quit(&mut tx);
    state.answer_prompt(true, &mut tx);
    assert!(wait_until(&mut state, |s| s.phase == Phase::Idle));
}

#[test]
fn an_untracked_diff_is_rendered_verbatim() {
    let dir = tempfile::tempdir().unwrap();
    let content = "before\n--- a/test\n+++ b/test\n@@ -1 +1 @@\n-x\n+y\nafter\n";
    std::fs::write(dir.path().join("example.patch"), content).unwrap();
    let mut state = AppState::new();
    let mut tx = Tx::at(0.);
    state.request_switch(dir.path().to_owned(), &mut tx);
    assert!(wait_until(&mut state, AppState::connected));
    state.show_diff("example.patch".into(), false, true);
    assert!(wait_until(&mut state, |s| {
        s.git.diff.as_deref() != Some("Loading…") && s.git.diff.is_some()
    }));
    assert!(
        !rune_kit::diff::parse(content).is_empty(),
        "the fixture must look like a patch to the parser"
    );
    assert_eq!(
        state.git.diff.as_deref(),
        Some(format!("New file: example.patch\n{content}").as_str())
    );
    assert!(
        state.diff.files().is_empty(),
        "raw contents must not reach the patch parser"
    );
    state.request_quit(&mut tx);
    assert!(wait_until(&mut state, |s| s.phase == Phase::Idle));
}

#[test]
fn a_new_edit_supersedes_the_previous_markdown_job() {
    use crate::model::markdown::Block;
    let dir = tempfile::tempdir().unwrap();
    let mut state = AppState::new();
    let mut tx = Tx::at(0.);
    state.request_switch(dir.path().to_owned(), &mut tx);
    assert!(wait_until(&mut state, AppState::connected));
    opened_document(&mut state, "note.md", "# Old");
    state.files[0].buffer = rune::TextEdit::new("# Current");
    state.parse_preview(0);
    assert!(wait_until(
        &mut state,
        |s| matches!(s.files[0].preview.blocks.first(),Some(Block::Text(title,1)) if title.text=="Current")
    ));
    state.request_quit(&mut tx);
    state.answer_prompt(true, &mut tx);
    assert!(wait_until(&mut state, |s| s.phase == Phase::Idle));
}
