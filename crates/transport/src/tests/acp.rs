// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! Exercise the actual pipes with a scripted agent, without model or network access.

use crate::{
    LocalWorkspaceClient, WorkspaceClient,
    acp::{AgentConfig, Session, Update},
};
use acpit_protocol::ErrorCode;
use std::sync::Arc;

fn mock(exchange: &[(&str, &str)]) -> AgentConfig {
    #[cfg(windows)]
    let (command, mut args) = (
        "powershell",
        vec![
            "-NoProfile".into(),
            "-NonInteractive".into(),
            "-Command".into(),
        ],
    );
    #[cfg(not(windows))]
    let (command, mut args) = ("sh", vec!["-c".into()]);
    let mut script = String::new();
    for (expect, reply) in exchange {
        #[cfg(windows)]
        {
            if !expect.is_empty() {
                script +=
                    &format!("if (-not ([Console]::ReadLine()).Contains('{expect}')) {{exit 42}};");
            }
            if !reply.is_empty() {
                script += &format!("[Console]::WriteLine('{reply}');");
            }
        }
        #[cfg(not(windows))]
        {
            if !expect.is_empty() {
                script += &format!(
                    "IFS= read -r line; case \"$line\" in *'{expect}'*) ;; *) exit 42;; esac; "
                );
            }
            if !reply.is_empty() {
                script += &format!("printf '%s\\n' '{reply}'; ");
            }
        }
    }
    args.push(script);
    AgentConfig {
        command: command.into(),
        args,
        env: Default::default(),
    }
}

const INIT: (&str, &str) = (
    "initialize",
    r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}"#,
);
const NEW: (&str, &str) = (
    "session/new",
    r#"{"jsonrpc":"2.0","id":2,"result":{"sessionId":"s"}}"#,
);

#[tokio::test]
async fn full_inbox_still_shuts_down_and_closed_pipes_fail() {
    use std::time::Duration;
    let dir = tempfile::tempdir().unwrap();
    let client = LocalWorkspaceClient::open(dir.path()).unwrap();
    let events = client.subscribe_acp().await.unwrap();
    let flood = mock(
        &[(
            "",
            r#"{"jsonrpc":"2.0","method":"session/update","params":{}}"#,
        ); 64],
    );
    client
        .acp_spawn(flood.command, flood.args, flood.env)
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        while events.capacity() != 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        client
            .acp_send("x".repeat(acpit_protocol::limits::MAX_ACP_SIZE + 1))
            .await
            .unwrap_err()
            .code,
        ErrorCode::PayloadTooLarge
    );
    assert_eq!(
        client.acp_send("not json".into()).await.unwrap_err().code,
        ErrorCode::Protocol
    );
    drop(events);
    tokio::time::timeout(Duration::from_secs(3), client.shutdown())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        client.acp_send("{}".into()).await.unwrap_err().code,
        ErrorCode::Cancelled
    );
}

#[tokio::test]
async fn mismatched_id_and_crash_fail_without_hanging() {
    let dir = tempfile::tempdir().unwrap();
    let client = Arc::new(LocalWorkspaceClient::open(dir.path()).unwrap());
    for (reply, expected) in [
        (
            r#"{"jsonrpc":"2.0","id":42,"result":{"protocolVersion":1}}"#,
            ErrorCode::Protocol,
        ),
        ("", ErrorCode::Disconnected),
    ] {
        let err = Session::connect(client.clone(), mock(&[("initialize", reply)]))
            .await
            .err()
            .unwrap();
        assert_eq!(err.code, expected);
    }
    client.shutdown().await.unwrap();
}

#[tokio::test]
async fn silent_prompt_times_out_and_shutdown_reaps_agent() {
    let dir = tempfile::tempdir().unwrap();
    let client = Arc::new(LocalWorkspaceClient::open(dir.path()).unwrap());
    let mut session = Session::connect(
        client.clone(),
        mock(&[INIT, NEW, ("session/prompt", ""), ("never", "")]),
    )
    .await
    .unwrap();
    session.prompt("test").await.unwrap();
    tokio::time::pause();
    tokio::time::advance(std::time::Duration::from_secs(601)).await;
    assert_eq!(
        session.next_update().await.unwrap_err().code,
        ErrorCode::Timeout
    );
    tokio::time::resume();
    client.shutdown().await.unwrap();
    assert_eq!(
        session.next_update().await.unwrap_err().code,
        ErrorCode::Disconnected
    );
}

