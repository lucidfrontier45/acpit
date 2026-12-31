// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! Git CLI wrapper scoped to the workspace boundary.

use std::process::Stdio;
use std::sync::Arc;

use acpit_protocol::{ErrorCode, GitFileStatus, MAX_GIT_DIFF_SIZE, RpcError, RpcResult};
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tokio::sync::Mutex;

use crate::paths::WorkspacePaths;

/// Upper bound for the diagnostic message carried by a Git error.
const MAX_GIT_ERROR_MESSAGE_LEN: usize = 4096;

/// Remove one trailing LF or CRLF and nothing else.
pub(crate) fn strip_line_ending(mut out: &[u8]) -> &[u8] {
    if let Some(rest) = out.strip_suffix(b"\n") {
        out = rest;
        if let Some(rest) = out.strip_suffix(b"\r") {
            out = rest;
        }
    }
    out
}

pub struct GitEngine {
    paths: Arc<WorkspacePaths>,
    ops: Mutex<()>,
}

impl GitEngine {
    pub fn new(paths: Arc<WorkspacePaths>) -> Self {
        Self {
            paths,
            ops: Mutex::new(()),
        }
    }

    fn git(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new("git");
        cmd.current_dir(crate::paths::child_path(self.paths.root()));
        cmd.args(args);
        cmd
    }

    async fn run(&self, args: &[&str]) -> RpcResult<std::process::Output> {
        self.git(args)
            .output()
            .await
            .map_err(|err| RpcError::new(ErrorCode::Git, format!("failed to run git: {err}")))
    }

    pub(crate) fn git_error(operation: &str, stderr: &[u8]) -> RpcError {
        let text = String::from_utf8_lossy(stderr);
        let trimmed = text.trim();
        let mut message = format!("git {operation} failed");
        if !trimmed.is_empty() {
            message.push_str(": ");
            message.push_str(trimmed);
            if message.len() > MAX_GIT_ERROR_MESSAGE_LEN {
                // Diagnostics may contain multi-byte paths or hook output; never cut
                // through a character.
                let cut = message.floor_char_boundary(MAX_GIT_ERROR_MESSAGE_LEN);
                message.truncate(cut);
            }
        }
        RpcError::new(ErrorCode::Git, message)
    }

    /// Repository-relative prefix of the workspace, as the raw bytes Git reported them.
    ///
    /// Only the line ending is removed: directory names may begin or end with whitespace,
    /// and trimming would alias the workspace with a sibling directory.
    async fn repo_prefix(&self) -> RpcResult<Vec<u8>> {
        let output = self.run(&["rev-parse", "--show-prefix"]).await?;
        if !output.status.success() {
            return Err(Self::git_error("rev-parse", &output.stderr));
        }
        Ok(strip_line_ending(&output.stdout).to_vec())
    }

