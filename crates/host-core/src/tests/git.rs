// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! Git engine tests with isolated repository configuration.

use std::fs;
use std::path::Path;
use std::process::Command;

use acpit_protocol::ErrorCode;
use tempfile::tempdir;

use crate::HostCore;

fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .expect("run git");
    assert!(
        output.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).to_string()
}

fn init_repo(dir: &Path) {
    git(dir, &["init", "-q", "-b", "main"]);
    git(dir, &["config", "user.email", "test@example.com"]);
    git(dir, &["config", "user.name", "Test User"]);
    git(dir, &["config", "commit.gpgsign", "false"]);
    git(dir, &["config", "core.autocrlf", "false"]);
    git(dir, &["config", "core.quotepath", "false"]);
    let hooks = dir.join("no-hooks");
    fs::create_dir_all(&hooks).unwrap();
    git(dir, &["config", "core.hooksPath", hooks.to_str().unwrap()]);
}

fn commit_all(dir: &Path, message: &str) {
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", message]);
}

fn setup_repo() -> (tempfile::TempDir, std::path::PathBuf) {
    let root = tempdir().unwrap();
    let repo = root.path().to_path_buf();
    init_repo(&repo);
    fs::write(repo.join("tracked.txt"), "line1\n").unwrap();
    let nested = repo.join("sub");
    fs::create_dir_all(&nested).unwrap();
    fs::write(nested.join("inside.txt"), "inside\n").unwrap();
    fs::write(nested.join("other.txt"), "other\n").unwrap();
    commit_all(&repo, "initial");
    (root, repo)
}

#[tokio::test]
async fn status_reports_added_modified_deleted_and_renamed() {
    let (root, repo) = setup_repo();
    let host = HostCore::new(&repo).unwrap();
    assert!(host.git_status().await.unwrap().is_empty());

    fs::write(repo.join("tracked.txt"), "changed\n").unwrap();
    fs::write(repo.join("new file.txt"), "new").unwrap();
    fs::write(repo.join("日本語 ファイル.txt"), "jp").unwrap();
    git(&repo, &["mv", "sub/inside.txt", "sub/renamed.txt"]);

    let status = host.git_status().await.unwrap();
    let find = |path: &str| status.iter().find(|entry| entry.path == path).unwrap();
    assert_eq!(find("tracked.txt").index, ' ');
    assert_eq!(find("tracked.txt").worktree, 'M');
    assert_eq!(find("new file.txt").index, '?');
    assert_eq!(find("new file.txt").worktree, '?');
    assert_eq!(find("日本語 ファイル.txt").index, '?');
    let renamed = find("sub/renamed.txt");
    assert_eq!(renamed.index, 'R');
    assert_eq!(renamed.original_path.as_deref(), Some("sub/inside.txt"));

    fs::remove_file(repo.join("tracked.txt")).unwrap();
    let status = host.git_status().await.unwrap();
    let deleted = status
        .iter()
        .find(|entry| entry.path == "tracked.txt")
        .unwrap();
    assert_eq!(deleted.worktree, 'D');
    drop(root);
}

#[tokio::test]
async fn status_from_subdirectory_translates_paths_and_hides_outside_source() {
    let (root, repo) = setup_repo();
    fs::write(repo.join("outside.txt"), "outside\n").unwrap();
    commit_all(&repo, "outside file");
    git(&repo, &["mv", "outside.txt", "sub/moved-in.txt"]);
    let sub = repo.join("sub");
    let host = HostCore::new(&sub).unwrap();
    let status = host.git_status().await.unwrap();
    let moved = status
        .iter()
        .find(|entry| entry.path == "moved-in.txt")
        .expect("moved file inside workspace");
    assert_eq!(moved.index, 'A');
    assert!(
        moved.original_path.is_none(),
        "outside source must not leak"
    );
    drop(root);
}