#[tokio::test]
async fn reverse_calls_and_permissions_do_not_collide_with_prompt_id() {
    use serde_json::json;
    let dir = tempfile::tempdir().unwrap();
    let client = Arc::new(LocalWorkspaceClient::open(dir.path()).unwrap());
    let path = dir.path().join("file.txt");
    let request = |method: &str, params: serde_json::Value| {
        json!({"jsonrpc":"2.0","id":3,"method":method,"params":params}).to_string()
    };
    let write = request(
        "fs/write_text_file",
        json!({"sessionId":"s","path":path,"content":"one\ntwo"}),
    );
    let read = request(
        "fs/read_text_file",
        json!({"sessionId":"s","path":path,"line":2}),
    );
    let escape = request(
        "fs/read_text_file",
        json!({"sessionId":"s","path":dir.path().join("../outside")}),
    );
    let unknown = request("not/a_method", json!({"sessionId":"s"}));
    let permission = request(
        "session/request_permission",
        json!({"sessionId":"s","toolCall":{"title":"Run test","toolCallId":"t"},"options":[{"name":"Allow","kind":"allow_once","optionId":"yes"},{"name":"Reject","kind":"reject_once","optionId":"no"}]}),
    );
    let config = mock(&[
        INIT,
        NEW,
        ("session/prompt", &write),
        ("result", &read),
        ("two", &escape),
        ("-32602", &unknown),
        ("-32601", &permission),
        ("yes", &permission),
        ("no", &permission),
        (
            "cancelled",
            r#"{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}"#,
        ),
    ]);
    let mut s = Session::connect(client.clone(), config).await.unwrap();
    s.prompt("test").await.unwrap();
    for answer in [Some("yes"), Some("no"), None] {
        let Update::Permission { id, .. } = s.next_update().await.unwrap() else {
            panic!("missing permission")
        };
        assert!(s.answer(&id, Some("invalid")).await.is_err());
        s.answer(&id, answer).await.unwrap();
        assert!(s.answer(&id, answer).await.is_err());
    }
    assert_eq!(
        s.next_update().await.unwrap(),
        Update::Complete("end_turn".into())
    );
    assert_eq!(std::fs::read_to_string(path).unwrap(), "one\ntwo");
    client.shutdown().await.unwrap();
}

// Exercise the full terminal protocol, including a waiter concurrent with a kill.
// PowerShell is available on the Windows ConPTY target; other targets use the
// portable output test below.
#[cfg(windows)]
#[tokio::test]
async fn terminal_wait_output_kill_and_release() {
    let script = r#"
$ErrorActionPreference='Stop'
function readMessage { [Console]::ReadLine() | ConvertFrom-Json }
function reply($id,$body) {
    [Console]::WriteLine((@{jsonrpc='2.0';id=$id;result=$body}|ConvertTo-Json -Depth 8 -Compress))
}
function request($id,$name,$body) {
    $body.sessionId='s'
    [Console]::WriteLine((@{jsonrpc='2.0';id=$id;method="terminal/$name";params=$body}|ConvertTo-Json -Depth 8 -Compress))
}
reply (readMessage).id @{protocolVersion=1}
reply (readMessage).id @{sessionId='s'}
$prompt=readMessage
request 4 create @{command='cmd.exe';args=@('/d','/c','echo ACP-test');outputByteLimit=1024}
$key=(readMessage).result.terminalId
request 5 wait_for_exit @{terminalId=$key}
if ((readMessage).result.exitCode -ne 0) {exit 41}
request 6 output @{terminalId=$key}
$data=(readMessage).result
if ($data.output -notmatch 'ACP-test' -or $data.exitStatus.exitCode -ne 0){exit 42}
request 7 release @{terminalId=$key}
$null=readMessage
request 8 output @{terminalId=$key}
if (!(readMessage).error){exit 43}
request 9 create @{command='cmd.exe';args=@('/d','/q')}
$key=(readMessage).result.terminalId
request 10 wait_for_exit @{terminalId=$key}
request 11 kill @{terminalId=$key}
$a=readMessage
$b=readMessage
if ($a.error -or $b.error -or ($a.id+$b.id) -ne 21){exit 44}
reply $prompt.id @{stopReason='end_turn'}
"#;
    let dir = tempfile::tempdir().unwrap();
    let client = Arc::new(LocalWorkspaceClient::open(dir.path()).unwrap());
    let mut config = mock(&[]);
    *config.args.last_mut().unwrap() = script.into();
    let mut s = Session::connect(client.clone(), config).await.unwrap();
    s.prompt("test").await.unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(20), async {
        while s.busy() {
            s.next_update().await.unwrap();
        }
    })
    .await
    .unwrap();
    client.shutdown().await.unwrap();
}

