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
