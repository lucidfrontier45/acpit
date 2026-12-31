// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! Shared single-session ACP v1 client. The caller drives events and user actions.

use crate::{AcpEvent, WorkspaceClient};
use acpit_protocol::{ErrorCode, RpcError, RpcResult};
use agent_client_protocol_schema::{
    ProtocolVersion,
    v1::{InitializeResponse, NewSessionResponse},
};
use serde_json::{Value, json};
use std::{collections::HashMap, path::Path, sync::Arc, time::Duration};
use tokio::{
    sync::mpsc,
    time::{Instant, timeout_at},
};

#[derive(Debug, Clone)]
pub struct AgentConfig {
    pub command: String,
    pub args: Vec<String>,
    pub env: HashMap<String, String>,
}
impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            command: "pi-bolt".into(),
            args: vec!["--acp".into()],
            env: HashMap::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Update {
    Text(String),
    Thought(String),
    Tool(Value),
    Terminal { id: String, data: Vec<u8> },
    Permission { id: Value, params: Value },
    Complete(String),
    Other(Value),
}

pub struct Session {
    client: Arc<dyn WorkspaceClient>,
    events: mpsc::Receiver<AcpEvent>,
    session: String,
    serial: u64,
    pending: Option<Instant>,
    permissions: HashMap<Value, Vec<String>>,
}

fn invalid(reason: impl ToString) -> RpcError {
    RpcError::new(ErrorCode::Protocol, reason.to_string())
}
fn expired() -> RpcError {
    RpcError::new(ErrorCode::Timeout, "ACP response timeout")
}

impl Session {
    pub async fn connect(
        client: Arc<dyn WorkspaceClient>,
        root: &Path,
        config: AgentConfig,
    ) -> RpcResult<Self> {
        let cwd = std::path::absolute(root)?
            .into_os_string()
            .into_string()
            .map_err(|_| RpcError::invalid_path("ACP requires UTF-8 cwd"))?;
        let events = client.subscribe_acp().await?;
        client
            .acp_spawn(config.command, config.args, config.env)
            .await?;
        let mut session = Self {
            client,
            events,
            session: String::new(),
            serial: 0,
            pending: None,
            permissions: HashMap::new(),
        };
        if let Err(e) = session.initialize(cwd).await {
            session.client.acp_stop().await?;
            return Err(e);
        }
        Ok(session)
    }

    async fn initialize(&mut self, cwd: String) -> RpcResult<()> {
        let init: InitializeResponse = serde_json::from_value(
            self.call(
                "initialize",
                json!({
                    "protocolVersion":1,"clientCapabilities":{"fs":{"readTextFile":true,"writeTextFile":true},"terminal":true},
                    "clientInfo":{"name":"acpit","version":env!("CARGO_PKG_VERSION")}
                }),
            )
            .await?,
        )
        .map_err(invalid)?;
        if init.protocol_version != ProtocolVersion::V1 {
            return Err(invalid("unsupported ACP protocol version"));
        }
        let response: NewSessionResponse = serde_json::from_value(
            self.call("session/new", json!({"cwd":cwd,"mcpServers":[]}))
                .await?,
        )
        .map_err(invalid)?;
        self.session = response.session_id.to_string();
        Ok(())
    }

    async fn request(&mut self, method: &str, params: Value) -> RpcResult<()> {
        self.serial += 1;
        self.client
            .acp_send(
                json!({"jsonrpc":"2.0","id":self.serial,"method":method,"params":params})
                    .to_string(),
            )
            .await
    }