#[tokio::test]
async fn terminal_events_reach_client() {
    let dir = tempfile::tempdir().unwrap();
    let client = Arc::new(LocalWorkspaceClient::open(dir.path()).unwrap());
    #[cfg(windows)]
    let create = r#"{"jsonrpc":"2.0","id":5,"method":"terminal/create","params":{"sessionId":"s","command":"cmd.exe","args":["/d","/c","echo ACP-marker"]}}"#;
    #[cfg(not(windows))]
    let create = r#"{"jsonrpc":"2.0","id":5,"method":"terminal/create","params":{"sessionId":"s","command":"echo","args":["ACP-marker"]}}"#;
    let config = mock(&[
        INIT,
        NEW,
        ("session/prompt", create),
        ("terminalId", ""),
        (
            "session/cancel",
            r#"{"jsonrpc":"2.0","id":3,"result":{"stopReason":"cancelled"}}"#,
        ),
    ]);
    let mut s = Session::connect(client.clone(), config).await.unwrap();
    s.prompt("test").await.unwrap();
    let mut bytes = Vec::new();
    tokio::time::timeout(std::time::Duration::from_secs(15), async {
        while !String::from_utf8_lossy(&bytes).contains("ACP-marker") {
            if let Update::Terminal { data, .. } = s.next_update().await.unwrap() {
                bytes.extend(data);
            }
        }
    })
    .await
    .unwrap();
    s.cancel().await.unwrap();
    client.shutdown().await.unwrap();
}

#[tokio::test]
async fn streams_then_cancels_and_restarts() {
    let dir = tempfile::tempdir().unwrap();
    let client = Arc::new(LocalWorkspaceClient::open(dir.path()).unwrap());
    let config = mock(&[
        INIT,
        NEW,
        (
            "session/prompt",
            r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"one"}}}}"#,
        ),
        (
            "",
            r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"two"}}}}"#,
        ),
        (
            "session/cancel",
            r#"{"jsonrpc":"2.0","id":3,"result":{"stopReason":"cancelled"}}"#,
        ),
    ]);
    let mut session = Session::connect(client.clone(), config).await.unwrap();
    session.prompt("hello").await.unwrap();
    assert_eq!(
        session.prompt("again").await.unwrap_err().code,
        ErrorCode::Conflict
    );
    for text in ["one", "two"] {
        assert_eq!(
            session.next_update().await.unwrap(),
            Update::Text(text.into())
        );
    }
    session.cancel().await.unwrap();
    assert_eq!(
        session.next_update().await.unwrap(),
        Update::Complete("cancelled".into())
    );
    assert!(!session.busy());
    assert_eq!(
        session.next_update().await.unwrap_err().code,
        ErrorCode::Disconnected
    );
    client.acp_stop().await.unwrap();
    let mut session = Session::connect(
        client.clone(),
        mock(&[INIT, NEW, ("session/prompt", "bad")]),
    )
    .await
    .unwrap();
    session.prompt("test").await.unwrap();
    assert_eq!(
        session.next_update().await.unwrap_err().code,
        ErrorCode::Protocol
    );
    client.shutdown().await.unwrap();
}

