// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! Client API, session lifecycle and delivery tests.

use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use acpit_host_core::{CursorReportResponder, HostCore};
use acpit_protocol::ErrorCode;
use tempfile::tempdir;
use tokio::sync::broadcast;

use crate::session::TerminalEvent;
use crate::{FsChanged, LocalWorkspaceClient, WorkspaceClient, spawn_fs_forwarder};

const WAIT: Duration = Duration::from_secs(15);

fn git(dir: &Path, args: &[&str]) {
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
}

fn init_repo(dir: &Path) {
    git(dir, &["init", "-q", "-b", "main"]);
    git(dir, &["config", "user.email", "test@example.com"]);
    git(dir, &["config", "user.name", "Test User"]);
    git(dir, &["config", "commit.gpgsign", "false"]);
    git(dir, &["config", "core.autocrlf", "false"]);
    let hooks = dir.join("no-hooks");
    fs::create_dir_all(&hooks).unwrap();
    git(dir, &["config", "core.hooksPath", hooks.to_str().unwrap()]);
}

fn client_at(dir: &Path) -> (Arc<HostCore>, LocalWorkspaceClient) {
    let host = Arc::new(HostCore::new(dir).expect("host"));
    let client = LocalWorkspaceClient::from_host(host.clone());
    (host, client)
}

#[cfg(windows)]
fn echo_args(marker: &str) -> Vec<String> {
    vec![
        "cmd.exe".to_string(),
        "/C".to_string(),
        "echo".to_string(),
        marker.to_string(),
    ]
}

#[cfg(not(windows))]
fn echo_args(marker: &str) -> Vec<String> {
    vec!["sh".to_string(), "-c".to_string(), format!("echo {marker}")]
}

#[cfg(windows)]
fn big_args() -> Vec<String> {
    vec![
        "cmd.exe".to_string(),
        "/C".to_string(),
        "type".to_string(),
        "big.txt".to_string(),
    ]
}

#[cfg(not(windows))]
fn big_args() -> Vec<String> {
    vec!["cat".to_string(), "big.txt".to_string()]
}

#[cfg(windows)]
fn shell_args() -> Vec<String> {
    vec!["cmd.exe".to_string()]
}

#[cfg(not(windows))]
fn shell_args() -> Vec<String> {
    vec!["sh".to_string()]
}

struct DrainResult {
    output: Vec<u8>,
    exit: Option<Option<i32>>,
}

async fn drain_session(session: &crate::TerminalSession) -> DrainResult {
    let mut responder = CursorReportResponder::new();
    let mut output = Vec::new();
    let mut exit = None;
    tokio::time::timeout(WAIT, async {
        loop {
            match session.recv().await {
                Ok(Some(TerminalEvent::Output(data))) => {
                    let responses = responder.feed(&data);
                    output.extend_from_slice(&data);
                    if !responses.is_empty() {
                        session.input(responses).await.expect("cursor response");
                    }
                }
                Ok(Some(TerminalEvent::Exit { code })) => exit = Some(code),
                Ok(None) => break,
                Err(err) => {
                    panic!("unexpected recv error: {err}");
                }
            }
        }
    })
    .await
    .expect("drain timed out");
    DrainResult { output, exit }
}

#[tokio::test]
async fn ping_echoes_seq() {
    let dir = tempdir().unwrap();
    let (_host, client) = client_at(dir.path());
    assert_eq!(client.ping(0).await.unwrap(), 0);
    assert_eq!(client.ping(12345).await.unwrap(), 12345);
    client.shutdown().await.unwrap();
}

