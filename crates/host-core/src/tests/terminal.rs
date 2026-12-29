// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! PTY manager tests.

use std::fs;
use std::sync::Arc;
use std::time::{Duration, Instant};

use acpit_protocol::ErrorCode;
use tempfile::tempdir;

use crate::terminal::{CursorReportResponder, TermFinish, TermMessage};
use crate::{HostCore, terminal::TerminalHandle};

const WAIT: Duration = Duration::from_secs(15);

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
fn cat_args(file: &str) -> Vec<String> {
    vec![
        "cmd.exe".to_string(),
        "/C".to_string(),
        "type".to_string(),
        file.to_string(),
    ]
}

#[cfg(not(windows))]
fn cat_args(file: &str) -> Vec<String> {
    vec!["cat".to_string(), file.to_string()]
}

#[cfg(windows)]
fn exit_args() -> Vec<String> {
    vec![
        "cmd.exe".to_string(),
        "/C".to_string(),
        "exit".to_string(),
        "0".to_string(),
    ]
}

#[cfg(not(windows))]
fn exit_args() -> Vec<String> {
    vec!["sh".to_string(), "-c".to_string(), "exit 0".to_string()]
}

#[cfg(windows)]
fn shell_args() -> Vec<String> {
    vec!["cmd.exe".to_string()]
}

#[cfg(not(windows))]
fn shell_args() -> Vec<String> {
    vec!["sh".to_string()]
}

async fn drain(
    host: &Arc<HostCore>,
    handle: &mut TerminalHandle,
) -> (Vec<u8>, Option<Option<i32>>) {
    let mut responder = CursorReportResponder::new();
    let mut output = Vec::new();
    let mut exit_code = None;
    let mut exit_count = 0;
    tokio::time::timeout(WAIT, async {
        loop {
            match handle.events.recv().await {
                Some(TermMessage::Output(data)) => {
                    let responses = responder.feed(&data);
                    output.extend_from_slice(&data);
                    if !responses.is_empty() {
                        host.term_input(&handle.term_id, responses)
                            .await
                            .expect("cursor response");
                    }
                }
                Some(TermMessage::Exit { code }) => {
                    exit_count += 1;
                    exit_code = Some(code);
                }
                Some(TermMessage::Failed { error }) => {
                    panic!("unexpected terminal failure: {error}");
                }
                None => break,
            }
        }
    })
    .await
    .expect("terminal drain timed out");
    assert_eq!(exit_count, 1, "exit must be delivered exactly once");
    (output, exit_code)
}

#[tokio::test]
async fn echo_command_outputs_marker_then_exit() {
    let dir = tempdir().unwrap();
    let host = Arc::new(HostCore::new(dir.path()).unwrap());
    let mut handle = host
        .term_open(80, 24, None, Some(echo_args("marker-xyz")))
        .await
        .unwrap();
    let (output, exit_code) = drain(&host, &mut handle).await;
    let text = String::from_utf8_lossy(&output);
    assert!(text.contains("marker-xyz"), "output was: {text:?}");
    assert_eq!(exit_code, Some(Some(0)));
    assert_eq!(*handle.finish.borrow(), Some(TermFinish::Completed));
    host.shutdown().await.unwrap();
}

#[tokio::test]
async fn immediate_exit_still_reports_exit() {
    let dir = tempdir().unwrap();
    let host = Arc::new(HostCore::new(dir.path()).unwrap());
    let mut handle = host
        .term_open(80, 24, None, Some(exit_args()))
        .await
        .unwrap();
    let (_, exit_code) = drain(&host, &mut handle).await;
    assert_eq!(exit_code, Some(Some(0)));
    host.shutdown().await.unwrap();
}

#[tokio::test]
async fn large_output_is_fully_delivered_before_exit() {
    let dir = tempdir().unwrap();
    let big = "0123456789abcdef".repeat(16 * 1024); // ~256 KiB
    fs::write(dir.path().join("big.txt"), &big).unwrap();
    let host = Arc::new(HostCore::new(dir.path()).unwrap());
    let mut handle = host
        .term_open(80, 24, None, Some(cat_args("big.txt")))
        .await
        .unwrap();
    let (output, exit_code) = drain(&host, &mut handle).await;
    assert!(output.len() > 200 * 1024, "got {} bytes", output.len());
    let text = String::from_utf8_lossy(&output);
    assert!(text.contains("0123456789abcdef"));
    assert_eq!(exit_code, Some(Some(0)));
    host.shutdown().await.unwrap();
}

#[tokio::test]
async fn unknown_id_and_resize_and_close() {
    let dir = tempdir().unwrap();
    let host = Arc::new(HostCore::new(dir.path()).unwrap());
    assert_eq!(
        host.term_input("missing", vec![b'x'])
            .await
            .unwrap_err()
            .code,
        ErrorCode::NotFound
    );
    assert_eq!(
        host.term_resize("missing", 10, 10).await.unwrap_err().code,
        ErrorCode::NotFound
    );
    assert_eq!(
        host.term_close("missing").await.unwrap_err().code,
        ErrorCode::NotFound
    );

    let mut handle = host
        .term_open(80, 24, None, Some(shell_args()))
        .await
        .unwrap();
    let _ = handle.events.recv().await;
    host.term_resize(&handle.term_id, 120, 40).await.unwrap();
    host.term_close(&handle.term_id).await.unwrap();
    // Closed session is removed; further input is NotFound.
    assert_eq!(
        host.term_input(&handle.term_id, vec![b'x'])
            .await
            .unwrap_err()
            .code,
        ErrorCode::NotFound
    );
    host.shutdown().await.unwrap();
}

