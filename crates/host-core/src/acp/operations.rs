// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! ACP reverse calls. Only terminals created by this agent are addressable.
use super::{AcpEvent, IO_WAIT, Write, disconnected, timed_out};
use crate::{
    fs,
    paths::{WorkspacePaths, child_path},
    terminal::{TermFinish, TermMessage, TerminalManager},
};
use acpit_protocol::{ErrorCode, RpcError, RpcResult, limits::MAX_ACP_SIZE};
use agent_client_protocol_schema::v1::{
    CreateTerminalRequest, ReadTextFileRequest, WriteTextFileRequest,
};
use serde_json::{Value, json};
use std::{collections::HashMap, path::Path, sync::Arc};
use tokio::{
    sync::{mpsc, watch},
    task::JoinSet,
};

#[derive(Default)]
struct Snapshot {
    bytes: Vec<u8>,
    truncated: bool,
    exit: Option<RpcResult<Value>>,
}
impl Snapshot {
    fn output(&self) -> RpcResult<Value> {
        let status = self.exit.clone().transpose()?;
        let mut result =
            json!({"output":String::from_utf8_lossy(&self.bytes),"truncated":self.truncated});
        if let Some(status) = status {
            result["exitStatus"] = status;
        }
        Ok(result)
    }

    async fn wait(mut rx: watch::Receiver<Self>) -> RpcResult<Value> {
        rx.wait_for(|s| s.exit.is_some())
            .await
            .ok()
            .and_then(|s| s.exit.clone())
            .unwrap_or_else(|| Err(missing()))
    }

    fn finish(message: Option<TermMessage>, finish: Option<TermFinish>) -> RpcResult<Value> {
        match message {
            Some(TermMessage::Exit { code: Some(code) }) => Ok(json!({"exitCode":code})),
            Some(TermMessage::Exit { code: None }) => Ok(json!({})),
            Some(TermMessage::Failed { error }) => Err(error),
            Some(TermMessage::Output(_)) => unreachable!("output handled by reader"),
            None => Self::closed(finish),
        }
    }

    fn closed(finish: Option<TermFinish>) -> RpcResult<Value> {
        // A full events queue can suppress the explicit Failed message.
        match finish {
            Some(TermFinish::ReadFailed(error)) => Err(error),
            Some(TermFinish::Closed) => Ok(json!({})),
            Some(TermFinish::TimedOut) => Err(RpcError::new(
                ErrorCode::Timeout,
                "terminal output drain timed out",
            )),
            _ => Err(RpcError::new(
                ErrorCode::Terminal,
                "terminal output ended without exit status",
            )),
        }
    }
}

#[cfg(test)]
#[path = "../tests/acp_output.rs"]
mod tests;

struct Terminal {
    snapshot: watch::Receiver<Snapshot>,
    reader: tokio::task::JoinHandle<()>,
}
pub(super) struct Operations {
    paths: Arc<WorkspacePaths>,
    manager: Arc<TerminalManager>,
    session: Option<String>,
    terminals: HashMap<String, Terminal>,
    waiting: JoinSet<RpcResult<()>>,
    tx: mpsc::Sender<Write>,
    events: mpsc::Sender<AcpEvent>,
}

fn bad(e: impl ToString) -> RpcError {
    RpcError::invalid_argument(e.to_string())
}
fn missing() -> RpcError {
    RpcError::new(ErrorCode::NotFound, "unknown ACP terminal")
}

async fn reply(tx: &mpsc::Sender<Write>, id: Value, result: RpcResult<Value>) -> RpcResult<()> {
    let mut msg = match result {
        Ok(value) => json!({"jsonrpc":"2.0","id":id,"result":value}),
        Err(e) => {
            let code = match e.code {
                ErrorCode::Unsupported => -32601,
                ErrorCode::InvalidArgument | ErrorCode::InvalidPath => -32602,
                _ => -32603,
            };
            json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":e.message}})
        }
    }
    .to_string();
    if msg.len() > MAX_ACP_SIZE {
        msg =
            json!({"jsonrpc":"2.0","id":id,"error":{"code":-32603,"message":"response too large"}})
                .to_string();
    }
    // The supervisor propagates write failures. Waiting for its acknowledgement
    // here would deadlock agents still writing pipelined requests to stdout.
    if msg.len() > MAX_ACP_SIZE {
        return Err(super::too_large());
    }
    tokio::time::timeout(
        IO_WAIT,
        tx.send(Write {
            line: msg,
            new_session_id: None,
            ack: None,
        }),
    )
    .await
    .map_err(|_| timed_out())?
    .map_err(|_| disconnected())
}

impl Operations {
    pub fn new(
        host: &crate::HostCore,
        tx: mpsc::Sender<Write>,
        events: mpsc::Sender<AcpEvent>,
    ) -> Self {
        Self {
            paths: host.paths.clone(),
            manager: host.terminals.clone(),
            session: None,
            terminals: HashMap::new(),
            waiting: JoinSet::new(),
            tx,
            events,
        }
    }

    fn relative(&self, path: &Path) -> RpcResult<String> {
        let path = child_path(path);
        let rel = path
            .strip_prefix(child_path(self.paths.root()))
            .map_err(|_| RpcError::invalid_path("outside ACP workspace"))?;
        if rel.as_os_str().is_empty() {
            return Ok(".".into());
        }
        let rel = rel
            .to_str()
            .ok_or_else(|| RpcError::invalid_path("invalid path"))?
            .replace(std::path::MAIN_SEPARATOR, "/");
        WorkspacePaths::parse_relative(&rel)?;
        Ok(rel)
    }