#[tokio::test]
async fn stage_and_diff_are_scoped_to_workspace() {
    let (root, repo) = setup_repo();
    fs::write(repo.join("outside.txt"), "outside\n").unwrap();
    let sub = repo.join("sub");
    let host = HostCore::new(&sub).unwrap();

    fs::write(sub.join("inside.txt"), "inside changed\n").unwrap();
    fs::write(sub.join("other.txt"), "other changed\n").unwrap();
    fs::write(repo.join("outside.txt"), "outside changed\n").unwrap();

    let unstaged = host.git_diff(None, false).await.unwrap();
    assert!(unstaged.contains("inside changed"));
    assert!(!unstaged.contains("outside changed"));

    let scoped = host
        .git_diff(Some("other.txt".to_string()).as_deref(), false)
        .await
        .unwrap();
    assert!(scoped.contains("other.txt"));
    assert!(!scoped.contains("inside.txt"));

    host.git_stage(vec!["inside.txt".to_string(), "other.txt".to_string()])
        .await
        .unwrap();
    let staged = host.git_diff(None, true).await.unwrap();
    assert!(staged.contains("inside changed"));
    assert!(staged.contains("other changed"));

    // Outside file remains unstaged in the repository index.
    let staged_outside = git(&repo, &["diff", "--cached", "--name-only"]);
    assert!(staged_outside.contains("sub/inside.txt"));
    assert!(!staged_outside.contains("outside.txt"));

    // Invalid and empty inputs are rejected.
    assert_eq!(
        host.git_stage(vec![]).await.unwrap_err().code,
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        host.git_stage(vec!["../outside.txt".to_string()])
            .await
            .unwrap_err()
            .code,
        ErrorCode::InvalidPath
    );
    assert_eq!(
        host.git_diff(Some("../outside.txt"), false)
            .await
            .unwrap_err()
            .code,
        ErrorCode::InvalidPath
    );
    drop(root);
}

#[tokio::test]
async fn commit_succeeds_for_workspace_changes_only() {
    let (root, repo) = setup_repo();
    let sub = repo.join("sub");
    let host = HostCore::new(&sub).unwrap();
    fs::write(sub.join("inside.txt"), "updated\n").unwrap();
    fs::write(sub.join("added.txt"), "added\n").unwrap();
    host.git_stage(vec!["inside.txt".to_string(), "added.txt".to_string()])
        .await
        .unwrap();
    host.git_commit("workspace change").await.unwrap();
    let log = git(&repo, &["log", "-1", "--pretty=%s"]);
    assert_eq!(log.trim(), "workspace change");
    let files = git(&repo, &["show", "--name-only", "--pretty=", "HEAD"]);
    assert!(files.contains("sub/inside.txt"));
    assert!(files.contains("sub/added.txt"));
    assert!(!files.contains("outside.txt"));

    // Empty message is rejected.
    assert_eq!(
        host.git_commit("").await.unwrap_err().code,
        ErrorCode::InvalidArgument
    );
    drop(root);
}

#[tokio::test]
async fn commit_refuses_staged_changes_outside_workspace() {
    let (root, repo) = setup_repo();
    fs::write(repo.join("outside.txt"), "outside\n").unwrap();
    commit_all(&repo, "outside");
    let sub = repo.join("sub");
    let host = HostCore::new(&sub).unwrap();
    let head_before = git(&repo, &["rev-parse", "HEAD"]);

    fs::write(sub.join("inside.txt"), "inside change\n").unwrap();
    fs::write(repo.join("outside.txt"), "outside change\n").unwrap();
    host.git_stage(vec!["inside.txt".to_string()])
        .await
        .unwrap();
    git(&repo, &["add", "outside.txt"]);

    let err = host.git_commit("should fail").await.unwrap_err();
    assert_eq!(err.code, ErrorCode::Conflict);
    assert_eq!(git(&repo, &["rev-parse", "HEAD"]), head_before);
    // Index untouched: both changes remain staged.
    let staged = git(&repo, &["diff", "--cached", "--name-only"]);
    assert!(staged.contains("sub/inside.txt"));
    assert!(staged.contains("outside.txt"));
    drop(root);
}

#[tokio::test]
async fn commit_refuses_staged_rename_out_of_workspace() {
    let (root, repo) = setup_repo();
    fs::write(repo.join("outside.txt"), "outside\n").unwrap();
    commit_all(&repo, "outside");
    git(&repo, &["mv", "outside.txt", "sub/imported.txt"]);
    let sub = repo.join("sub");
    let host = HostCore::new(&sub).unwrap();
    let head_before = git(&repo, &["rev-parse", "HEAD"]);
    let err = host.git_commit("rename from outside").await.unwrap_err();
    assert_eq!(err.code, ErrorCode::Conflict);
    assert_eq!(git(&repo, &["rev-parse", "HEAD"]), head_before);
    drop(root);
}

#[tokio::test]
async fn diff_over_limit_is_rejected_and_process_reclaimed() {
    let (root, repo) = setup_repo();
    let host = HostCore::new(&repo).unwrap();
    let big = "x".repeat(10 * 1024 * 1024);
    fs::write(repo.join("tracked.txt"), &big).unwrap();
    let err = host.git_diff(None, false).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::PayloadTooLarge);
    drop(root);
}

#[tokio::test]
async fn non_repository_reports_git_error() {
    let dir = tempdir().unwrap();
    let host = HostCore::new(dir.path()).unwrap();
    let err = host.git_status().await.unwrap_err();
    assert_eq!(err.code, ErrorCode::Git);
}