#[tokio::test]
async fn fs_delegation_matches_host_operations() {
    let dir = tempdir().unwrap();
    let (_host, client) = client_at(dir.path());
    client
        .write_text_file("nested/hello.txt", "hello")
        .await
        .unwrap();
    assert_eq!(
        fs::read_to_string(dir.path().join("nested/hello.txt")).unwrap(),
        "hello"
    );
    assert_eq!(
        client.read_text_file("nested/hello.txt").await.unwrap(),
        "hello"
    );
    let entries = client.list_dir(".").await.unwrap();
    assert!(
        entries
            .iter()
            .any(|entry| entry.name == "nested" && entry.is_dir)
    );
    fs::write(dir.path().join("raw.bin"), [1, 2, 3]).unwrap();
    assert_eq!(
        client.read_binary_file("raw.bin").await.unwrap(),
        vec![1, 2, 3]
    );
    let err = client.read_text_file("missing.txt").await.unwrap_err();
    assert_eq!(err.code, ErrorCode::NotFound);
    let err = client.list_dir("../").await.unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidPath);
    client.shutdown().await.unwrap();
}

#[tokio::test]
async fn git_delegation_works_end_to_end() {
    let dir = tempdir().unwrap();
    init_repo(dir.path());
    fs::write(dir.path().join("tracked.txt"), "one\n").unwrap();
    git(dir.path(), &["add", "-A"]);
    git(dir.path(), &["commit", "-q", "-m", "init"]);
    let (_host, client) = client_at(dir.path());
    assert!(client.git_status().await.unwrap().is_empty());
    fs::write(dir.path().join("tracked.txt"), "two\n").unwrap();
    fs::write(dir.path().join("new.txt"), "new\n").unwrap();
    let diff = client.git_diff(None, false).await.unwrap();
    assert!(diff.contains("two"));
    let status = client.git_status().await.unwrap();
    assert!(
        status
            .iter()
            .any(|entry| entry.path == "new.txt" && entry.index == '?')
    );
    client
        .git_stage(vec!["tracked.txt".to_string(), "new.txt".to_string()])
        .await
        .unwrap();
    let staged = client.git_diff(None, true).await.unwrap();
    assert!(staged.contains("two"));
    client
        .git_unstage(vec!["tracked.txt".into()])
        .await
        .unwrap();
    assert!(!client.git_diff(None, true).await.unwrap().contains("two"));
    assert!(client.git_diff(None, false).await.unwrap().contains("two"));
    assert_eq!(
        client
            .git_unstage(vec!["../outside".into()])
            .await
            .unwrap_err()
            .code,
        ErrorCode::InvalidPath
    );
    client.git_stage(vec!["tracked.txt".into()]).await.unwrap();
    client.git_commit("transport commit").await.unwrap();
    assert!(client.git_status().await.unwrap().is_empty());
    let err = client.git_stage(vec![]).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidArgument);
    client.shutdown().await.unwrap();
}

#[tokio::test]
async fn acp_operations_are_unsupported() {
    let dir = tempdir().unwrap();
    let (_host, client) = client_at(dir.path());
    assert_eq!(
        client.subscribe_acp().await.unwrap_err().code,
        ErrorCode::Unsupported
    );
    assert_eq!(
        client
            .acp_spawn("agent".to_string(), vec![], Default::default())
            .await
            .unwrap_err()
            .code,
        ErrorCode::Unsupported
    );
    assert_eq!(
        client.acp_send("{}".to_string()).await.unwrap_err().code,
        ErrorCode::Unsupported
    );
    assert_eq!(
        client.acp_stop().await.unwrap_err().code,
        ErrorCode::Unsupported
    );
    client.shutdown().await.unwrap();
}

#[tokio::test]
async fn terminals_are_isolated_from_each_other() {
    let dir = tempdir().unwrap();
    let (_host, client) = client_at(dir.path());
    let first = client
        .term_open(80, 24, None, Some(echo_args("first-marker")))
        .await
        .unwrap();
    let second = client
        .term_open(80, 24, None, Some(echo_args("second-marker")))
        .await
        .unwrap();
    let (a, b) = tokio::join!(drain_session(&first), drain_session(&second));
    let first_text = String::from_utf8_lossy(&a.output);
    let second_text = String::from_utf8_lossy(&b.output);
    assert!(first_text.contains("first-marker"));
    assert!(!first_text.contains("second-marker"));
    assert!(second_text.contains("second-marker"));
    assert!(!second_text.contains("first-marker"));
    assert_eq!(a.exit, Some(Some(0)));
    assert_eq!(b.exit, Some(Some(0)));
    first.close().await.unwrap();
    first.close().await.unwrap();
    second.close().await.unwrap();
    client.shutdown().await.unwrap();
}

