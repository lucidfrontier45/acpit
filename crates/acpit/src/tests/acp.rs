// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

use super::*;
use acpit_protocol::ErrorCode;
use acpit_transport::LocalWorkspaceClient;
use serde_json::json;

#[test]
fn choice_requires_this_requests_token() {
    let params = json!({"options":[{"optionId":"allow"}]});
    let first = Permission::new(json!(1), params.clone());
    let second = Permission::new(json!(2), params);
    assert_eq!(first.choice("1"), None);
    let decision = format!("{} 1", first.token);
    assert_eq!(first.choice(&decision), Some("allow"));
    assert_eq!(second.choice(&decision), None);
}

async fn permission_turn(queued: bool) -> RpcResult<bool> {
    let dir = tempfile::tempdir().unwrap();
    let client = Arc::new(LocalWorkspaceClient::open(dir.path()).unwrap());
    let mut steps = vec![
        json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}),
        json!({"jsonrpc":"2.0","id":2,"result":{"sessionId":"s"}}),
        json!({"jsonrpc":"2.0","id":4,"method":"session/request_permission","params":{"sessionId":"s","toolCall":{"title":"Run"},"options":[{"optionId":"allow","name":"Allow","kind":"allow_once"}]}}),
    ];
    if queued {
        steps.push(json!({"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}));
    }
    let mut script = String::new();
    for (index, reply) in steps.iter().enumerate() {
        #[cfg(windows)]
        {
            script.push_str("$line=[Console]::ReadLine();");
            if index == 3 {
                script.push_str("if ($line -notmatch 'cancelled'){exit 42};");
            }
            script.push_str(&format!("[Console]::WriteLine('{reply}');"));
        }
        #[cfg(not(windows))]
        {
            script.push_str("IFS= read -r line; ");
            if index == 3 {
                script.push_str("case $line in *cancelled*) ;; *) exit 42;; esac; ");
            }
            script.push_str(&format!("echo '{reply}'; "));
        }
    }
    #[cfg(windows)]
    let (command, args) = (
        "powershell",
        vec![
            "-NoProfile".into(),
            "-NonInteractive".into(),
            "-Command".into(),
            script,
        ],
    );
    #[cfg(not(windows))]
    let (command, args) = ("sh", vec!["-c".into(), script]);
    let config = AgentConfig {
        command: command.into(),
        args,
        env: Default::default(),
    };
    let mut session = Session::connect(client.clone(), config).await.unwrap();
    let (tx, rx) = mpsc::channel(1);
    if queued {
        tx.send(Ok("1".into())).await.unwrap();
    }
    session.prompt("test").await.unwrap();
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        drive_turn(&mut session, &mut Some(rx), true),
    )
    .await
    .expect("turn waited for stdin after disconnect");
    drop(tx);
    client.shutdown().await.unwrap();
    result
}

#[tokio::test]
async fn queued_number_cancels_instead_of_approving() {
    assert!(permission_turn(true).await.unwrap());
}

#[tokio::test]
async fn disconnect_while_waiting_for_permission_exits_turn() {
    assert_eq!(
        permission_turn(false).await.unwrap_err().code,
        ErrorCode::Disconnected
    );
}

// Run the real CLI loop in a separate controlling terminal. The outer test
// cannot share its process group: Ctrl+C must reach only the CLI.
#[cfg(unix)]
#[test]
fn foreground_interrupt_and_agent_group_cleanup() {
    use portable_pty::{CommandBuilder, PtySize, native_pty_system};
    use std::{
        io::Write,
        process::Command,
        time::{Duration, Instant},
    };
    const CHILD: &str = "ACPIT_PTY_TEST_ROOT";
    if let Some(root) = std::env::var_os(CHILD) {
        let opts = Options {
            agent: Some("sh".into()),
            args: vec!["agent.sh".into()],
            prompt: None,
        };
        let result = tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(crate::run(crate::Cli {
                workspace: root.into(),
                command: crate::Command::Acp(opts),
            }));
        result.unwrap();
        return;
    }
    let root = tempfile::tempdir().unwrap();
    std::fs::write(
        root.path().join("agent.sh"),
        r#"
set -e
expect() {
    IFS= read -r msg
    case "$msg" in *"$1"*) ;; *) exit 42;; esac
}
expect initialize
echo '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}'
expect session/new
echo '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"s"}}'
expect session/prompt
sleep 120 &
echo $! > grandchild
touch ready
expect session/cancel
echo '{"jsonrpc":"2.0","id":3,"result":{"stopReason":"cancelled"}}'
touch cancelled
expect session/prompt
echo '{"jsonrpc":"2.0","id":4,"result":{"stopReason":"end_turn"}}'
touch second
wait
"#,
    )
    .unwrap();
    let pair = native_pty_system().openpty(PtySize::default()).unwrap();
    let mut cmd = CommandBuilder::new(std::env::current_exe().unwrap());
    cmd.args([
        "--exact",
        "acp::tests::foreground_interrupt_and_agent_group_cleanup",
        "--nocapture",
    ]);
    cmd.env(CHILD, root.path());
    let mut child = pair.slave.spawn_command(cmd).unwrap();
    drop(pair.slave);
    let mut input = pair.master.take_writer().unwrap();
    let wait = |condition: &dyn Fn() -> bool| {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !condition() {
            assert!(Instant::now() < deadline, "Unix ACP PTY test timed out");
            std::thread::sleep(Duration::from_millis(25));
        }
    };
    input.write_all(b"first\n").unwrap();
    wait(&|| root.path().join("ready").exists());
    input.write_all(b"\x03").unwrap();
    wait(&|| root.path().join("cancelled").exists());
    input.write_all(b"second\n").unwrap();
    wait(&|| root.path().join("second").exists());
    input.write_all(b"/quit\n").unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            assert!(status.success());
            break;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            panic!("CLI failed to exit");
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    let pid = std::fs::read_to_string(root.path().join("grandchild")).unwrap();
    wait(&|| {
        let ps = Command::new("ps")
            .args(["-o", "stat=", "-p", pid.trim()])
            .output()
            .unwrap();
        let status = String::from_utf8_lossy(&ps.stdout);
        status.trim().is_empty() || status.trim().starts_with('Z')
    });
}
