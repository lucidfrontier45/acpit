// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! Chat lives for one workspace generation. Only the worker owns the ACP session.
use super::{AppState, Phase};
use crate::{
    bridge::BridgeHandle,
    model::{
        events::Event,
        markdown::{self, Block},
    },
    workspace::Client,
};
use acpit_protocol::RpcResult;
use acpit_transport::acp::{AgentConfig, Session, Update};
use rune::{TextEdit, Tx};
use rune_kit::shell::PaneState;
use serde_json::Value;
use std::time::Duration;
use tokio::sync::mpsc;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Status {
    Offline,
    Starting,
    Ready,
    Generating,
    Cancelling,
    Stopping,
}

pub(crate) enum Command {
    Prompt(String),
    Cancel,
    Answer(Value, Option<String>),
    Stop,
    New,
}
pub(crate) enum Notice {
    Ready,
    Update(Update),
    Markdown { blocks: Vec<Block>, start: bool },
    Closed(Option<String>),
}

pub(crate) enum Item {
    User(String),
    Reply(Vec<Block>),
    Thought(String, bool),
    Tool(Value, bool),
    Permission {
        id: Value,
        params: Value,
        answer: Option<String>,
    },
    Info(String),
}

pub(crate) struct Chat {
    pub(super) dismissed_terminals: std::collections::HashSet<String>,
    pub pane: PaneState,
    pub status: Status,
    pub items: Vec<Item>,
    pub input: TextEdit,
    pub(crate) sender: Option<mpsc::Sender<Command>>,
}
impl Default for Chat {
    fn default() -> Self {
        Self {
            dismissed_terminals: Default::default(),
            pane: PaneState::new(370.).range(290., 720.).collapsed(),
            status: Status::Offline,
            items: vec![],
            input: TextEdit::new(""),
            sender: None,
        }
    }
}

impl Chat {
    fn send(&self, cmd: Command) -> bool {
        self.sender
            .as_ref()
            .is_some_and(|tx| tx.try_send(cmd).is_ok())
    }

    fn invalidate(&mut self) {
        for item in &mut self.items {
            if let Item::Permission { answer, .. } = item
                && answer.is_none()
            {
                *answer = Some("Cancelled".into());
            }
        }
    }

    pub fn answer(&mut self, index: usize, choice: Option<usize>) {
        let Some(Item::Permission {
            id,
            params,
            answer: None,
        }) = self.items.get(index)
        else {
            return;
        };
        let (option, label) = if let Some(i) = choice {
            let row = &params["options"][i];
            let Some(value) = row["optionId"].as_str() else {
                return;
            };
            (
                Some(value.to_owned()),
                row["name"].as_str().unwrap_or(value).to_owned(),
            )
        } else {
            (None, "Cancelled".into())
        };
        if self.send(Command::Answer(id.clone(), option))
            && let Item::Permission { answer, .. } = &mut self.items[index]
        {
            *answer = Some(label);
        }
    }

    pub fn toggle_detail(&mut self, index: usize) {
        if let Some(Item::Tool(_, expanded) | Item::Thought(_, expanded)) =
            self.items.get_mut(index)
        {
            *expanded = !*expanded;
        }
    }
}

impl AppState {
    pub(crate) fn start_chat(&mut self, tx: &mut Tx) {
        if self.chat.status != Status::Offline {
            return;
        }
        let (Phase::Connected(_), Some(client), Some(jobs)) =
            (&self.phase, self.client.clone(), &self.jobs)
        else {
            self.notify_at("Open a folder to start ACP".into(), tx);
            return;
        };
        let (send, mut recv) = mpsc::channel(16);
        self.chat.sender = Some(send);
        self.chat.status = Status::Starting;
        let bridge = self.bridge.handle();
        let generation = self.generation;
        jobs.spawn(async move {
            let result = drive(&client, &mut recv, &bridge, generation).await;
            let cleanup = client.acp_stop().await;
            bridge.send(
                generation,
                Event::Chat(
                    Notice::Closed(result.and(cleanup).err().map(|e| e.to_string())),
                    None,
                ),
            );
        });
    }

    pub(crate) fn chat_action(&mut self, cmd: Command, tx: &mut Tx) {
        let next = match &cmd {
            Command::New => Status::Starting,
            Command::Stop => Status::Stopping,
            Command::Cancel => Status::Cancelling,
            Command::Prompt(_) => Status::Generating,
            Command::Answer(..) => return,
        };
        if !self.chat.send(cmd) {
            self.notify_at("ACP queue unavailable".into(), tx);
            return;
        }
        self.chat.status = next;
        if next == Status::Generating {
            let input = std::mem::replace(&mut self.chat.input, TextEdit::new(""));
            self.chat.items.push(Item::User(input.text.to_string()));
            tx.scroll_to_bottom("acp-history");
        } else {
            self.chat.invalidate();
        }
    }

    pub(crate) fn submit_chat(&mut self, tx: &mut Tx) {
        if self.chat.status == Status::Ready && !self.chat.input.text.trim().is_empty() {
            self.chat_action(Command::Prompt(self.chat.input.text.clone()), tx);
        }
    }

