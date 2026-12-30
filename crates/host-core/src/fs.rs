// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! Blocking file operations wrapped for async use, plus filesystem watching.

mod watcher;

pub use watcher::WatcherManager;

use std::fs::{self, File};
use std::io::{ErrorKind, Read, Write};
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use acpit_protocol::{ErrorCode, FileEntry, MAX_BINARY_SIZE, MAX_TEXT_SIZE, RpcError, RpcResult};
use ignore::WalkBuilder;

use crate::paths::{WorkspacePaths, is_link_or_junction};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Temporary names to try before reporting that the target directory has no free name.
pub(crate) const TEMP_NAME_ATTEMPTS: usize = 64;

fn internal_error(message: impl Into<String>) -> RpcError {
    RpcError::new(ErrorCode::Internal, message)
}

async fn blocking<T, F>(f: F) -> RpcResult<T>
where
    T: Send + 'static,
    F: FnOnce() -> RpcResult<T> + Send + 'static,
{
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|err| internal_error(format!("blocking task failed: {err}")))?
}

/// List a directory, depth 1, excluding hidden files and Git-ignored entries.
pub async fn list_dir(paths: Arc<WorkspacePaths>, relative: String) -> RpcResult<Vec<FileEntry>> {
    blocking(move || list_dir_blocking(&paths, &relative)).await
}

fn list_dir_blocking(paths: &WorkspacePaths, relative: &str) -> RpcResult<Vec<FileEntry>> {
    let dir = paths.resolve_dir(relative)?;
    let mut builder = WalkBuilder::new(&dir);
    builder
        .max_depth(Some(1))
        .hidden(true)
        .parents(true)
        .ignore(false)
        .git_ignore(true)
        .git_global(false)
        .git_exclude(false)
        .require_git(true)
        .follow_links(false);

    let mut entries = Vec::new();
    for result in builder.build() {
        let entry = match result {
            Ok(entry) => entry,
            Err(err) => {
                tracing::debug!(error = %err, "skipping unreadable directory entry");
                continue;
            }
        };
        if entry.depth() == 0 {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(ToOwned::to_owned) else {
            continue;
        };
        let Some(rel) = paths.relative_posix(entry.path()) else {
            continue;
        };
        let meta = match fs::symlink_metadata(entry.path()) {
            Ok(meta) => meta,
            Err(_) => continue,
        };
        let is_symlink = is_link_or_junction(&meta);
        let (is_dir, size) = if is_symlink {
            match fs::metadata(entry.path()) {
                Ok(target) => {
                    let is_dir = target.is_dir();
                    (is_dir, if is_dir { 0 } else { target.len() })
                }
                Err(_) => (false, 0),
            }
        } else {
            let is_dir = meta.is_dir();
            (is_dir, if is_dir { 0 } else { meta.len() })
        };
        entries.push(FileEntry {
            name,
            path: rel,
            is_dir,
            is_symlink,
            size,
        });
    }
    entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.cmp(&b.name)));
    Ok(entries)
}

/// Read a UTF-8 text file within MAX_TEXT_SIZE.
pub async fn read_text_file(paths: Arc<WorkspacePaths>, relative: String) -> RpcResult<String> {
    blocking(move || {
        let path = paths.resolve_existing(&relative)?;
        let meta = fs::metadata(&path).map_err(|err| map_file_error(&relative, err))?;
        if meta.is_dir() {
            return Err(RpcError::invalid_path(format!(
                "path is a directory: {relative}"
            )));
        }
        if meta.len() > MAX_TEXT_SIZE as u64 {
            return Err(payload_too_large(
                "text",
                meta.len() as usize,
                MAX_TEXT_SIZE,
            ));
        }
        let bytes = read_limited(&path, MAX_TEXT_SIZE, "text")?;
        String::from_utf8(bytes).map_err(|_| {
            RpcError::new(
                ErrorCode::InvalidEncoding,
                format!("file is not valid UTF-8: {relative}"),
            )
        })
    })
    .await
}

/// Read a binary file within MAX_BINARY_SIZE.
pub async fn read_binary_file(paths: Arc<WorkspacePaths>, relative: String) -> RpcResult<Vec<u8>> {
    blocking(move || {
        let path = paths.resolve_existing(&relative)?;
        let meta = fs::metadata(&path).map_err(|err| map_file_error(&relative, err))?;
        if meta.is_dir() {
            return Err(RpcError::invalid_path(format!(
                "path is a directory: {relative}"
            )));
        }
        if meta.len() > MAX_BINARY_SIZE as u64 {
            return Err(payload_too_large(
                "binary",
                meta.len() as usize,
                MAX_BINARY_SIZE,
            ));
        }
        read_limited(&path, MAX_BINARY_SIZE, "binary")
    })
    .await
}

/// Write a UTF-8 text file atomically, preserving attributes of existing targets.
pub async fn write_text_file(
    paths: Arc<WorkspacePaths>,
    relative: String,
    content: String,
) -> RpcResult<()> {
    if content.len() > MAX_TEXT_SIZE {
        return Err(payload_too_large("text", content.len(), MAX_TEXT_SIZE));
    }
    blocking(move || {
        let target = paths.resolve_for_write(&relative)?;
        write_atomic(&target, content.as_bytes())
    })
    .await
}

fn payload_too_large(kind: &str, size: usize, limit: usize) -> RpcError {
    RpcError::new(
        ErrorCode::PayloadTooLarge,
        format!("{kind} size of {size} bytes exceeds limit of {limit} bytes"),
    )
}

