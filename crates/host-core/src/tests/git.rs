// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! Git engine tests with isolated repository configuration.

use std::fs;
use std::path::Path;
use std::process::Command;

use acpit_protocol::{ErrorCode, MAX_GIT_DIFF_SIZE};
use tempfile::tempdir;

use crate::HostCore;
use crate::git::{GitEngine, strip_line_ending};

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
async fn unstage_before_initial_commit_preserves_files_and_outside_index() {
    let root = tempdir().unwrap();
    init_repo(root.path());
    let sub = root.path().join("sub");
    fs::create_dir(&sub).unwrap();
    fs::write(sub.join("inside.txt"), "keep me").unwrap();
    fs::write(root.path().join("outside.txt"), "outside").unwrap();
    git(root.path(), &["add", "-A"]);
    let host = HostCore::new(&sub).unwrap();
    assert_eq!(
        host.git_unstage(vec![]).await.unwrap_err().code,
        ErrorCode::InvalidArgument
    );
    host.git_unstage(vec!["inside.txt".into()]).await.unwrap();
    assert_eq!(git(root.path(), &["ls-files"]).trim(), "outside.txt");
    assert_eq!(
        fs::read_to_string(sub.join("inside.txt")).unwrap(),
        "keep me"
    );
    host.shutdown().await.unwrap();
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
async fn commit_check_is_not_fooled_by_diff_relative_configuration() {
    let (root, repo) = setup_repo();
    fs::write(repo.join("outside.txt"), "outside\n").unwrap();
    commit_all(&repo, "outside");
    // A user configuration that limits diffs to the current directory would hide the
    // outside path from a plain inspection.
    git(&repo, &["config", "diff.relative", "true"]);
    let sub = repo.join("sub");
    let host = HostCore::new(&sub).unwrap();
    let head_before = git(&repo, &["rev-parse", "HEAD"]);

    fs::write(repo.join("outside.txt"), "outside change\n").unwrap();
    git(&repo, &["add", "outside.txt"]);
    let plain = Command::new("git")
        .current_dir(&sub)
        .args(["diff", "--cached", "--name-only", "--no-renames", "-z"])
        .output()
        .unwrap();
    assert!(
        plain.stdout.is_empty(),
        "diff.relative must hide the outside path for this test to be meaningful"
    );

    let err = host.git_commit("should fail").await.unwrap_err();
    assert_eq!(err.code, ErrorCode::Conflict);
    assert_eq!(git(&repo, &["rev-parse", "HEAD"]), head_before);
    let staged = git(&repo, &["diff", "--cached", "--name-only"]);
    assert_eq!(staged.trim(), "outside.txt", "index must be untouched");
    drop(root);
}

#[tokio::test]
async fn commit_check_lists_staged_gitlinks_regardless_of_configuration() {
    let (root, repo) = setup_repo();
    // A gitlink at the repository root, outside the workspace, staged via the index so no
    // submodule checkout is needed.
    let head = git(&repo, &["rev-parse", "HEAD"]);
    let sha = head.trim();
    git(
        &repo,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("160000,{sha},other"),
        ],
    );
    // Both the generic and the per-submodule setting would hide it from the inspection.
    git(&repo, &["config", "diff.ignoreSubmodules", "all"]);
    git(&repo, &["config", "submodule.other.ignore", "all"]);
    let sub = repo.join("sub");
    let host = HostCore::new(&sub).unwrap();
    let head_before = git(&repo, &["rev-parse", "HEAD"]);

    fs::write(sub.join("inside.txt"), "inside change\n").unwrap();
    host.git_stage(vec!["inside.txt".to_string()])
        .await
        .unwrap();
    let plain = Command::new("git")
        .current_dir(&sub)
        .args([
            "diff",
            "--cached",
            "--name-only",
            "--no-renames",
            "--no-relative",
            "-z",
        ])
        .output()
        .unwrap();
    assert!(
        !plain
            .stdout
            .split(|byte| *byte == 0)
            .any(|token| token == b"other"),
        "the configuration must hide the gitlink for this test to be meaningful"
    );

    let err = host.git_commit("should fail").await.unwrap_err();
    assert_eq!(err.code, ErrorCode::Conflict);
    assert_eq!(git(&repo, &["rev-parse", "HEAD"]), head_before);
    let staged = git(
        &repo,
        &[
            "diff",
            "--cached",
            "--name-only",
            "--ignore-submodules=none",
        ],
    );
    let staged: Vec<&str> = staged.lines().collect();
    assert!(staged.contains(&"sub/inside.txt"), "index: {staged:?}");
    assert!(staged.contains(&"other"), "index: {staged:?}");
    drop(root);
}