    pub(crate) fn chat_notice(&mut self, notice: Notice) {
        let chat = &mut self.chat;
        match notice {
            Notice::Ready => {
                chat.dismissed_terminals.clear();
                chat.items.clear();
                chat.status = Status::Ready;
            }
            Notice::Closed(error) => {
                chat.status = Status::Offline;
                chat.dismissed_terminals.clear();
                chat.sender = None;
                chat.invalidate();
                if let Some(reason) = error {
                    chat.items.push(Item::Info(reason));
                }
            }
            Notice::Markdown { blocks, start } => {
                if !start && let Some(Item::Reply(previous)) = chat.items.last_mut() {
                    *previous = blocks;
                } else {
                    chat.items.push(Item::Reply(blocks));
                }
            }
            Notice::Update(update) => match update {
                Update::Thought(text) => {
                    if let Some(Item::Thought(body, _)) = chat.items.last_mut() {
                        body.push_str(&text);
                    } else {
                        chat.items.push(Item::Thought(text, false));
                    }
                }
                Update::Tool(tool) => {
                    if let Some(Item::Tool(old, _)) = chat.items.iter_mut().rev().find(
                        |i| matches!(i,Item::Tool(v,_) if v["toolCallId"]==tool["toolCallId"]),
                    ) && let (Some(map), Some(fields)) = (old.as_object_mut(), tool.as_object())
                    {
                        map.extend(fields.clone());
                    } else {
                        chat.items.push(Item::Tool(tool, false));
                    }
                }
                Update::Terminal { id, data } => self.agent_output(&id, &data),
                Update::Permission { id, params } => {
                    if chat.status == Status::Generating {
                        chat.items.push(Item::Permission {
                            id,
                            params,
                            answer: None,
                        });
                        if !chat.pane.is_open() {
                            chat.pane.toggle();
                        }
                    }
                }
                Update::Complete(reason) => {
                    chat.invalidate();
                    if chat.status != Status::Stopping {
                        chat.status = Status::Ready;
                    }
                    if reason != "end_turn" {
                        chat.items.push(Item::Info(reason));
                    }
                }
                Update::Other(_) | Update::Text(_) => {}
            },
        }
    }
}

#[derive(Default)]
pub(crate) struct ReplyStream {
    pub(crate) text: String,
    published: bool,
}

impl ReplyStream {
    pub(crate) fn snapshot(&mut self) -> Notice {
        let start = !self.published;
        self.published = true;
        Notice::Markdown {
            blocks: markdown::parse(&self.text),
            start,
        }
    }
}

async fn drive(
    client: &Client,
    commands: &mut mpsc::Receiver<Command>,
    bridge: &BridgeHandle,
    generation: u64,
) -> RpcResult<()> {
    // Keep the Rune bridge bounded too: a permit is returned when the UI handles
    // the event or discards it after switching workspaces.
    let capacity = std::sync::Arc::new(tokio::sync::Semaphore::new(16));
    let emit = async |notice| {
        let permit = capacity
            .clone()
            .acquire_owned()
            .await
            .expect("local semaphore stays open");
        bridge.send(generation, Event::Chat(notice, Some(permit)));
    };
    loop {
        let mut session = tokio::select! {
            result = Session::connect(client.clone(), AgentConfig::default()) => result?,
            _ = commands.recv() => return Ok(()),
        };
        emit(Notice::Ready).await;
        let mut answer = ReplyStream::default();
        let mut cancelling = false;
        let mut dirty = false;
        let mut ticks = tokio::time::interval(Duration::from_millis(60));
        ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                cmd = commands.recv() => match cmd {
                    None | Some(Command::Stop) => return Ok(()),
                    Some(Command::New) => {
                        client.acp_stop().await?;
                        break;
                    }
                    Some(Command::Prompt(text)) => session.prompt(&text).await?,
                    Some(Command::Cancel) => {
                        session.cancel().await?;
                        cancelling = session.busy();
                    }
                    Some(Command::Answer(id, option)) => {
                        if session.busy() && !cancelling {
                            session.answer(&id, option.as_deref()).await?;
                        }
                    }
                },
                _ = ticks.tick(), if dirty => {
                    emit(answer.snapshot()).await;
                    dirty = false;
                }
                update = session.next_update() => match update? {
                    Update::Text(chunk) => {
                        answer.text.push_str(&chunk);
                        dirty = true;
                    }
                    Update::Permission { id, .. } if cancelling => session.answer(&id,None).await?,
                    Update::Other(_) => {}
                    output @ Update::Terminal { .. } => emit(Notice::Update(output)).await,
                    other => {
                        if dirty {
                            emit(answer.snapshot()).await;
                            dirty = false;
                        }
                        answer = ReplyStream::default();
                        if matches!(other, Update::Complete(_)) { cancelling = false; }
                        emit(Notice::Update(other)).await;
                    }
                }
            }
        }
    }
}
