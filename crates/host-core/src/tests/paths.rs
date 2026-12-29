// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! Workspace path validation and link resolution tests.

use std::fs;
use std::path::Path;

use acpit_protocol::ErrorCode;
use tempfile::tempdir;

use crate::paths::WorkspacePaths;

fn workspace() -> (tempfile::TempDir, WorkspacePaths) {
    let dir = tempdir().expect("tempdir");
    let paths = WorkspacePaths::new(dir.path()).expect("workspace");
    (dir, paths)
}

#[cfg(windows)]
fn make_dir_link(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::windows::fs::symlink_dir(target, link)
}

#[cfg(not(windows))]
fn make_dir_link(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(windows)]
fn make_file_link(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::windows::fs::symlink_file(target, link)
}

#[cfg(not(windows))]
fn make_file_link(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(windows)]
fn make_junction(target: &Path, link: &Path) -> std::io::Result<()> {
    let status = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(std::io::Error::other("mklink /J failed"))
    }
}

#[test]
fn root_must_be_existing_directory() {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("file.txt");
    fs::write(&file, "x").unwrap();
    let err = WorkspacePaths::new(&file).expect_err("file root");
    assert_eq!(err.code, ErrorCode::InvalidPath);
    let err = WorkspacePaths::new(&dir.path().join("missing")).expect_err("missing root");
    assert_eq!(err.code, ErrorCode::NotFound);
    let paths = WorkspacePaths::new(dir.path()).expect("dir root");
    assert_eq!(paths.resolve_existing(".").unwrap(), paths.root());
}

#[test]
fn rejects_invalid_relative_paths() {
    let backslash_path = format!("a{}b", char::from(92));
    let nul_path = format!("a{}b", char::from(0));
    let invalid = [
        "",
        "/absolute",
        "C:/drive",
        "C:relative",
        "//server/share",
        backslash_path.as_str(),
        nul_path.as_str(),
        "..",
        "../escape",
        "a/../b",
        "a/./b",
        "./a",
        "a//b",
        "a/",
        ".",
    ];
    for path in invalid {
        if path == "." {
            assert!(WorkspacePaths::parse_relative(path).unwrap().is_empty());
            continue;
        }
        let err = WorkspacePaths::parse_relative(path).expect_err(path);
        assert_eq!(err.code, ErrorCode::InvalidPath, "path: {path}");
    }
    assert_eq!(
        WorkspacePaths::parse_relative("a/b/c.txt").unwrap(),
        vec!["a", "b", "c.txt"]
    );
}

#[test]
fn resolves_existing_files_and_rejects_escapes() {
    let (dir, paths) = workspace();
    fs::write(dir.path().join("a.txt"), "data").unwrap();
    assert_eq!(
        paths.resolve_existing("a.txt").unwrap(),
        paths.root().join("a.txt")
    );
    assert_eq!(
        paths.resolve_existing("missing.txt").unwrap_err().code,
        ErrorCode::NotFound
    );
}

#[test]
fn internal_links_are_followed_external_links_rejected() {
    let (dir, paths) = workspace();
    let outside = tempdir().expect("outside");
    fs::write(outside.path().join("secret.txt"), "secret").unwrap();
    fs::create_dir(dir.path().join("real")).unwrap();
    fs::write(dir.path().join("real/file.txt"), "inside").unwrap();
    make_dir_link(&dir.path().join("real"), &dir.path().join("inside-link")).unwrap();
    make_file_link(
        &outside.path().join("secret.txt"),
        &dir.path().join("outside-link.txt"),
    )
    .unwrap();
    make_dir_link(outside.path(), &dir.path().join("outside-dir")).unwrap();

    // Internal link resolves to the real target.
    let resolved = paths.resolve_existing("inside-link/file.txt").unwrap();
    assert_eq!(resolved, paths.root().join("real").join("file.txt"));

    // External file link and directory link are rejected.
    assert_eq!(
        paths.resolve_existing("outside-link.txt").unwrap_err().code,
        ErrorCode::InvalidPath
    );
    assert_eq!(
        paths.resolve_dir("outside-dir").unwrap_err().code,
        ErrorCode::InvalidPath
    );
    // Writing through an external link must not create anything outside.
    assert_eq!(
        paths
            .resolve_for_write("outside-dir/new.txt")
            .unwrap_err()
            .code,
        ErrorCode::InvalidPath
    );
    assert!(!outside.path().join("new.txt").exists());
}

#[cfg(windows)]
#[test]
fn windows_junctions_are_bounded_like_links() {
    let (dir, paths) = workspace();
    let outside = tempdir().expect("outside");
    fs::create_dir(dir.path().join("target")).unwrap();
    fs::write(dir.path().join("target/inside.txt"), "ok").unwrap();
    make_junction(&dir.path().join("target"), &dir.path().join("junction"))
        .expect("create junction");
    let resolved = paths.resolve_existing("junction/inside.txt").unwrap();
    assert_eq!(resolved, paths.root().join("target").join("inside.txt"));

    make_junction(outside.path(), &dir.path().join("outside-junction"))
        .expect("create outside junction");
    assert_eq!(
        paths.resolve_existing("outside-junction").unwrap_err().code,
        ErrorCode::InvalidPath
    );
    assert_eq!(
        paths
            .resolve_for_write("outside-junction/new/file.txt")
            .unwrap_err()
            .code,
        ErrorCode::InvalidPath
    );
    assert!(!outside.path().join("new").exists());
}

#[test]
fn write_resolution_creates_missing_parents_and_rejects_broken_links() {
    let (dir, paths) = workspace();
    let target = paths.resolve_for_write("new/nested/file.txt").unwrap();
    assert!(paths.root().join("new/nested").is_dir());
    assert_eq!(
        target,
        paths.root().join("new").join("nested").join("file.txt")
    );
    assert_eq!(
        paths.resolve_for_write(".").unwrap_err().code,
        ErrorCode::InvalidPath
    );
    let err = paths
        .resolve_for_write("new/nested")
        .expect_err("directory target");
    assert_eq!(err.code, ErrorCode::InvalidPath);

    // Broken link is never treated as a not-yet-created file.
    let missing = dir.path().join("missing-target.txt");
    make_file_link(&missing, &dir.path().join("dangling.txt")).unwrap();
    let err = paths.resolve_for_write("dangling.txt").unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidPath);
    assert!(!missing.exists());
}

#[test]
fn relative_posix_conversion() {
    let (dir, paths) = workspace();
    assert_eq!(
        paths
            .relative_posix(&dir.path().canonicalize().unwrap().join("a").join("b.txt"))
            .as_deref(),
        Some("a/b.txt")
    );
    assert_eq!(paths.relative_posix(paths.root()).as_deref(), Some(""));
    let outside = tempdir().unwrap();
    assert!(paths.relative_posix(outside.path()).is_none());
}
