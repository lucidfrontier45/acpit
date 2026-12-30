// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! Filesystem watcher tests.

use std::fs;
use std::sync::Arc;
use std::time::Duration;

use acpit_protocol::ErrorCode;
use tempfile::tempdir;

use crate::HostCore;

#[tokio::test]
async fn watcher_is_shared_and_notifies_paths() {
    let dir = tempdir().unwrap();
    let host = Arc::new(HostCore::new(dir.path()).unwrap());
    let rx1 = host.subscribe_fs().await.unwrap();
    let rx2 = host.subscribe_fs().await.unwrap();

    fs::write(dir.path().join("observed.txt"), "x").unwrap();

    let collect = |mut rx: tokio::sync::broadcast::Receiver<Vec<String>>| async move {
        let mut seen = Vec::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                break;
            }
            match tokio::time::timeout(remaining, rx.recv()).await {
                Ok(Ok(paths)) => {
                    if paths.iter().any(|path| path == "observed.txt") {
                        seen.push(paths);
                        break;
                    }
                }
                Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => {
                    seen.push(Vec::new());
                    break;
                }
                Ok(Err(tokio::sync::broadcast::error::RecvError::Closed)) => break,
                Err(_) => break,
            }
        }
        seen
    };
    let mut rx2 = rx2;
    let _ = &mut rx2;
    let (a, b) = tokio::join!(collect(rx1), collect(rx2));
    assert!(!a.is_empty(), "first subscriber notified");
    assert!(!b.is_empty(), "second subscriber notified");
    host.shutdown().await.unwrap();
}

#[tokio::test]
async fn excluded_directories_are_not_reported() {
    let dir = tempdir().unwrap();
    let host = Arc::new(HostCore::new(dir.path()).unwrap());
    let mut rx = host.subscribe_fs().await.unwrap();
    for excluded in [".git", "node_modules", "target"] {
        fs::create_dir(dir.path().join(excluded)).unwrap();
    }
    fs::write(dir.path().join(".git/inside"), "x").unwrap();
    fs::write(dir.path().join("node_modules/inside"), "x").unwrap();
    fs::write(dir.path().join("target/inside"), "x").unwrap();
    // Give the debouncer time to deliver anything it might emit.
    let result = tokio::time::timeout(Duration::from_millis(600), rx.recv()).await;
    match result {
        Err(_) => {}
        Ok(Ok(paths)) => {
            assert!(
                paths.iter().all(|path| !path.contains(".git")
                    && !path.contains("node_modules")
                    && !path.contains("target")),
                "excluded path reported: {paths:?}"
            );
        }
        Ok(Err(err)) => panic!("unexpected broadcast error: {err}"),
    }
    host.shutdown().await.unwrap();
}

#[tokio::test]
async fn watcher_survives_subscriber_churn_and_stops_on_shutdown() {
    let dir = tempdir().unwrap();
    let host = Arc::new(HostCore::new(dir.path()).unwrap());
    {
        let _rx = host.subscribe_fs().await.unwrap();
    }
    let mut rx = host.subscribe_fs().await.unwrap();
    fs::write(dir.path().join("after-drop.txt"), "x").unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let mut found = false;
    while tokio::time::Instant::now() < deadline {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        match tokio::time::timeout(remaining, rx.recv()).await {
            Ok(Ok(paths)) => {
                if paths.iter().any(|path| path == "after-drop.txt") {
                    found = true;
                    break;
                }
            }
            _ => break,
        }
    }
    assert!(found, "watcher kept running after subscribers dropped");

    host.shutdown().await.unwrap();
    let err = host.subscribe_fs().await.expect_err("stopped watcher");
    assert_eq!(err.code, ErrorCode::Cancelled);
    host.shutdown().await.unwrap();
}