    async fn call(&mut self, method: &str, params: Value) -> RpcResult<Value> {
        self.request(method, params).await?;
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let msg = timeout_at(deadline, self.receive())
                .await
                .map_err(|_| expired())??;
            if msg.get("method").is_none() {
                return self.response(msg);
            }
            if msg.get("id").is_some() {
                return Err(invalid("unexpected request during ACP initialization"));
            }
        }
    }

    async fn receive(&mut self) -> RpcResult<Value> {
        Self::message(self.events.recv().await)
    }

    fn message(event: Option<AcpEvent>) -> RpcResult<Value> {
        match event {
            Some(AcpEvent::Message(line)) => serde_json::from_str(&line).map_err(invalid),
            Some(AcpEvent::Terminal { .. }) => {
                Err(invalid("terminal output before session initialization"))
            }
            Some(AcpEvent::Failed(e)) => Err(e),
            Some(AcpEvent::Exited { code }) => Err(RpcError::new(
                ErrorCode::Disconnected,
                format!("agent exited ({code:?})"),
            )),
            None => Err(RpcError::new(ErrorCode::Disconnected, "agent disconnected")),
        }
    }

    fn response(&self, mut msg: Value) -> RpcResult<Value> {
        if msg["id"] != self.serial {
            return Err(invalid("unexpected ACP response id"));
        }
        if let Some(error) = msg.get("error") {
            return Err(invalid(error));
        }
        Ok(msg["result"].take())
    }

    pub fn busy(&self) -> bool {
        self.pending.is_some()
    }

    pub async fn prompt(&mut self, text: &str) -> RpcResult<()> {
        if self.busy() {
            return Err(RpcError::new(ErrorCode::Conflict, "prompt already running"));
        }
        self.request(
            "session/prompt",
            json!({"sessionId":self.session,"prompt":[{"type":"text","text":text}]}),
        )
        .await?;
        self.pending = Some(Instant::now() + Duration::from_secs(600));
        Ok(())
    }

    pub async fn cancel(&mut self) -> RpcResult<()> {
        if self.busy() {
            for id in self.permissions.keys().cloned().collect::<Vec<_>>() {
                self.answer(&id, None).await?;
            }
            self.client.acp_send(json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":self.session}}).to_string()).await?;
            self.pending = Some(Instant::now() + Duration::from_secs(15));
        }
        Ok(())
    }

    pub async fn answer(&mut self, id: &Value, option: Option<&str>) -> RpcResult<()> {
        let choices = self
            .permissions
            .get(id)
            .ok_or_else(|| RpcError::invalid_argument("no such permission request"))?;
        let outcome = match option {
            Some(choice) if choices.iter().any(|c| c == choice) => {
                json!({"outcome":"selected","optionId":choice})
            }
            Some(_) => return Err(RpcError::invalid_argument("unknown permission option")),
            None => json!({"outcome":"cancelled"}),
        };
        self.client
            .acp_send(json!({"jsonrpc":"2.0","id":id,"result":{"outcome":outcome}}).to_string())
            .await?;
        self.permissions.remove(id);
        Ok(())
    }

    pub async fn next_update(&mut self) -> RpcResult<Update> {
        let event = match self.pending {
            Some(deadline) => match timeout_at(deadline, self.events.recv()).await {
                Ok(event) => event,
                Err(_) => {
                    self.pending = None;
                    self.permissions.clear();
                    return Err(expired());
                }
            },
            None => self.events.recv().await,
        };
        if let Some(AcpEvent::Terminal { id, data }) = event {
            return Ok(Update::Terminal { id, data });
        }
        let mut msg = Self::message(event).inspect_err(|_| {
            self.pending = None;
            self.permissions.clear();
        })?;
        if msg.get("method").is_none() {
            if !self.busy() {
                return Err(invalid("unsolicited ACP response"));
            }
            self.pending = None;
            self.permissions.clear();
            let result = self.response(msg)?;
            return Ok(Update::Complete(
                result["stopReason"]
                    .as_str()
                    .ok_or_else(|| invalid("missing stop reason"))?
                    .into(),
            ));
        }
        let mut params = msg["params"].take();
        if let Some(id) = msg.get("id") {
            if msg["method"] != "session/request_permission"
                || params["sessionId"] != self.session
                || !self.busy()
                || self.permissions.contains_key(id)
            {
                return Err(invalid("unexpected ACP request"));
            }
            let choices = params["options"]
                .as_array()
                .ok_or_else(|| invalid("missing permission options"))?
                .iter()
                .filter_map(|v| v["optionId"].as_str().map(String::from))
                .collect();
            self.permissions.insert(id.clone(), choices);
            return Ok(Update::Permission {
                id: id.clone(),
                params,
            });
        }
        if msg["method"] != "session/update" || params["sessionId"] != self.session {
            return Ok(Update::Other(params));
        }
        let update = params["update"].take();
        let text = update["content"]["text"].as_str();
        Ok(match (update["sessionUpdate"].as_str(), text) {
            (Some("agent_message_chunk"), Some(text)) => Update::Text(text.into()),
            (Some("agent_thought_chunk"), Some(text)) => Update::Thought(text.into()),
            (Some("tool_call" | "tool_call_update"), _) => Update::Tool(update),
            _ => Update::Other(update),
        })
    }
}
