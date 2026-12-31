// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

use crate::workspace::replace;
use std::time::Duration;
use tokio::sync::broadcast::error::RecvError;

mod editor;
mod markdown;
mod state;
mod terminal;
mod ui;

#[test]
fn closing_an_earlier_shell_preserves_the_active_session() {
    let mut shells = vec!["A", "B", "C"];
    let active = crate::model::session::remove_console(&mut shells, 1, 0);
    assert_eq!(shells[active], "B");
    let active = crate::model::session::remove_console(&mut shells, active, 0);
    assert_eq!(shells[active], "C");
    assert_eq!(
        crate::model::session::remove_console(&mut shells, active, 0),
        0
    );
}

#[tokio::test]
async fn staging_edited_rename_leaves_old_path_alone() {
    use crate::model::git::index_paths;
    assert_eq!(index_paths("new", Some("old"), 'C'), ["new"]);
    for recreate in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let result = std::process::Command::new("git")
                .arg("--no-pager")
                .args(args)
                .current_dir(dir.path())
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
            result.stdout
        };
        git(&["init", "-q"]);
        std::fs::write(dir.path().join("old"), "original").unwrap();
        git(&["add", "old"]);
        git(&[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.org",
            "commit",
            "-qm",
            "base",
        ]);
        git(&["mv", "old", "new"]);
        std::fs::write(dir.path().join("new"), "edited").unwrap();
        if recreate {
            std::fs::write(dir.path().join("old"), "unrelated").unwrap();
        }
        let client = replace(None, Some(dir.path().into()))
            .await
            .unwrap()
            .unwrap()
            .client;
        let status = client.git_status().await.unwrap();
        let file = status.iter().find(|f| f.path == "new").unwrap();
        let paths = |code| index_paths(&file.path, file.original_path.as_deref(), code);
        assert_eq!(paths(file.index), ["new", "old"]);
        client.git_stage(paths(file.worktree)).await.unwrap();
        assert_eq!(git(&["ls-files"]), b"new\n");
        assert_eq!(git(&["show", ":new"]), b"edited");
        client.shutdown().await.unwrap();
    }
}

#[test]
fn edits_during_reads_and_own_save_notifications_are_safe() {
    use crate::workspace::{DiskChange::*, disk_change};
    assert_eq!(disk_change("base", "base", "new"), Reload);
    assert_eq!(disk_change("base", "mine", "new"), Conflict);
    assert_eq!(disk_change("base", "new", "new"), MatchesEditor);
    assert_eq!(disk_change("saved", "typed after save", "saved"), Unchanged);
}

#[test]
fn preview_resolves_relative_urls_without_leaving_workspace() {
    use crate::model::markdown::local_image;
    assert_eq!(
        local_image("a/b.md", "../photos/a%20b.png#v").as_deref(),
        Some("photos/a b.png")
    );
    for url in [
        "../../outside.png",
        "%2E%2E/%2E%2E/file",
        "/abs",
        "file:///a",
        "C:%5Cimage",
        "https://example.org",
    ] {
        assert_eq!(local_image("a/b.md", url), None);
    }
}

#[tokio::test]
async fn changes_from_another_client_reach_the_ui_subscription() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_owned();
    let mut ui = replace(None, Some(root.clone())).await.unwrap().unwrap();
    let other = replace(None, Some(root)).await.unwrap().unwrap();
    other
        .client
        .write_text_file("changed.md", "日本語")
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let event = ui.changes.recv().await.unwrap();
            if event.is_full_reload() || event.paths.iter().any(|p| p == "changed.md") {
                break;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(
        ui.client.read_text_file("changed.md").await.unwrap(),
        "日本語"
    );
    ui.client.shutdown().await.unwrap();
    other.client.shutdown().await.unwrap();
}

#[tokio::test]
async fn switch_disconnects_previous_subscription_and_isolates_files() {
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let mut old = replace(None, Some(first.path().into()))
        .await
        .unwrap()
        .unwrap();
    old.client.write_text_file("a.md", "first").await.unwrap();
    let next = replace(Some(old.client), Some(second.path().into()))
        .await
        .unwrap()
        .unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        while !matches!(old.changes.recv().await, Err(RecvError::Closed)) {}
    })
    .await
    .expect("previous subscription still active");
    assert!(next.client.list_dir(".").await.unwrap().is_empty());
    assert!(replace(Some(next.client), None).await.unwrap().is_none());
}

#[tokio::test]
async fn missing_folder_is_not_opened() {
    let dir = tempfile::tempdir().unwrap();
    assert!(
        replace(None, Some(dir.path().join("missing")))
            .await
            .is_err()
    );
}
