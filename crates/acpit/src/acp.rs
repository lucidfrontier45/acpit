// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! Headless ACP interaction. Only an interactive terminal can select a permission.

use acpit_protocol::RpcResult;
use acpit_transport::{
    WorkspaceClient,
    acp::{AgentConfig, Session, Update},
};
use std::{
    io::{self, IsTerminal, Write},
    sync::Arc,
};
use tokio::sync::mpsc;

#[derive(Debug, clap::Args)]
pub(super) struct Options {
    /// Executable; defaults to pi-bolt --acp. Pass custom arguments after --.
    #[arg(long)]
    agent: Option<String>,
    /// Send one prompt, cancel any permission requests, then exit.
    #[arg(long)]
    prompt: Option<String>,
    #[arg(last = true)]
    args: Vec<String>,
}

struct Permission {
    id: serde_json::Value,
    params: serde_json::Value,
    token: String,
}

impl Permission {
    fn new(id: serde_json::Value, params: serde_json::Value) -> Self {
        // This challenge must be unpredictable to both the agent and pasted typeahead.
        let token = uuid::Uuid::new_v4().simple().to_string()[..8].to_owned();
        Self { id, params, token }
    }

    fn show(&self) {
        eprintln!("\nPermission: {}", self.params["toolCall"]);
        if let Some(options) = self.params["options"].as_array() {
            for (i, option) in options.iter().enumerate() {
                eprintln!("{}: {} ({})", i + 1, option["name"], option["kind"]);
            }
        }
        eprint!("Type {} <number> to choose (Enter cancels): ", self.token);
    }

    fn choice(&self, line: &str) -> Option<&str> {
        let (token, number) = line.trim().split_once(' ')?;
        if token != self.token {
            return None;
        }
        let index = number.trim().parse::<usize>().ok()?.checked_sub(1)?;
        self.params["options"].get(index)?["optionId"].as_str()
    }
}

#[cfg(test)]
#[path = "tests/acp.rs"]
mod tests;

fn lines() -> mpsc::Receiver<io::Result<String>> {
    let (tx, rx) = mpsc::channel(1);
    // A blocking Tokio stdin read would prevent runtime shutdown after Ctrl+C.
    std::thread::spawn(move || {
        for line in io::stdin().lines() {
            if tx.blocking_send(line).is_err() {
                break;
            }
        }
    });
    rx
}

pub(super) async fn run(client: Arc<dyn WorkspaceClient>, opts: Options) -> RpcResult<()> {
    let config = match opts.agent {
        Some(command) => AgentConfig {
            command,
            args: opts.args,
            env: Default::default(),
        },
        None => {
            let mut config = AgentConfig::default();
            config.args.extend(opts.args);
            config
        }
    };
    let interactive =
        opts.prompt.is_none() && io::stdin().is_terminal() && io::stderr().is_terminal();
    let mut input = opts.prompt.is_none().then(lines);
    let mut session = Session::connect(client.clone(), config.clone()).await?;
    if interactive {
        eprintln!("ACP • /new  /quit  Ctrl+C cancels generation");
    }
    loop {
        let prompt = if let Some(text) = &opts.prompt {
            text.clone()
        } else {
            if interactive {
                eprint!("> ");
            }
            let line = tokio::select! {
                _=super::wait_for_interrupt()=>return Ok(()),
                event=session.next_update()=>{event?;continue;}
                line=input.as_mut().unwrap().recv()=>line.transpose()?,
            };
            match line.as_deref().map(str::trim) {
                None | Some("/quit" | "/exit") => return Ok(()),
                Some("/new") => {
                    client.acp_stop().await?;
                    session = Session::connect(client.clone(), config.clone()).await?;
                    continue;
                }
                Some("") => continue,
                Some(text) => text.to_string(),
            }
        };
        session.prompt(&prompt).await?;
        if !drive_turn(&mut session, &mut input, interactive).await? || opts.prompt.is_some() {
            return Ok(());
        }
    }
}

/// Return false on a second interrupt. Dropping the turn retires every pending choice.
async fn drive_turn(
    session: &mut Session,
    input: &mut Option<mpsc::Receiver<io::Result<String>>>,
    interactive: bool,
) -> RpcResult<bool> {
    let mut pending = std::collections::VecDeque::<Permission>::new();
    let mut cancelling = false;
    while session.busy() {
        let update = tokio::select! {
            _=super::wait_for_interrupt()=>{
                if cancelling{return Ok(false);}
                session.cancel().await?;
                pending.clear();
                cancelling=true;
                continue;
            },
            event = session.next_update() => event?,
            line = async { input.as_mut().unwrap().recv().await }, if !pending.is_empty() => {
                let request = pending.pop_front().unwrap();
                let line = line.transpose()?.unwrap_or_default();
                let selected = request.choice(&line);
                if selected.is_none() { eprintln!("Permission cancelled"); }
                session.answer(&request.id, selected).await?;
                if let Some(next) = pending.front() { next.show(); }
                continue;
            }
        };
        match update {
            Update::Text(chunk) => {
                print!("{chunk}");
                io::stdout().flush()?;
            }
            Update::Thought(chunk) => eprint!("{chunk}"),
            Update::Tool(call) => eprintln!("\n[tool] {call}"),
            Update::Terminal { data, .. } => eprint!("{}", String::from_utf8_lossy(&data)),
            Update::Complete(reason) => {
                println!();
                if reason != "end_turn" {
                    eprintln!("[{reason}]");
                }
            }
            Update::Permission { id, params } => {
                if interactive && !cancelling {
                    let request = Permission::new(id, params);
                    if pending.is_empty() {
                        request.show();
                    }
                    pending.push_back(request);
                } else {
                    eprintln!("Permission cancelled: {}", params["toolCall"]);
                    session.answer(&id, None).await?;
                }
            }
            Update::Other(_) => {}
        }
    }

    Ok(true)
}