#[tokio::test]
#[ignore = "requires local pi-bolt; creates an empty session without prompting a model"]
async fn pi_bolt_handshake() {
    let dir = tempfile::tempdir().unwrap();
    let client = Arc::new(LocalWorkspaceClient::open(dir.path()).unwrap());
    let _session = Session::connect(client.clone(), AgentConfig::default())
        .await
        .unwrap();
    client.shutdown().await.unwrap();
}

#[tokio::test]
async fn aliased_workspace_advertises_the_host_path_for_delegated_reads() {
    use serde_json::json;
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("actual");
    let alias = dir.path().join("alias");
    std::fs::create_dir(&real).unwrap();
    std::fs::write(real.join("note.txt"), "alias-marker").unwrap();
    #[cfg(windows)]
    assert!(
        std::process::Command::new("cmd.exe")
            .args(["/d", "/c", "mklink", "/J"])
            .arg(&alias)
            .arg(&real)
            .status()
            .unwrap()
            .success()
    );
    #[cfg(not(windows))]
    std::os::unix::fs::symlink(&real, &alias).unwrap();
    let client = Arc::new(LocalWorkspaceClient::open(alias).unwrap());
    let cwd = client.acp_cwd();
    assert_eq!(cwd.file_name().unwrap(), "actual");
    let expected = format!("\"cwd\":{}", json!(cwd));
    let read=json!({"jsonrpc":"2.0","id":7,"method":"fs/read_text_file","params":{"sessionId":"s","path":cwd.join("note.txt")}}).to_string();
    let config = mock(&[
        INIT,
        (&expected, NEW.1),
        ("session/prompt", &read),
        (
            "alias-marker",
            r#"{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}"#,
        ),
    ]);
    let mut session = Session::connect(client.clone(), config).await.unwrap();
    session.prompt("read").await.unwrap();
    assert_eq!(
        session.next_update().await.unwrap(),
        Update::Complete("end_turn".into())
    );
    client.shutdown().await.unwrap();
}

#[tokio::test]
async fn drains_pipelined_requests_before_agent_reads_large_replies() {
    use serde_json::json;
    let dir = tempfile::tempdir().unwrap();
    let client = Arc::new(LocalWorkspaceClient::open(dir.path()).unwrap());
    let path = client.acp_cwd().join("large.txt");
    let payload = "x".repeat(512 * 1024);
    std::fs::write(&path, format!("first-marker{payload}")).unwrap();
    let first = json!({"jsonrpc":"2.0","method":"fs/read_text_file","id":11,"params":{"sessionId":"s","path":path}});
    let second = json!({"jsonrpc":"2.0","method":"fs/write_text_file","id":12,"params":{"sessionId":"s","path":path,"content":payload}});
    std::fs::write(dir.path().join("requests"), format!("{first}\n{second}\n")).unwrap();
    let mut config = mock(&[INIT, NEW, ("session/prompt", "")]);
    let script = config.args.last_mut().unwrap();
    #[cfg(windows)]
    script.push_str("[Console]::Write([IO.File]::ReadAllText('requests'));if (![Console]::ReadLine().Contains('first-marker')) {exit 41};if (![Console]::ReadLine().Contains('result')) {exit 42};");
    #[cfg(not(windows))]
    script.push_str("cat requests; IFS= read -r a; IFS= read -r b; case $a in *first-marker*) ;; *) exit 41;; esac; case $b in *result*) ;; *) exit 42;; esac; ");
    let done = mock(&[(
        "",
        r#"{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}"#,
    )]);
    script.push_str(done.args.last().unwrap());
    let mut session = Session::connect(client.clone(), config).await.unwrap();
    session.prompt("pipeline").await.unwrap();
    assert_eq!(
        session.next_update().await.unwrap(),
        Update::Complete("end_turn".into())
    );
    assert_eq!(std::fs::read_to_string(path).unwrap(), payload);
    client.shutdown().await.unwrap();
}
