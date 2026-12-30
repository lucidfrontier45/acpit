// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! Filesystem operation tests.

use std::fs;
use std::sync::Arc;

use acpit_protocol::{ErrorCode, MAX_BINARY_SIZE, MAX_TEXT_SIZE};
use tempfile::tempdir;

#[cfg(unix)]
use crate::fs::create_temp_file;
use crate::fs::{
    TEMP_NAME_ATTEMPTS, list_dir, read_binary_file, read_text_file, write_atomic,
    write_atomic_with, write_text_file,
};
use crate::paths::WorkspacePaths;

fn workspace() -> (tempfile::TempDir, Arc<WorkspacePaths>) {
    let dir = tempdir().expect("tempdir");
    let paths = Arc::new(WorkspacePaths::new(dir.path()).expect("workspace"));
    (dir, paths)
}

#[tokio::test]
async fn list_dir_applies_ignore_hidden_and_sorting() {
    let (dir, paths) = workspace();
    // Presence of .git makes the ignore crate apply .gitignore rules.
    fs::create_dir(dir.path().join(".git")).unwrap();
    fs::write(dir.path().join(".gitignore"), "ignored.txt\n").unwrap();
    fs::write(dir.path().join("ignored.txt"), "x").unwrap();
    fs::write(dir.path().join(".hidden"), "x").unwrap();
    fs::create_dir(dir.path().join("zeta")).unwrap();
    fs::create_dir(dir.path().join("alpha")).unwrap();
    fs::write(dir.path().join("alpha/deep.txt"), "deep").unwrap();
    fs::write(dir.path().join("b.txt"), "bb").unwrap();
    fs::write(dir.path().join("a.txt"), "a").unwrap();

    let entries = list_dir(paths.clone(), ".".to_string()).await.unwrap();
    let names: Vec<&str> = entries.iter().map(|entry| entry.name.as_str()).collect();
    assert_eq!(names, vec!["alpha", "zeta", "a.txt", "b.txt"]);
    assert!(entries[0].is_dir);
    assert_eq!(entries[0].size, 0);
    let a = entries.iter().find(|entry| entry.name == "a.txt").unwrap();
    assert_eq!(a.path, "a.txt");
    assert_eq!(a.size, 1);
    assert!(!a.is_symlink);

    // Subdirectory listing yields workspace-relative paths.
    let sub = list_dir(paths.clone(), "alpha".to_string()).await.unwrap();
    assert_eq!(sub.len(), 1);
    assert_eq!(sub[0].path, "alpha/deep.txt");

    // Invalid root paths are rejected.
    let err = list_dir(paths.clone(), "../".to_string())
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidPath);
    let err = list_dir(paths.clone(), "missing".to_string())
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::NotFound);
}

#[tokio::test]
async fn list_dir_reports_links_without_traversing_external_targets() {
    let (dir, paths) = workspace();
    let outside = tempdir().unwrap();
    fs::write(outside.path().join("secret.txt"), "secret").unwrap();
    #[cfg(windows)]
    {
        std::os::windows::fs::symlink_dir(outside.path(), dir.path().join("ext")).unwrap();
        std::os::windows::fs::symlink_file(
            outside.path().join("secret.txt"),
            dir.path().join("ext-file"),
        )
        .unwrap();
    }
    #[cfg(not(windows))]
    {
        std::os::unix::fs::symlink(outside.path(), &dir.path().join("ext")).unwrap();
        std::os::unix::fs::symlink(
            outside.path().join("secret.txt"),
            &dir.path().join("ext-file"),
        )
        .unwrap();
    }
    let entries = list_dir(paths.clone(), ".".to_string()).await.unwrap();
    let ext = entries.iter().find(|entry| entry.name == "ext").unwrap();
    assert!(ext.is_symlink);
    let ext_file = entries
        .iter()
        .find(|entry| entry.name == "ext-file")
        .unwrap();
    assert!(ext_file.is_symlink);
    assert!(!ext_file.is_dir);
    // Traversing the external link directory is rejected.
    let err = list_dir(paths.clone(), "ext".to_string())
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidPath);
}