#[tokio::test]
async fn dropping_session_requests_close_and_reaps_child() {
    let dir = tempdir().unwrap();
    let (host, client) = client_at(dir.path());
    let session = client
        .term_open(80, 24, None, Some(shell_args()))
        .await
        .unwrap();
    let raw_id = session.raw_term_id().to_string();
    drop(session);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        match host.term_input(&raw_id, vec![b'x']).await {
            Err(err) if err.code == ErrorCode::NotFound => break,
            _ => {
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "session was not reaped after Drop"
                );
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
    }
    client.shutdown().await.unwrap();
}

#[tokio::test]
async fn close_while_not_receiving_reclaims_session() {
    let dir = tempdir().unwrap();
    let big = "x".repeat(3 * 1024 * 1024);
    fs::write(dir.path().join("big.txt"), &big).unwrap();
    let (_host, client) = client_at(dir.path());
    let session = client
        .term_open(80, 24, None, Some(big_args()))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(400)).await;
    let started = std::time::Instant::now();
    session.close().await.unwrap();
    assert!(started.elapsed() < Duration::from_secs(3));
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            match session.recv().await {
                Ok(Some(_)) => continue,
                Ok(None) => break,
                Err(err) => panic!("unexpected recv error: {err}"),
            }
        }
    })
    .await
    .expect("channel must close after close()");
    assert_eq!(
        session.input(vec![b'x']).await.unwrap_err().code,
        ErrorCode::Cancelled
    );
    client.shutdown().await.unwrap();
}

#[tokio::test]
async fn shutdown_is_idempotent_and_stops_new_work() {
    let dir = tempdir().unwrap();
    let (_host, client) = client_at(dir.path());
    let mut sub = client.subscribe_fs().await.unwrap();
    client.shutdown().await.unwrap();
    client.shutdown().await.unwrap();
    let (a, b) = tokio::join!(client.shutdown(), client.shutdown());
    a.unwrap();
    b.unwrap();
    assert_eq!(
        client.subscribe_fs().await.unwrap_err().code,
        ErrorCode::Cancelled
    );
    assert_eq!(
        client
            .term_open(80, 24, None, Some(shell_args()))
            .await
            .unwrap_err()
            .code,
        ErrorCode::Cancelled
    );
    // No operation reaches the disk after shutdown.
    assert_eq!(
        client
            .write_text_file("late.txt", "x")
            .await
            .unwrap_err()
            .code,
        ErrorCode::Cancelled
    );
    assert!(!dir.path().join("late.txt").exists());
    assert_eq!(
        client
            .git_stage(vec!["late.txt".to_string()])
            .await
            .unwrap_err()
            .code,
        ErrorCode::Cancelled
    );
    assert_eq!(
        client.read_text_file("late.txt").await.unwrap_err().code,
        ErrorCode::Cancelled
    );
    assert_eq!(
        client.list_dir(".").await.unwrap_err().code,
        ErrorCode::Cancelled
    );
    assert_eq!(
        client.git_status().await.unwrap_err().code,
        ErrorCode::Cancelled
    );
    assert_eq!(
        client.git_commit("late").await.unwrap_err().code,
        ErrorCode::Cancelled
    );
    // FS channel closes once forwarders are aborted.
    let closed = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            match sub.recv().await {
                Err(broadcast::error::RecvError::Closed) => break true,
                Ok(_) => continue,
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
            }
        }
    })
    .await
    .unwrap_or(false);
    assert!(closed);
}

#[tokio::test]
async fn client_drop_requests_shutdown() {
    let dir = tempdir().unwrap();
    let (host, client) = client_at(dir.path());
    let _sub = client.subscribe_fs().await.unwrap();
    drop(client);
    // The synchronous stop request lands immediately.
    assert_eq!(
        host.subscribe_fs().await.unwrap_err().code,
        ErrorCode::Cancelled
    );
    assert_eq!(
        host.term_open(80, 24, None, Some(shell_args()))
            .await
            .unwrap_err()
            .code,
        ErrorCode::Cancelled
    );
    assert_eq!(
        host.write_text_file("late.txt", "x")
            .await
            .unwrap_err()
            .code,
        ErrorCode::Cancelled
    );
    assert!(!dir.path().join("late.txt").exists());
}

