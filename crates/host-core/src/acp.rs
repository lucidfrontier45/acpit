// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! One supervised ACP child per workspace. Reader and writer never wait on each other.

mod operations;

use acpit_protocol::{ErrorCode, RpcError, RpcResult, limits::MAX_ACP_SIZE};
use serde_json::Value;
use std::{collections::HashMap, process::Stdio, time::Duration};
use tokio::{
    io::{self, AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::Command,
    sync::{mpsc, oneshot},
    task::JoinHandle,
    time::timeout,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AcpEvent {
    Message(String),
    Terminal { id: String, data: Vec<u8> },
    Failed(RpcError),
    Exited { code: Option<i32> },
}

const IO_WAIT: Duration = Duration::from_secs(10);
pub(crate) struct Write {
    line: String,
    new_session_id: Option<Value>,
    ack: Option<oneshot::Sender<RpcResult<()>>>,
}

// Own the process group, not just the immediate child. This also covers
// cancellation of the supervisor while the runtime is shutting down.
#[cfg(unix)]
struct AgentGroup(rustix::process::Pid);

#[cfg(unix)]
impl Drop for AgentGroup {
    fn drop(&mut self) {
        use rustix::process::{Signal, kill_process_group};
        if let Err(err) = kill_process_group(self.0, Signal::KILL)
            && err != rustix::io::Errno::SRCH
        {
            tracing::warn!(%err,"failed to terminate ACP process group");
        }
    }
}

#[derive(Default)]
pub(crate) struct Agent {
    subscription: Option<mpsc::Sender<AcpEvent>>,
    running: Option<Running>,
}
struct Running {
    writes: mpsc::Sender<Write>,
    stop: Option<oneshot::Sender<()>>,
    task: JoinHandle<()>,
}

fn disconnected() -> RpcError {
    RpcError::new(ErrorCode::Disconnected, "ACP channel closed")
}
fn timed_out() -> RpcError {
    RpcError::new(ErrorCode::Timeout, "ACP I/O timed out")
}
fn protocol() -> RpcError {
    RpcError::new(ErrorCode::Protocol, "invalid ACP JSON-RPC message")
}
fn too_large() -> RpcError {
    RpcError::new(ErrorCode::PayloadTooLarge, "ACP line exceeds 24 MiB")
}

impl Agent {
    pub fn subscribe(&mut self) -> RpcResult<mpsc::Receiver<AcpEvent>> {
        if self.running.as_ref().is_some_and(|r| r.task.is_finished()) {
            self.running = None;
        }
        if self.running.is_some() || self.subscription.as_ref().is_some_and(|s| !s.is_closed()) {
            return Err(RpcError::new(
                ErrorCode::Conflict,
                "already subscribed to ACP",
            ));
        }
        let (tx, rx) = mpsc::channel(32);
        self.subscription = Some(tx);
        Ok(rx)
    }

    pub fn sender(&self) -> RpcResult<mpsc::Sender<Write>> {
        self.running
            .as_ref()
            .map(|r| r.writes.clone())
            .ok_or_else(disconnected)
    }

    pub fn start(
        &mut self,
        host: &crate::HostCore,
        command: String,
        args: Vec<String>,
        env: HashMap<String, String>,
    ) -> RpcResult<()> {
        if self.running.is_some() {
            return Err(RpcError::new(ErrorCode::Conflict, "ACP already running"));
        }
        let events = self
            .subscription
            .take()
            .filter(|s| !s.is_closed())
            .ok_or_else(disconnected)?;
        let mut cmd = Command::new(command);
        cmd.args(args)
            .envs(env)
            .current_dir(host.root())
            .kill_on_drop(true)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
        #[cfg(unix)]
        cmd.process_group(0);
        let mut child = cmd.spawn()?;
        #[cfg(unix)]
        let group = AgentGroup(
            rustix::process::Pid::from_raw(child.id().expect("fresh child") as i32)
                .expect("positive PID"),
        );
        #[cfg(windows)]
        let job = crate::terminal::ProcessJob::from_handle(child.raw_handle());
        let mut input = child.stdin.take().unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap());
        let mut logs = child.stderr.take().unwrap();
        let (writes, mut rx) = mpsc::channel::<Write>(8);
        let (stop, stopped) = oneshot::channel();
        let mut ops = operations::Operations::new(host, writes.clone(), events.clone());
        // A session becomes active only on the matching session/new response.
        let (requested, request_id) = tokio::sync::watch::channel(None);
        let task = tokio::spawn(async move {
            let reader = async {
                while let Some((line, msg)) = read_message(&mut output).await? {
                    let pending = request_id.borrow().clone();
                    if ops.route(msg, pending.as_ref()).await? {
                        continue;
                    }
                    events
                        .send(AcpEvent::Message(line))
                        .await
                        .map_err(|_| disconnected())?;
                }
                Ok::<_, RpcError>(())
            };
            let writer = async {
                while let Some(Write {
                    mut line,
                    new_session_id,
                    ack,
                }) = rx.recv().await
                {
                    if new_session_id.is_some() {
                        requested.send_replace(new_session_id);
                    }
                    line.push('\n');
                    let result = timeout(IO_WAIT, input.write_all(line.as_bytes()))
                        .await
                        .map_err(|_| timed_out())
                        .and_then(|r| r.map_err(Into::into));
                    if let Some(ack) = ack {
                        let _ = ack.send(result.clone());
                    }
                    result?;
                }
                Ok(())
            };
            let stderr = async {
                // Drain without copying secrets from the agent into application logs.
                let _ = io::copy(&mut logs, &mut io::sink()).await;
                std::future::pending::<RpcResult<()>>().await
            };
            let result = tokio::select! {
                _=stopped=>None,
                _=events.closed()=>None,
                r=reader=>Some(r),
                r=writer=>Some(r),
                r=stderr=>Some(r),
            };
            drop(input);
            drop(rx);
            #[cfg(unix)]
            drop(group);
            ops.close().await;
            if !matches!(result, Some(Ok(())))
                || timeout(Duration::from_millis(500), child.wait())
                    .await
                    .is_err()
            {
                let _ = child.start_kill();
            }
            let code = child.wait().await.ok().and_then(|s| s.code());
            #[cfg(windows)]
            drop(job);
            if let Some(Err(e)) = result {
                let _ = timeout(Duration::from_secs(1), events.send(AcpEvent::Failed(e))).await;
            }
            let _ = timeout(
                Duration::from_secs(1),
                events.send(AcpEvent::Exited { code }),
            )
            .await;
        });
        self.running = Some(Running {
            task,
            writes,
            stop: Some(stop),
        });
        Ok(())
    }

    pub fn request_stop(&mut self) {
        self.subscription = None;
        if let Some(r) = &mut self.running {
            r.stop.take();
        }
    }

    pub async fn stop(&mut self) -> RpcResult<()> {
        self.request_stop();
        if let Some(r) = &mut self.running {
            (&mut r.task)
                .await
                .map_err(|e| RpcError::new(ErrorCode::Internal, e.to_string()))?;
        }
        self.running = None;
        Ok(())
    }
}

pub(crate) async fn send(tx: &mpsc::Sender<Write>, line: String) -> RpcResult<()> {
    let msg = validate(&line)?;
    let new_session_id = if msg["method"] == "session/new" {
        msg.get("id").cloned()
    } else {
        None
    };
    drop(msg);
    let (ack, wait) = oneshot::channel();
    timeout(
        IO_WAIT,
        tx.send(Write {
            line,
            new_session_id,
            ack: Some(ack),
        }),
    )
    .await
    .map_err(|_| timed_out())?
    .map_err(|_| disconnected())?;
    wait.await.map_err(|_| disconnected())?
}

fn validate(line: &str) -> RpcResult<Value> {
    if line.len() > MAX_ACP_SIZE {
        return Err(too_large());
    }
    if line.contains(['\n', '\r']) {
        return Err(protocol());
    }
    let v: Value = serde_json::from_str(line).map_err(|_| protocol())?;
    let id = v.get("id");
    if v["jsonrpc"] != "2.0" || id.is_some_and(|i| !(i.is_string() || i.is_i64() || i.is_u64())) {
        return Err(protocol());
    }
    let response = v.get("result").is_some() ^ v.get("error").is_some();
    if v.get("method").is_some() {
        if !v["method"].is_string() || v.get("result").is_some() || v.get("error").is_some() {
            return Err(protocol());
        }
    } else if id.is_none() || !response {
        return Err(protocol());
    }
    Ok(v)
}

async fn read_message(
    reader: &mut (impl AsyncBufRead + Unpin),
) -> RpcResult<Option<(String, Value)>> {
    let mut bytes = Vec::new();
    if reader
        .take(MAX_ACP_SIZE as u64 + 2)
        .read_until(b'\n', &mut bytes)
        .await?
        == 0
    {
        return Ok(None);
    }
    if bytes.pop() != Some(b'\n') {
        return Err(if bytes.len() > MAX_ACP_SIZE {
            too_large()
        } else {
            protocol()
        });
    }
    if bytes.last() == Some(&b'\r') {
        bytes.pop();
    }
    let line = String::from_utf8(bytes)
        .map_err(|_| RpcError::new(ErrorCode::InvalidEncoding, "invalid ACP UTF-8"))?;
    let msg = validate(&line)?;
    Ok(Some((line, msg)))
}