#[tokio::test]
async fn write_then_read_roundtrip_and_nested_creation() {
    let (dir, paths) = workspace();
    write_text_file(
        paths.clone(),
        "nested/dir/hello.txt".to_string(),
        "こんにちは".to_string(),
    )
    .await
    .unwrap();
    assert!(dir.path().join("nested/dir/hello.txt").is_file());
    let text = read_text_file(paths.clone(), "nested/dir/hello.txt".to_string())
        .await
        .unwrap();
    assert_eq!(text, "こんにちは");

    write_text_file(
        paths.clone(),
        "nested/dir/hello.txt".to_string(),
        "updated".to_string(),
    )
    .await
    .unwrap();
    let text = read_text_file(paths.clone(), "nested/dir/hello.txt".to_string())
        .await
        .unwrap();
    assert_eq!(text, "updated");
}

#[tokio::test]
async fn non_utf8_text_is_rejected_and_binary_is_returned() {
    let (dir, paths) = workspace();
    fs::write(dir.path().join("raw.bin"), [0xff, 0xfe, 0x00, 0x01]).unwrap();
    let err = read_text_file(paths.clone(), "raw.bin".to_string())
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidEncoding);
    let bytes = read_binary_file(paths.clone(), "raw.bin".to_string())
        .await
        .unwrap();
    assert_eq!(bytes, vec![0xff, 0xfe, 0x00, 0x01]);
}

#[tokio::test]
async fn text_and_binary_limits_are_inclusive() {
    let (dir, paths) = workspace();
    let text_at = "a".repeat(MAX_TEXT_SIZE);
    write_text_file(paths.clone(), "exact.txt".to_string(), text_at.clone())
        .await
        .unwrap();
    assert_eq!(
        read_text_file(paths.clone(), "exact.txt".to_string())
            .await
            .unwrap()
            .len(),
        MAX_TEXT_SIZE
    );

    // Write over the limit is rejected before any file operation happens.
    let text_over = "a".repeat(MAX_TEXT_SIZE + 1);
    let err = write_text_file(paths.clone(), "../escape.txt".to_string(), text_over)
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::PayloadTooLarge);

    // Read over the limit: write directly to disk to bypass the write guard.
    fs::write(
        dir.path().join("too-big.txt"),
        "a".repeat(MAX_TEXT_SIZE + 1),
    )
    .unwrap();
    let err = read_text_file(paths.clone(), "too-big.txt".to_string())
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::PayloadTooLarge);

    let binary_at = vec![7u8; MAX_BINARY_SIZE];
    fs::write(dir.path().join("exact.bin"), &binary_at).unwrap();
    assert_eq!(
        read_binary_file(paths.clone(), "exact.bin".to_string())
            .await
            .unwrap()
            .len(),
        MAX_BINARY_SIZE
    );
    let binary_over = vec![7u8; MAX_BINARY_SIZE + 1];
    fs::write(dir.path().join("over.bin"), &binary_over).unwrap();
    let err = read_binary_file(paths.clone(), "over.bin".to_string())
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::PayloadTooLarge);
}