#[tokio::test]
async fn close_with_full_output_queue_does_not_hang() {
    let dir = tempdir().unwrap();
    let big = "x".repeat(3 * 1024 * 1024);
    fs::write(dir.path().join("big.txt"), &big).unwrap();
    let host = Arc::new(HostCore::new(dir.path()).unwrap());
    let handle = host
        .term_open(80, 24, None, Some(cat_args("big.txt")))
        .await
        .unwrap();
    // Never receive output; let the bounded queue fill up.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let started = Instant::now();
    host.term_close(&handle.term_id).await.unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "close took {:?}",
        started.elapsed()
    );
    let mut handle = handle;
    tokio::time::timeout(Duration::from_secs(3), async {
        while handle.events.recv().await.is_some() {}
    })
    .await
    .expect("receiver should eventually close");
    assert_eq!(*handle.finish.borrow(), Some(TermFinish::Closed));
    host.shutdown().await.unwrap();
}

#[tokio::test]
async fn stalled_consumer_triggers_timeout_and_reports_it() {
    let dir = tempdir().unwrap();
    let host = Arc::new(HostCore::new(dir.path()).unwrap());
    host.set_cleanup_timeout(Duration::from_millis(200));
    // Capacity one lets the single output message fill the queue before Exit is sent,
    // so the post-exit drain blocks on a stalled consumer and times out.
    host.set_events_capacity(1);
    let mut handle = host
        .term_open(80, 24, None, Some(echo_args("stalled-marker")))
        .await
        .unwrap();
    // Answer the ConPTY cursor position request so the child can run and exit, then
    // stop receiving. With capacity one the next queued message blocks Exit delivery.
    let mut responder = CursorReportResponder::new();
    tokio::time::timeout(WAIT, async {
        loop {
            match handle.events.recv().await {
                Some(TermMessage::Output(data)) => {
                    let responses = responder.feed(&data);
                    if !responses.is_empty() {
                        host.term_input(&handle.term_id, responses)
                            .await
                            .expect("cursor response");
                        break;
                    }
                }
                Some(other) => panic!("unexpected message before cursor request: {other:?}"),
                None => panic!("channel closed before cursor request"),
            }
        }
    })
    .await
    .expect("cursor request should arrive");
    // The post-exit drain must time out instead of hanging.
    tokio::time::timeout(WAIT, async {
        let mut finish = handle.finish.clone();
        let _ = finish.wait_for(|value| value.is_some()).await;
    })
    .await
    .expect("finish flag must be set");
    assert_eq!(*handle.finish.borrow(), Some(TermFinish::TimedOut));
    // Buffered messages are still drainable, and the channel closes.
    tokio::time::timeout(Duration::from_secs(3), async {
        while let Some(message) = handle.events.recv().await {
            match message {
                TermMessage::Failed { error } => {
                    assert_eq!(error.code, ErrorCode::Timeout);
                }
                TermMessage::Output(_) | TermMessage::Exit { .. } => {}
            }
        }
    })
    .await
    .expect("receiver should close after forced cleanup");
    host.shutdown().await.unwrap();
}

#[tokio::test]
async fn cwd_is_validated_and_applied() {
    let dir = tempdir().unwrap();
    fs::create_dir(dir.path().join("sub")).unwrap();
    let host = Arc::new(HostCore::new(dir.path()).unwrap());
    #[cfg(windows)]
    let args = vec!["cmd.exe".to_string(), "/C".to_string(), "cd".to_string()];
    #[cfg(not(windows))]
    let args = vec!["pwd".to_string()];
    let mut handle = host
        .term_open(80, 24, Some("sub".to_string()), Some(args))
        .await
        .unwrap();
    let (output, _) = drain(&host, &mut handle).await;
    assert!(String::from_utf8_lossy(&output).contains("sub"));

    let err = host
        .term_open(80, 24, Some("../outside".to_string()), None)
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidPath);
    host.shutdown().await.unwrap();
}

#[test]
fn cursor_report_responder_handles_split_and_repeated_requests() {
    let mut responder = CursorReportResponder::new();
    assert!(responder.feed(b"hello").is_empty());
    assert!(responder.feed(b"\x1b[6").is_empty());
    assert_eq!(responder.feed(b"n world"), b"\x1b[1;1R".to_vec());
    assert!(responder.feed(b"\x1b").is_empty());
    assert!(responder.feed(b"[").is_empty());
    assert_eq!(
        responder.feed(b"6n\x1b[6n!"),
        b"\x1b[1;1R\x1b[1;1R".to_vec()
    );
    // Multiple requests in a single chunk.
    assert_eq!(
        responder.feed(b"\x1b[6n-\x1b[6n"),
        b"\x1b[1;1R\x1b[1;1R".to_vec()
    );
}
