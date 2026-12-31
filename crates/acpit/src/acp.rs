// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! Headless ACP interaction. Only an interactive terminal can select a permission.

use acpit_protocol::{RpcError, RpcResult};
use acpit_transport::{
    WorkspaceClient,
    acp::{AgentConfig, Session, Update},
};
use std::{
    io::{self, IsTerminal, Write},
    path::Path,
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

pub(super) async fn run(
    client: Arc<dyn WorkspaceClient>,
    root: &Path,
    opts: Options,
) -> RpcResult<()> {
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
    let mut session = Session::connect(client.clone(), root, config.clone()).await?;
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
                    session = Session::connect(client.clone(), root, config.clone()).await?;
                    continue;
                }
                Some("") => continue,
                Some(text) => text.to_string(),
            }
        };
        session.prompt(&prompt).await?;
        let mut cancelling = false;
        while session.busy() {
            let update = tokio::select! {
                _=super::wait_for_interrupt()=>{
                    if cancelling{return Ok(());}
                    session.cancel().await?;
                    cancelling=true;
                    continue;
                },
                event=session.next_update()=>event?,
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
                    eprintln!("\nPermission: {}", params["toolCall"]);
                    let options = params["options"]
                        .as_array()
                        .ok_or_else(|| RpcError::invalid_argument("missing choices"))?;
                    let mut selected = None;
                    if interactive && !cancelling {
                        for (i, option) in options.iter().enumerate() {
                            eprintln!("{}: {} ({})", i + 1, option["name"], option["kind"]);
                        }
                        eprint!("Choice [Enter cancels]: ");
                        let line = tokio::select! {
                            _=super::wait_for_interrupt()=>{session.cancel().await?;cancelling=true;continue;}
                            line=input.as_mut().unwrap().recv()=>line.transpose()?,
                        };
                        selected = line
                            .as_deref()
                            .and_then(|s| s.trim().parse::<usize>().ok())
                            .and_then(|n| n.checked_sub(1))
                            .and_then(|n| options.get(n))
                            .and_then(|v| v["optionId"].as_str());
                    }
                    if selected.is_none() {
                        eprintln!("Permission cancelled");
                    }
                    session.answer(&id, selected).await?;
                }
                Update::Other(_) => {}
            }
        }
        if opts.prompt.is_some() {
            return Ok(());
        }
    }
}