#[tokio::test]
async fn writing_through_internal_link_updates_target_and_keeps_link() {
    let (dir, paths) = workspace();
    fs::write(dir.path().join("target.txt"), "old").unwrap();
    #[cfg(windows)]
    std::os::windows::fs::symlink_file(dir.path().join("target.txt"), dir.path().join("link.txt"))
        .unwrap();
    #[cfg(not(windows))]
    std::os::unix::fs::symlink(dir.path().join("target.txt"), dir.path().join("link.txt")).unwrap();
    write_text_file(paths.clone(), "link.txt".to_string(), "new".to_string())
        .await
        .unwrap();
    assert_eq!(
        fs::read_to_string(dir.path().join("target.txt")).unwrap(),
        "new"
    );
    assert!(
        fs::symlink_metadata(dir.path().join("link.txt"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert!(fs::read_link(dir.path().join("link.txt")).is_ok());
}

#[cfg(unix)]
#[tokio::test]
async fn replacement_preserves_permissions() {
    use std::os::unix::fs::PermissionsExt;
    let (dir, paths) = workspace();
    let file = dir.path().join("mode.txt");
    fs::write(&file, "old").unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();
    write_text_file(paths.clone(), "mode.txt".to_string(), "new".to_string())
        .await
        .unwrap();
    let mode = fs::metadata(&file).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o640);
    assert_eq!(fs::read_to_string(&file).unwrap(), "new");
}

#[cfg(unix)]
#[tokio::test]
async fn temporary_files_start_owner_only_when_replacing() {
    use std::os::unix::fs::PermissionsExt;
    let (dir, _paths) = workspace();

    // A file holding existing private content must never be group/world readable, even
    // under a permissive umask.
    let replacing = dir.path().join(".acpit-tmp-replacing");
    create_temp_file(&replacing, true).unwrap();
    let mode = fs::metadata(&replacing).unwrap().permissions().mode();
    assert_eq!(
        mode & 0o077,
        0,
        "temporary for an existing file leaked access"
    );

    // New files keep the platform default so they match what a plain create would produce.
    let reference = dir.path().join("reference.txt");
    fs::write(&reference, "x").unwrap();
    let expected = fs::metadata(&reference).unwrap().permissions().mode() & 0o777;
    let creating = dir.path().join(".acpit-tmp-creating");
    create_temp_file(&creating, false).unwrap();
    let mode = fs::metadata(&creating).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, expected);

    // Existing private content stays private after a replacement round trip.
    let (dir, paths) = workspace();
    let file = dir.path().join("secret.txt");
    fs::write(&file, "old").unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    write_text_file(paths.clone(), "secret.txt".to_string(), "new".to_string())
        .await
        .unwrap();
    let mode = fs::metadata(&file).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
}

#[test]
fn temp_name_collision_never_touches_the_occupying_file() {
    let (dir, _paths) = workspace();
    let target = dir.path().join("target.txt");
    fs::write(&target, "original").unwrap();
    let stale = dir.path().join(".acpit-tmp-stale");
    fs::write(&stale, "keep me").unwrap();

    let mut attempts = 0;
    let err = write_atomic_with(&target, b"new", || {
        attempts += 1;
        stale.clone()
    })
    .expect_err("an occupied temporary name must not be reused");
    assert_eq!(err.code, ErrorCode::Io);
    assert_eq!(attempts, TEMP_NAME_ATTEMPTS);
    assert_eq!(fs::read_to_string(&stale).unwrap(), "keep me");
    assert_eq!(fs::read_to_string(&target).unwrap(), "original");
}

#[test]
fn temp_name_collision_retries_with_the_next_name() {
    let (dir, _paths) = workspace();
    let target = dir.path().join("target.txt");
    fs::write(&target, "original").unwrap();
    let stale = dir.path().join(".acpit-tmp-stale");
    fs::write(&stale, "keep me").unwrap();
    let fresh = dir.path().join(".acpit-tmp-fresh");

    let mut calls = 0;
    write_atomic_with(&target, b"new", || {
        calls += 1;
        if calls == 1 {
            stale.clone()
        } else {
            fresh.clone()
        }
    })
    .unwrap();
    assert_eq!(calls, 2);
    assert_eq!(fs::read_to_string(&stale).unwrap(), "keep me");
    assert_eq!(fs::read_to_string(&target).unwrap(), "new");
    assert!(!fresh.exists(), "temporary file left behind");
}

#[cfg(windows)]
#[tokio::test]
async fn replacement_preserves_readonly_attribute() {
    let (dir, paths) = workspace();
    let file = dir.path().join("ro.txt");
    fs::write(&file, "old").unwrap();
    let mut perms = fs::metadata(&file).unwrap().permissions();
    perms.set_readonly(true);
    fs::set_permissions(&file, perms).unwrap();
    write_text_file(paths.clone(), "ro.txt".to_string(), "new".to_string())
        .await
        .unwrap();
    assert!(fs::metadata(&file).unwrap().permissions().readonly());
    assert_eq!(fs::read_to_string(&file).unwrap(), "new");
}

#[test]
fn failed_replacement_keeps_original_and_cleans_temp_files() {
    let (dir, paths) = workspace();
    let target_dir = dir.path().join("target-dir");
    fs::create_dir(&target_dir).unwrap();
    fs::write(dir.path().join("keep.txt"), "original").unwrap();

    // Replacing a directory path must fail and leave no temporary files behind.
    let err = write_atomic(&paths.root().join("target-dir"), b"data").expect_err("must fail");
    assert!(matches!(err.code, ErrorCode::InvalidPath | ErrorCode::Io));
    assert!(target_dir.is_dir());
    assert_eq!(
        fs::read_to_string(dir.path().join("keep.txt")).unwrap(),
        "original"
    );
    let leftovers: Vec<_> = fs::read_dir(dir.path())
        .unwrap()
        .filter_map(|entry| entry.ok())
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with(".acpit-tmp-")
        })
        .collect();
    assert!(leftovers.is_empty(), "temporary files left behind");

    // Existing file content untouched when the target path cannot be replaced.
    let err = write_atomic(&target_dir, b"data");
    assert!(err.is_err());
}