    pub async fn route(&mut self, mut msg: Value, pending: Option<&Value>) -> RpcResult<bool> {
        let Some(method) = msg["method"].as_str().map(str::to_owned) else {
            if self.session.is_none()
                && pending.is_some()
                && pending == msg.get("id")
                && let Some(id) = msg["result"]["sessionId"].as_str()
            {
                self.session = Some(id.into());
            }
            return Ok(false);
        };
        if msg.get("id").is_none() || method == "session/request_permission" {
            return Ok(false);
        }
        while let Some(done) = self.waiting.try_join_next() {
            done.map_err(bad)??;
        }
        let id = msg["id"].take();
        let params = msg["params"].take();
        let result =
            if self.session.is_none() || params["sessionId"].as_str() != self.session.as_deref() {
                Err(bad("invalid ACP session"))
            } else if method == "terminal/wait_for_exit" {
                if let Some(term) = params["terminalId"]
                    .as_str()
                    .and_then(|key| self.terminals.get(key))
                {
                    if self.waiting.len() >= 64 {
                        return Err(bad("too many terminal waiters"));
                    }
                    let rx = term.snapshot.clone();
                    let tx = self.tx.clone();
                    self.waiting
                        .spawn(async move { reply(&tx, id, Snapshot::wait(rx).await).await });
                    return Ok(true);
                }
                Err(missing())
            } else {
                self.execute(&method, params).await
            };
        reply(&self.tx, id, result).await?;
        Ok(true)
    }

    async fn execute(&mut self, method: &str, params: Value) -> RpcResult<Value> {
        match method {
            "fs/read_text_file" => {
                let r: ReadTextFileRequest = serde_json::from_value(params).map_err(bad)?;
                let start = r
                    .line
                    .unwrap_or(1)
                    .checked_sub(1)
                    .ok_or_else(|| bad("line numbers start at one"))?;
                let content =
                    fs::read_text_file(self.paths.clone(), self.relative(&r.path)?).await?;
                let text: String = content
                    .split_inclusive('\n')
                    .skip(start as usize)
                    .take(r.limit.unwrap_or(u32::MAX) as usize)
                    .collect();
                Ok(json!({"content":text}))
            }
            "fs/write_text_file" => {
                let r: WriteTextFileRequest = serde_json::from_value(params).map_err(bad)?;
                fs::write_text_file(self.paths.clone(), self.relative(&r.path)?, r.content).await?;
                Ok(json!({}))
            }
            "terminal/create" => {
                self.create(serde_json::from_value(params).map_err(bad)?)
                    .await
            }
            "terminal/output" | "terminal/kill" | "terminal/release" => {
                let id = params["terminalId"].as_str().ok_or_else(missing)?;
                let term = self.terminals.get(id).ok_or_else(missing)?;
                if method == "terminal/output" {
                    return term.snapshot.borrow().output();
                }
                if term.snapshot.borrow().exit.is_none() {
                    self.manager.close(id).await.or_else(|e| {
                        if e.code == ErrorCode::NotFound {
                            Ok(())
                        } else {
                            Err(e)
                        }
                    })?;
                }
                if method == "terminal/release"
                    && let Some(term) = self.terminals.remove(id)
                {
                    term.reader.abort();
                }
                Ok(json!({}))
            }
            _ => Err(RpcError::unsupported("unknown ACP client method")),
        }
    }

    async fn create(&mut self, r: CreateTerminalRequest) -> RpcResult<Value> {
        if self.terminals.len() >= 16 {
            return Err(bad("too many ACP terminals"));
        }
        let cwd = r.cwd.as_deref().map(|p| self.relative(p)).transpose()?;
        let limit = r
            .output_byte_limit
            .unwrap_or(1024 * 1024)
            .min(4 * 1024 * 1024) as usize;
        let mut cmd = vec![r.command];
        cmd.extend(r.args);
        let env = r.env.into_iter().map(|v| (v.name, v.value)).collect();
        let mut handle = self
            .manager
            .open_with_env(100, 30, cwd, Some(cmd), env)
            .await?;
        let id = handle.term_id;
        let key = id.clone();
        let (tx, snapshot) = watch::channel(Snapshot::default());
        let events = self.events.clone();
        let manager = self.manager.clone();
        let reader = tokio::spawn(async move {
            let mut responder = crate::CursorReportResponder::new();
            loop {
                match handle.events.recv().await {
                    Some(TermMessage::Output(data)) => {
                        // ConPTY can block startup until a cursor position is supplied.
                        let reply = responder.feed(&data);
                        if !reply.is_empty() {
                            let _ = manager.input(&key, reply).await;
                        }
                        tx.send_modify(|s| {
                            s.bytes.extend_from_slice(&data);
                            if s.bytes.len() > limit {
                                let mut cut = s.bytes.len() - limit;
                                while cut < s.bytes.len() && s.bytes[cut] & 0xc0 == 0x80 {
                                    cut += 1;
                                }
                                s.bytes.drain(..cut);
                                s.truncated = true;
                            }
                        });
                        if events
                            .send(AcpEvent::Terminal {
                                id: key.clone(),
                                data,
                            })
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                    other => {
                        let status = Snapshot::finish(other, handle.finish.borrow().clone());
                        tx.send_modify(|s| s.exit = Some(status));
                        break;
                    }
                }
            }
        });
        self.terminals
            .insert(id.clone(), Terminal { snapshot, reader });
        Ok(json!({"terminalId":id}))
    }

    pub async fn close(&mut self) {
        self.waiting.shutdown().await;
        for (id, term) in self.terminals.drain() {
            term.reader.abort();
            let _ = self.manager.close(&id).await;
        }
    }
}