#[tokio::test]
async fn fs_forwarder_stops_when_its_receivers_are_dropped() {
    let (source_tx, source_rx) = broadcast::channel::<Vec<String>>(1);
    let (receiver, handle) = spawn_fs_forwarder(source_rx, 4);
    assert_eq!(source_tx.receiver_count(), 1);
    drop(receiver);
    tokio::time::timeout(Duration::from_secs(2), handle)
        .await
        .expect("forwarder should exit once its receiver is dropped")
        .unwrap();
    // The host subscription was released with the task.
    assert_eq!(source_tx.receiver_count(), 0);
}

#[tokio::test]
async fn dropping_fs_receivers_releases_host_subscriptions_and_prunes_handles() {
    let dir = tempdir().unwrap();
    let (_host, client) = client_at(dir.path());
    let first = client.subscribe_fs().await.unwrap();
    let second = client.subscribe_fs().await.unwrap();
    {
        let handles = client.forwarders.lock().unwrap();
        assert_eq!(handles.len(), 2);
        assert!(handles.iter().all(|handle| !handle.is_finished()));
    }

    // Dropping the receiver stops its forwarder without any shutdown.
    drop(first);
    wait_for_forwarders(&client, 1).await;

    // A new subscription prunes the finished handle instead of accumulating dead ones.
    let third = client.subscribe_fs().await.unwrap();
    {
        let handles = client.forwarders.lock().unwrap();
        assert_eq!(handles.len(), 2);
        assert!(handles.iter().all(|handle| !handle.is_finished()));
    }

    drop(second);
    drop(third);
    wait_for_forwarders(&client, 2).await;
    client.shutdown().await.unwrap();
}

/// Wait until at least `finished` forwarders of the client have ended.
async fn wait_for_forwarders(client: &LocalWorkspaceClient, finished: usize) {
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let count = client
                .forwarders
                .lock()
                .unwrap()
                .iter()
                .filter(|handle| handle.is_finished())
                .count();
            if count >= finished {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("forwarders should stop after their receivers are dropped");
}

#[tokio::test]
async fn fs_forwarder_maps_host_lag_to_full_reload() {
    let (source_tx, source_rx) = broadcast::channel::<Vec<String>>(1);
    source_tx.send(vec!["one".to_string()]).unwrap();
    source_tx.send(vec!["two".to_string()]).unwrap();
    let (mut receiver, _handle) = spawn_fs_forwarder(source_rx, 4);
    let first = tokio::time::timeout(Duration::from_secs(2), receiver.recv())
        .await
        .expect("first")
        .expect("message");
    assert_eq!(first, FsChanged { paths: Vec::new() });
    assert!(first.is_full_reload());
    let second = tokio::time::timeout(Duration::from_secs(2), receiver.recv())
        .await
        .expect("second")
        .expect("message");
    assert_eq!(
        second,
        FsChanged {
            paths: vec!["two".to_string()]
        }
    );
    assert!(!second.is_full_reload());
    source_tx.send(vec![]).unwrap();
    let third = tokio::time::timeout(Duration::from_secs(2), receiver.recv())
        .await
        .expect("third")
        .expect("message");
    assert!(third.is_full_reload());
}

#[tokio::test]
async fn fs_subscription_delivers_changes_through_client() {
    let dir = tempdir().unwrap();
    let (_host, client) = client_at(dir.path());
    let mut receiver = client.subscribe_fs().await.unwrap();
    fs::write(dir.path().join("noticed.txt"), "x").unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match receiver.recv().await {
                Ok(change) if change.paths.iter().any(|path| path == "noticed.txt") => break,
                Ok(_) => continue,
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => panic!("subscription closed"),
            }
        }
    })
    .await
    .expect("change notification");
    client.shutdown().await.unwrap();
}
