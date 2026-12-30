// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! Workspace boundary checks and path conversion.

use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use acpit_protocol::{ErrorCode, RpcError, RpcResult};

/// Canonical workspace root together with relative POSIX path validation.
#[derive(Debug, Clone)]
pub struct WorkspacePaths {
    root: PathBuf,
}

impl WorkspacePaths {
    /// Create from an existing directory, keeping the canonical path.
    pub fn new(root: &Path) -> RpcResult<Self> {
        let canonical = fs::canonicalize(root).map_err(|err| {
            let code = match err.kind() {
                ErrorKind::NotFound => ErrorCode::NotFound,
                ErrorKind::PermissionDenied => ErrorCode::PermissionDenied,
                _ => ErrorCode::Io,
            };
            RpcError::new(code, format!("failed to open workspace root: {err}"))
        })?;
        let meta = fs::metadata(&canonical)?;
        if !meta.is_dir() {
            return Err(RpcError::invalid_path("workspace root is not a directory"));
        }
        Ok(Self { root: canonical })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Validate a workspace-relative POSIX path and split it into components.
    ///
    /// Rejects absolute paths, parent references, Windows drive prefixes, UNC paths,
    /// backslashes, NUL bytes and empty components. "." is the workspace root.
    pub fn parse_relative(path: &str) -> RpcResult<Vec<String>> {
        if path.is_empty() {
            return Err(RpcError::invalid_path("path must not be empty"));
        }
        if path == "." {
            return Ok(Vec::new());
        }
        if path.contains('\\') {
            return Err(RpcError::invalid_path("backslashes are not allowed"));
        }
        if path.contains('\0') {
            return Err(RpcError::invalid_path("NUL bytes are not allowed"));
        }
        if path.contains(':') {
            return Err(RpcError::invalid_path("drive prefixes are not allowed"));
        }
        if path.starts_with('/') {
            return Err(RpcError::invalid_path("absolute paths are not allowed"));
        }
        if path.ends_with('/') {
            return Err(RpcError::invalid_path("trailing slashes are not allowed"));
        }
        let mut components = Vec::new();
        for part in path.split('/') {
            match part {
                "" => return Err(RpcError::invalid_path("empty path component")),
                "." => return Err(RpcError::invalid_path("dot components are not allowed")),
                ".." => return Err(RpcError::invalid_path("parent references are not allowed")),
                other => components.push(other.to_string()),
            }
        }
        Ok(components)
    }

    fn resolve_link(&self, candidate: &Path, original: &str) -> RpcResult<PathBuf> {
        let target = fs::canonicalize(candidate).map_err(|_| {
            RpcError::invalid_path(format!("broken or unreadable link: {original}"))
        })?;
        if !target.starts_with(&self.root) {
            return Err(RpcError::invalid_path(format!(
                "link points outside the workspace: {original}"
            )));
        }
        Ok(target)
    }

    /// Resolve an existing path, following only links that stay inside the workspace.
    pub fn resolve_existing(&self, relative: &str) -> RpcResult<PathBuf> {
        let components = Self::parse_relative(relative)?;
        let mut current = self.root.clone();
        for comp in components {
            current.push(&comp);
            let meta = fs::symlink_metadata(&current).map_err(|err| map_io(err, relative))?;
            if is_link_or_junction(&meta) {
                current = self.resolve_link(&current, relative)?;
            }
        }
        Ok(current)
    }

    /// Resolve an existing directory path.
    pub fn resolve_dir(&self, relative: &str) -> RpcResult<PathBuf> {
        let resolved = self.resolve_existing(relative)?;
        let meta = fs::metadata(&resolved).map_err(|err| map_io(err, relative))?;
        if !meta.is_dir() {
            return Err(RpcError::invalid_path(format!(
                "path is not a directory: {relative}"
            )));
        }
        Ok(resolved)
    }

    /// Resolve a path for writing, creating missing parent directories after verifying
    /// the deepest existing ancestor.
    pub fn resolve_for_write(&self, relative: &str) -> RpcResult<PathBuf> {
        let components = Self::parse_relative(relative)?;
        if components.is_empty() {
            return Err(RpcError::invalid_path("cannot write to the workspace root"));
        }
        let mut resolved = self.root.clone();
        let mut index = 0;
        while index < components.len() {
            let candidate = resolved.join(&components[index]);
            match fs::symlink_metadata(&candidate) {
                Ok(meta) => {
                    if is_link_or_junction(&meta) {
                        resolved = self.resolve_link(&candidate, relative)?;
                    } else {
                        resolved = candidate;
                    }
                    index += 1;
                    if index < components.len() {
                        let meta = fs::metadata(&resolved).map_err(|err| map_io(err, relative))?;
                        if !meta.is_dir() {
                            return Err(RpcError::invalid_path(format!(
                                "path component is not a directory: {relative}"
                            )));
                        }
                    }
                }
                Err(err) if err.kind() == ErrorKind::NotFound => break,
                Err(err) => return Err(map_io(err, relative)),
            }
        }
        if index == components.len() {
            let meta = fs::metadata(&resolved).map_err(|err| map_io(err, relative))?;
            if meta.is_dir() {
                return Err(RpcError::invalid_path(format!(
                    "cannot write to a directory: {relative}"
                )));
            }
            return Ok(resolved);
        }
        // resolved is an existing, verified directory (the root or a descendant).
        let mut parent = resolved.clone();
        for comp in &components[index..components.len() - 1] {
            parent.push(comp);
            fs::create_dir(&parent).map_err(|err| map_io(err, relative))?;
        }
        let verified = fs::canonicalize(&parent).map_err(|err| map_io(err, relative))?;
        if !verified.starts_with(&self.root) {
            return Err(RpcError::invalid_path(format!(
                "parent directory escapes the workspace: {relative}"
            )));
        }
        let meta = fs::metadata(&verified).map_err(|err| map_io(err, relative))?;
        if !meta.is_dir() {
            return Err(RpcError::invalid_path(format!(
                "parent path is not a directory: {relative}"
            )));
        }
        Ok(verified.join(&components[components.len() - 1]))
    }

    /// Convert an absolute path inside the workspace to a workspace-relative POSIX path.
    ///
    /// Returns None for paths outside the workspace. The workspace root maps to Some("").
    pub fn relative_posix(&self, absolute: &Path) -> Option<String> {
        let rel = absolute.strip_prefix(&self.root).ok()?;
        let mut parts = Vec::new();
        for component in rel.components() {
            match component {
                Component::Normal(part) => parts.push(part.to_str()?.to_string()),
                Component::CurDir => {}
                _ => return None,
            }
        }
        Some(parts.join("/"))
    }
}

/// Convert a canonical path back to a plain path suitable for child processes.
///
/// Canonical paths on Windows carry a verbatim prefix (\\) which external programs such
/// as cmd.exe reject. Drive-prefixed and UNC verbatim paths are converted back.
pub fn child_path(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        let text = path.to_string_lossy();
        if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{}", rest));
        }
        if let Some(rest) = text.strip_prefix(r"\\?\")
            && rest.as_bytes().get(1) == Some(&b':')
        {
            return PathBuf::from(rest.to_string());
        }
    }
    path.to_path_buf()
}

/// True for symlinks and Windows junctions / other reparse points.
pub(crate) fn is_link_or_junction(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    false
}

fn map_io(err: std::io::Error, relative: &str) -> RpcError {
    let code = match err.kind() {
        ErrorKind::NotFound => ErrorCode::NotFound,
        ErrorKind::PermissionDenied => ErrorCode::PermissionDenied,
        ErrorKind::InvalidInput => ErrorCode::InvalidPath,
        _ => ErrorCode::Io,
    };
    RpcError::new(code, format!("{relative}: {err}"))
}