#[tokio::test]
async fn commit_check_keeps_leading_whitespace_in_the_workspace_prefix() {
    let root = tempdir().unwrap();
    let repo = root.path();
    init_repo(repo);
    // Sibling directories whose names differ only in leading whitespace.
    let spaced = repo.join(" sub");
    let sibling = repo.join("sub");
    fs::create_dir_all(&spaced).unwrap();
    fs::create_dir_all(&sibling).unwrap();
    fs::write(spaced.join("inside.txt"), "inside\n").unwrap();
    fs::write(sibling.join("outside.txt"), "outside\n").unwrap();
    commit_all(repo, "initial");
    let host = HostCore::new(&spaced).unwrap();
    let head_before = git(repo, &["rev-parse", "HEAD"]);

    // Git reports the prefix with its leading space; the guard must not trim it.
    let prefix = Command::new("git")
        .current_dir(&spaced)
        .args(["rev-parse", "--show-prefix"])
        .output()
        .unwrap();
    assert_eq!(prefix.stdout, b" sub/\n");

    // Only the sibling's file is staged: it is outside the workspace.
    fs::write(sibling.join("outside.txt"), "outside change\n").unwrap();
    git(repo, &["add", "sub/outside.txt"]);
    let err = host.git_commit("should fail").await.unwrap_err();
    assert_eq!(err.code, ErrorCode::Conflict);
    assert_eq!(git(repo, &["rev-parse", "HEAD"]), head_before);
    assert_eq!(
        git(repo, &["diff", "--cached", "--name-only"]).trim(),
        "sub/outside.txt",
        "index must be untouched"
    );

    // Status classifies by the same prefix: the workspace file is inside, the sibling is not.
    fs::write(spaced.join("inside.txt"), "inside change\n").unwrap();
    let status = host.git_status().await.unwrap();
    let paths: Vec<&str> = status.iter().map(|entry| entry.path.as_str()).collect();
    assert_eq!(paths, vec!["inside.txt"]);
    drop(root);
}

#[test]
fn workspace_prefix_helpers_compare_raw_bytes() {
    // Whitespace-only differences are significant, unlike with lossy string trimming.
    assert_eq!(
        GitEngine::strip_workspace_prefix(b" sub/", b" sub/inside.txt"),
        Some(&b"inside.txt"[..])
    );
    assert_eq!(
        GitEngine::strip_workspace_prefix(b" sub/", b"sub/outside.txt"),
        None
    );
    assert_eq!(GitEngine::strip_workspace_prefix(b"sub/", b"sub"), None);
    // Distinct invalid byte sequences alias under lossy UTF-8 but not as raw bytes.
    assert_eq!(
        GitEngine::strip_workspace_prefix(b"\xffsub/", b"\xffsub/inside.txt"),
        Some(&b"inside.txt"[..])
    );
    assert_eq!(
        GitEngine::strip_workspace_prefix(b"\xffsub/", b"\xfesub/outside.txt"),
        None
    );
    // Repository root workspace: every path is inside.
    assert_eq!(
        GitEngine::strip_workspace_prefix(b"", b"anything/at/all"),
        Some(&b"anything/at/all"[..])
    );

    assert_eq!(strip_line_ending(b"sub/\n"), b"sub/");
    assert_eq!(strip_line_ending(b" sub/\n"), b" sub/");
    assert_eq!(strip_line_ending(b"sub/\r\n"), b"sub/");
    assert_eq!(strip_line_ending(b"\n"), b"");
    // A CR that belongs to the name (before the separator) is kept.
    assert_eq!(strip_line_ending(b"a\r/\n"), b"a\r/");
    assert_eq!(strip_line_ending(b"sub/"), b"sub/");
}