fn read_limited(path: &Path, limit: usize, kind: &str) -> RpcResult<Vec<u8>> {
    let file = File::open(path).map_err(RpcError::from)?;
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(RpcError::from)?;
    if bytes.len() > limit {
        return Err(payload_too_large(kind, bytes.len(), limit));
    }
    Ok(bytes)
}

fn map_file_error(relative: &str, err: std::io::Error) -> RpcError {
    let code = match err.kind() {
        ErrorKind::NotFound => ErrorCode::NotFound,
        ErrorKind::PermissionDenied => ErrorCode::PermissionDenied,
        ErrorKind::InvalidInput => ErrorCode::InvalidPath,
        _ => ErrorCode::Io,
    };
    RpcError::new(code, format!("{relative}: {err}"))
}

/// Write the full content to a temporary file next to the target and atomically replace it.
///
/// On failure the original file is left untouched and only a temporary file created by
/// this call is removed. A name that is already taken is never reused or deleted; the
/// write retries with the next name instead.
pub(crate) fn write_atomic(target: &Path, data: &[u8]) -> RpcResult<()> {
    let parent = target
        .parent()
        .ok_or_else(|| RpcError::io("write target has no parent directory"))?;
    write_atomic_with(target, data, || {
        parent.join(format!(
            ".acpit-tmp-{}-{}",
            std::process::id(),
            TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        ))
    })
}

/// [`write_atomic`] with a caller-supplied temporary name generator (exposed for tests).
///
/// Creation happens outside the cleanup scope, so a file this call did not create can
/// never be removed: an occupied name is skipped without touching the file that holds it.
pub(crate) fn write_atomic_with(
    target: &Path,
    data: &[u8],
    mut next_temp_path: impl FnMut() -> PathBuf,
) -> RpcResult<()> {
    let existing = match fs::symlink_metadata(target) {
        Ok(meta) => Some(meta),
        Err(err) if err.kind() == ErrorKind::NotFound => None,
        Err(err) => return Err(RpcError::from(err)),
    };
    // Refuse to replace a directory through the atomic path.
    if let Some(meta) = &existing
        && meta.is_dir()
    {
        return Err(RpcError::invalid_path("write target is a directory"));
    }
    for _ in 0..TEMP_NAME_ATTEMPTS {
        let temp_path = next_temp_path();
        let file = match create_temp_file(&temp_path, existing.is_some()) {
            Ok(file) => file,
            Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(RpcError::from(err)),
        };
        return replace_through(file, &temp_path, target, data, existing.as_ref());
    }
    Err(RpcError::io(
        "no free temporary file name in the target directory",
    ))
}

/// Create the temporary file exclusively.
///
/// When an existing file is being replaced, the content belongs to the target's mode,
/// so the temporary starts owner-only regardless of the umask; the intended mode is
/// applied before the rename. New files keep the platform default.
pub(crate) fn create_temp_file(temp_path: &Path, replacing: bool) -> std::io::Result<File> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(not(windows))]
    if replacing {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    #[cfg(windows)]
    let _ = replacing;
    options.open(temp_path)
}

/// Write through a temporary file this call created and remove it on failure.
fn replace_through(
    mut file: File,
    temp_path: &Path,
    target: &Path,
    data: &[u8],
    existing: Option<&fs::Metadata>,
) -> RpcResult<()> {
    let result = (|| -> std::io::Result<()> {
        file.write_all(data)?;
        file.flush()?;
        drop(file);
        prepare_replacement(temp_path, existing)?;
        replace_file(temp_path, target, existing)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp_path);
    }
    result.map_err(RpcError::from)
}

/// Apply the intended final permissions before the replacement becomes visible.
#[cfg(not(windows))]
fn prepare_replacement(temp_path: &Path, existing: Option<&fs::Metadata>) -> std::io::Result<()> {
    if let Some(meta) = existing {
        fs::set_permissions(temp_path, meta.permissions())?;
    }
    Ok(())
}

#[cfg(windows)]
fn prepare_replacement(_temp_path: &Path, _existing: Option<&fs::Metadata>) -> std::io::Result<()> {
    Ok(())
}

#[cfg(not(windows))]
fn replace_file(
    temp: &Path,
    target: &Path,
    _existing: Option<&fs::Metadata>,
) -> std::io::Result<()> {
    fs::rename(temp, target)
}

#[cfg(windows)]
fn replace_file(
    temp: &Path,
    target: &Path,
    existing: Option<&fs::Metadata>,
) -> std::io::Result<()> {
    let was_readonly = existing
        .map(|meta| meta.permissions().readonly())
        .unwrap_or(false);
    if was_readonly {
        clear_readonly(target);
    }
    match fs::rename(temp, target) {
        Ok(()) => {
            if was_readonly {
                set_readonly(target);
            }
            Ok(())
        }
        Err(err) => {
            if was_readonly {
                set_readonly(target);
            }
            Err(err)
        }
    }
}

#[cfg(windows)]
fn clear_readonly(path: &Path) {
    if let Ok(meta) = fs::metadata(path) {
        let mut perms = meta.permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        let _ = fs::set_permissions(path, perms);
    }
}

#[cfg(windows)]
fn set_readonly(path: &Path) {
    if let Ok(meta) = fs::metadata(path) {
        let mut perms = meta.permissions();
        perms.set_readonly(true);
        let _ = fs::set_permissions(path, perms);
    }
}