    /// Translate a repository-relative path into workspace-relative bytes.
    ///
    /// Both sides are compared as raw bytes in Git's path encoding. Converting either side
    /// lossily to UTF-8 would alias distinct paths and could let an outside path pass as
    /// inside.
    pub(crate) fn strip_workspace_prefix<'a>(
        prefix: &[u8],
        repo_relative: &'a [u8],
    ) -> Option<&'a [u8]> {
        if prefix.is_empty() {
            return Some(repo_relative);
        }
        repo_relative.strip_prefix(prefix)
    }

    /// Working tree status limited to the workspace, workspace-relative paths.
    pub async fn status(&self) -> RpcResult<Vec<GitFileStatus>> {
        let prefix = self.repo_prefix().await?;
        let output = self
            .run(&[
                "--literal-pathspecs",
                "status",
                "--porcelain=v1",
                "-z",
                "-uall",
                "--",
                ".",
            ])
            .await?;
        if !output.status.success() {
            return Err(Self::git_error("status", &output.stderr));
        }
        let mut tokens: Vec<&[u8]> = output.stdout.split(|byte| *byte == 0).collect();
        if tokens.last().is_some_and(|token| token.is_empty()) {
            tokens.pop();
        }
        let mut result = Vec::new();
        let mut index = 0;
        while index < tokens.len() {
            let token = tokens[index];
            index += 1;
            if token.len() < 4 || token[2] != b' ' {
                return Err(RpcError::new(
                    ErrorCode::Protocol,
                    "unexpected porcelain status record",
                ));
            }
            let x = token[0] as char;
            let y = token[1] as char;
            let new_repo_path = &token[3..];
            let mut original_repo_path: Option<&[u8]> = None;
            if matches!(x, 'R' | 'C') || matches!(y, 'R' | 'C') {
                if index >= tokens.len() {
                    return Err(RpcError::new(
                        ErrorCode::Protocol,
                        "missing rename source in porcelain status",
                    ));
                }
                original_repo_path = Some(tokens[index]);
                index += 1;
            }
            // Categorise by raw bytes; convert only for display.
            let Some(new_rel) = Self::strip_workspace_prefix(&prefix, new_repo_path) else {
                continue;
            };
            let original_path = original_repo_path
                .filter(|_| !new_rel.is_empty())
                .and_then(|old| Self::strip_workspace_prefix(&prefix, old))
                .map(|bytes| String::from_utf8_lossy(bytes).into_owned());
            result.push(GitFileStatus {
                path: String::from_utf8_lossy(new_rel).into_owned(),
                index: x,
                worktree: y,
                original_path,
            });
        }
        Ok(result)
    }

    /// Diff the workspace (or a single validated path) with an output size limit.
    pub async fn diff(&self, path: Option<&str>, staged: bool) -> RpcResult<String> {
        let pathspec = match path {
            Some(path) => {
                WorkspacePaths::parse_relative(path)?;
                path.to_string()
            }
            None => ".".to_string(),
        };
        let args = if staged {
            vec![
                "--literal-pathspecs",
                "diff",
                "--cached",
                "--",
                pathspec.as_str(),
            ]
        } else {
            vec!["--literal-pathspecs", "diff", "--", pathspec.as_str()]
        };
        let mut child = self
            .git(&args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|err| RpcError::new(ErrorCode::Git, format!("failed to run git: {err}")))?;
        let mut stdout = child
            .stdout
            .take()
            .ok_or_else(|| RpcError::new(ErrorCode::Internal, "failed to capture git stdout"))?;
        let mut stderr = child
            .stderr
            .take()
            .ok_or_else(|| RpcError::new(ErrorCode::Internal, "failed to capture git stderr"))?;
        let stderr_task = tokio::spawn(async move {
            let mut buf = Vec::new();
            let _ = stderr.read_to_end(&mut buf).await;
            buf
        });
        let mut output = Vec::new();
        let mut chunk = [0u8; 64 * 1024];
        let mut exceeded = false;
        loop {
            match stdout.read(&mut chunk).await {
                Ok(0) => break,
                Ok(n) => {
                    output.extend_from_slice(&chunk[..n]);
                    if output.len() > MAX_GIT_DIFF_SIZE {
                        exceeded = true;
                        break;
                    }
                }
                Err(err) => {
                    Self::reap(&mut child, stdout, &stderr_task).await;
                    return Err(RpcError::new(
                        ErrorCode::Git,
                        format!("failed to read git diff output: {err}"),
                    ));
                }
            }
        }
        if exceeded {
            Self::reap(&mut child, stdout, &stderr_task).await;
            return Err(RpcError::new(
                ErrorCode::PayloadTooLarge,
                format!(
                    "git diff output exceeds limit of {} bytes",
                    MAX_GIT_DIFF_SIZE
                ),
            ));
        }
        drop(stdout);
        let status = child.wait().await.map_err(|err| {
            RpcError::new(ErrorCode::Git, format!("failed to wait for git: {err}"))
        })?;
        let stderr_output = stderr_task.await.unwrap_or_default();
        if !status.success() {
            return Err(Self::git_error("diff", &stderr_output));
        }
        // The limit is defined in UTF-8 bytes. Raw output that is not valid UTF-8 grows
        // when invalid bytes become replacement characters, so measure the converted text.
        let text = String::from_utf8_lossy(&output).into_owned();
        if text.len() > MAX_GIT_DIFF_SIZE {
            return Err(RpcError::new(
                ErrorCode::PayloadTooLarge,
                format!(
                    "git diff output exceeds limit of {} bytes",
                    MAX_GIT_DIFF_SIZE
                ),
            ));
        }
        Ok(text)
    }

    /// Terminate a diff whose output is no longer wanted and release its pipes.
    ///
    /// `kill` only reaches the direct child. On Windows the `git` on PATH is often
    /// `cmd\\git.exe`, a launcher that runs the real Git as a grandchild which
    /// inherits both pipe handles. Waiting for the stderr reader to hit EOF would then
    /// block forever, because that grandchild is still alive and blocked writing to a
    /// stdout pipe nobody drains. Closing our ends instead makes its next write fail,
    /// so the orphan exits on its own.
    async fn reap(
        child: &mut tokio::process::Child,
        stdout: tokio::process::ChildStdout,
        stderr_task: &tokio::task::JoinHandle<Vec<u8>>,
    ) {
        let _ = child.kill().await;
        let _ = child.wait().await;
        drop(stdout);
        stderr_task.abort();
    }

    /// Stage the given workspace-relative paths.
    pub async fn stage(&self, paths: Vec<String>) -> RpcResult<()> {
        self.update_index(paths, "add").await
    }

    /// Path-limited reset never changes the working tree, even before the first commit.
    pub async fn unstage(&self, paths: Vec<String>) -> RpcResult<()> {
        self.update_index(paths, "reset").await
    }

    async fn update_index(&self, paths: Vec<String>, operation: &str) -> RpcResult<()> {
        if paths.is_empty() {
            return Err(RpcError::invalid_argument("no paths for index update"));
        }
        for path in &paths {
            WorkspacePaths::parse_relative(path)?;
        }
        let _guard = self.ops.lock().await;
        let mut args: Vec<&str> = vec!["--literal-pathspecs", operation, "--"];
        for path in &paths {
            args.push(path.as_str());
        }
        let output = self.run(&args).await?;
        if !output.status.success() {
            return Err(Self::git_error(operation, &output.stderr));
        }
        Ok(())
    }

    /// Commit staged changes, refusing when the repository index has changes outside the workspace.
    pub async fn commit(&self, message: &str) -> RpcResult<()> {
        if message.is_empty() {
            return Err(RpcError::invalid_argument(
                "commit message must not be empty",
            ));
        }
        let _guard = self.ops.lock().await;
        let prefix = self.repo_prefix().await?;
        let staged = self
            .run(&[
                "--literal-pathspecs",
                "diff",
                "--cached",
                "--name-only",
                "--no-renames",
                // User configuration must neither hide paths outside the workspace nor
                // rewrite the remaining ones relative to the cwd.
                "--no-relative",
                // Staged gitlinks have to be listed even when diff.ignoreSubmodules or
                // submodule.<name>.ignore would suppress them.
                "--ignore-submodules=none",
                // The inspection must not depend on external programs or attributes.
                "--no-ext-diff",
                "--no-textconv",
                "--no-color",
                "-z",
            ])
            .await?;
        if !staged.status.success() {
            return Err(Self::git_error("diff --cached", &staged.stderr));
        }
        for token in staged.stdout.split(|byte| *byte == 0) {
            if token.is_empty() {
                continue;
            }
            if Self::strip_workspace_prefix(&prefix, token).is_none() {
                return Err(RpcError::new(
                    ErrorCode::Conflict,
                    "staged changes outside the workspace must be resolved before committing",
                ));
            }
        }
        let output = self.run(&["commit", "-m", message]).await?;
        if !output.status.success() {
            return Err(Self::git_error("commit", &output.stderr));
        }
        Ok(())
    }
}