#[tokio::test]
async fn shutdown_rejects_new_work_without_side_effects() {
    let root = tempdir().unwrap();
    let repo = root.path();
    init_repo(repo);
    fs::write(repo.join("tracked.txt"), "line1\n").unwrap();
    commit_all(repo, "initial");
    let host = HostCore::new(repo).unwrap();
    host.shutdown().await.unwrap();
    let head_before = git(repo, &["rev-parse", "HEAD"]);

    // Writes are rejected before anything reaches the disk.
    assert_eq!(
        host.write_text_file("new.txt", "x").await.unwrap_err().code,
        ErrorCode::Cancelled
    );
    assert!(!repo.join("new.txt").exists());
    assert_eq!(
        host.write_text_file("tracked.txt", "changed")
            .await
            .unwrap_err()
            .code,
        ErrorCode::Cancelled
    );
    assert_eq!(
        fs::read_to_string(repo.join("tracked.txt")).unwrap(),
        "line1\n"
    );

    // Staging and committing leave the index and HEAD untouched.
    fs::write(repo.join("other.txt"), "other\n").unwrap();
    assert_eq!(
        host.git_stage(vec!["other.txt".to_string()])
            .await
            .unwrap_err()
            .code,
        ErrorCode::Cancelled
    );
    assert!(
        git(repo, &["diff", "--cached", "--name-only"])
            .trim()
            .is_empty()
    );
    assert_eq!(
        host.git_commit("nope").await.unwrap_err().code,
        ErrorCode::Cancelled
    );
    assert_eq!(git(repo, &["rev-parse", "HEAD"]), head_before);

    // Every other operation is gated the same way.
    assert_eq!(
        host.list_dir(".").await.unwrap_err().code,
        ErrorCode::Cancelled
    );
    assert_eq!(
        host.read_text_file("tracked.txt").await.unwrap_err().code,
        ErrorCode::Cancelled
    );
    assert_eq!(
        host.read_binary_file("tracked.txt").await.unwrap_err().code,
        ErrorCode::Cancelled
    );
    assert_eq!(
        host.subscribe_fs().await.unwrap_err().code,
        ErrorCode::Cancelled
    );
    assert_eq!(
        host.git_status().await.unwrap_err().code,
        ErrorCode::Cancelled
    );
    assert_eq!(
        host.git_diff(None, false).await.unwrap_err().code,
        ErrorCode::Cancelled
    );
    assert_eq!(
        host.term_input("missing", vec![b'x'])
            .await
            .unwrap_err()
            .code,
        ErrorCode::Cancelled
    );
    assert_eq!(
        host.term_resize("missing", 1, 1).await.unwrap_err().code,
        ErrorCode::Cancelled
    );
    assert_eq!(
        host.term_open(80, 24, None, None).await.unwrap_err().code,
        ErrorCode::Cancelled
    );
    // Cleanup paths stay exempt so late closes remain idempotent.
    assert_eq!(
        host.term_close("missing").await.unwrap_err().code,
        ErrorCode::NotFound
    );

    // The synchronous stop request used by Drop gates the same way.
    let host = HostCore::new(repo).unwrap();
    host.request_shutdown_sync();
    assert_eq!(
        host.write_text_file("new.txt", "x").await.unwrap_err().code,
        ErrorCode::Cancelled
    );
    assert!(!repo.join("new.txt").exists());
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
async fn diff_limit_counts_utf8_bytes_after_lossy_conversion() {
    let (root, repo) = setup_repo();
    let host = HostCore::new(&repo).unwrap();

    // Valid UTF-8 of a comparable size is accepted.
    let text = "a".repeat(3 * 1024 * 1024);
    fs::write(repo.join("tracked.txt"), &text).unwrap();
    let diff = host.git_diff(None, false).await.unwrap();
    assert!(diff.len() > 3 * 1024 * 1024 && diff.len() <= MAX_GIT_DIFF_SIZE);

    // ~3 MiB of raw non-UTF-8 text (no NUL bytes, so Git treats it as text) stays under
    // the raw limit but expands past it once each invalid byte becomes U+FFFD.
    let mut raw = Vec::new();
    while raw.len() < 3 * 1024 * 1024 {
        raw.extend_from_slice(&[0xFF; 4096]);
        raw.push(b'\n');
    }
    fs::write(repo.join("tracked.txt"), &raw).unwrap();
    let err = host.git_diff(None, false).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::PayloadTooLarge);
    drop(root);
}

#[test]
fn git_error_truncation_respects_character_boundaries() {
    // Place a three-byte character across the 4096-byte cut.
    let prefix = format!("git {} failed: ", "add");
    let stderr = format!(
        "{}{}",
        "a".repeat(4096 - prefix.len() - 2),
        "日本語".repeat(10)
    );
    let err = GitEngine::git_error("add", stderr.as_bytes());
    assert_eq!(err.code, ErrorCode::Git);
    assert_eq!(err.message.len(), 4096 - 2);
    assert!(err.message.starts_with(&prefix));

    // ASCII-only diagnostics are cut exactly at the limit; short ones pass through trimmed.
    let err = GitEngine::git_error("add", &vec![b'x'; 8192]);
    assert_eq!(err.message.len(), 4096);
    let err = GitEngine::git_error("add", b" fatal: boom \n");
    assert_eq!(err.message, "git add failed: fatal: boom");
}

#[tokio::test]
async fn non_repository_reports_git_error() {
    let dir = tempdir().unwrap();
    let host = HostCore::new(dir.path()).unwrap();
    let err = host.git_status().await.unwrap_err();
    assert_eq!(err.code, ErrorCode::Git);
}
