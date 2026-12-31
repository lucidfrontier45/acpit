// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! Headless CLI for a local workspace.

mod acp;

use std::io::Write as _;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use acpit_protocol::{ErrorCode, RpcError, RpcResult};
use acpit_transport::{
    CursorReportResponder, LocalWorkspaceClient, TerminalEvent, WorkspaceClient,
};
use clap::{Parser, Subcommand};
use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc;

#[derive(Debug, Parser)]
#[command(name = "acpit", version, about = "Headless workspace CLI")]
struct Cli {
    /// Workspace root directory
    #[arg(long)]
    workspace: PathBuf,
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Start a local Agent Client Protocol session
    Acp(acp::Options),
    /// Check connectivity with the host
    Ping,
    /// List a directory (workspace-relative POSIX path)
    Ls {
        #[arg(default_value = ".")]
        path: String,
    },
    /// Read a UTF-8 text file to stdout
    Read { path: String },
    /// Write a UTF-8 text file
    Write { path: String, content: String },
    /// Git operations scoped to the workspace
    Git {
        #[command(subcommand)]
        command: GitCommand,
    },
    /// Run a terminal session (default shell when no command is given)
    Term {
        #[arg(long, default_value_t = 80)]
        cols: u16,
        #[arg(long, default_value_t = 24)]
        rows: u16,
        /// Command and arguments, passed after --
        #[arg(last = true)]
        cmd: Vec<String>,
    },
    /// Watch the workspace for filesystem changes
    Watch,
}

#[derive(Debug, Subcommand)]
enum GitCommand {
    /// Show working tree status
    Status,
    /// Show a diff (unstaged by default)
    Diff {
        #[arg(long)]
        staged: bool,
        path: Option<String>,
    },
    /// Stage paths
    Stage { paths: Vec<String> },
    /// Commit staged changes
    Commit {
        #[arg(short, long)]
        message: String,
    },
}

fn init_tracing() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .try_init();
}

fn io_error(context: &str, err: std::io::Error) -> RpcError {
    RpcError::new(ErrorCode::Io, format!("{context}: {err}"))
}

#[tokio::main]
async fn main() -> ExitCode {
    init_tracing();
    let cli = Cli::parse();
    match run(cli).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

async fn run(cli: Cli) -> RpcResult<()> {
    let client: Arc<dyn WorkspaceClient> = Arc::new(LocalWorkspaceClient::open(&cli.workspace)?);
    let execution = match cli.command {
        Command::Acp(opts) => acp::run(client.clone(), &cli.workspace, opts).await,
        command => tokio::select! {
            result=dispatch(client.as_ref(),command)=>result,
            _=wait_for_interrupt()=>Ok(()),
        },
    };
    let shutdown = client.shutdown().await;
    match (execution, shutdown) {
        (Err(err), _) => Err(err),
        (Ok(()), Err(err)) => Err(err),
        (Ok(()), Ok(())) => Ok(()),
    }
}

#[cfg(windows)]
async fn wait_for_interrupt() {
    let ctrl_c = tokio::signal::ctrl_c();
    let ctrl_break = async {
        match tokio::signal::windows::ctrl_break() {
            Ok(mut event) => {
                let _ = event.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    tokio::pin!(ctrl_c);
    tokio::pin!(ctrl_break);
    tokio::select! {
        _ = &mut ctrl_c => {}
        _ = &mut ctrl_break => {}
    }
}

#[cfg(not(windows))]
async fn wait_for_interrupt() {
    let _ = tokio::signal::ctrl_c().await;
}

async fn dispatch(client: &dyn WorkspaceClient, command: Command) -> RpcResult<()> {
    match command {
        Command::Acp(_) => unreachable!("ACP handles interrupts separately"),
        Command::Ping => {
            let pong = client.ping(1).await?;
            println!("pong {pong}");
            Ok(())
        }
        Command::Ls { path } => {
            for entry in client.list_dir(&path).await? {
                let kind = if entry.is_symlink {
                    'l'
                } else if entry.is_dir {
                    'd'
                } else {
                    'f'
                };
                println!("{kind} {:>10} {}", entry.size, entry.path);
            }
            Ok(())
        }
        Command::Read { path } => {
            let content = client.read_text_file(&path).await?;
            let mut stdout = tokio::io::stdout();
            stdout
                .write_all(content.as_bytes())
                .await
                .map_err(|err| io_error("writing stdout", err))?;
            stdout
                .flush()
                .await
                .map_err(|err| io_error("writing stdout", err))?;
            Ok(())
        }
        Command::Write { path, content } => client.write_text_file(&path, &content).await,
        Command::Git { command } => match command {
            GitCommand::Status => {
                for entry in client.git_status().await? {
                    match entry.original_path {
                        Some(original) => println!(
                            "{}{} {} <- {}",
                            entry.index, entry.worktree, entry.path, original
                        ),
                        None => println!("{}{} {}", entry.index, entry.worktree, entry.path),
                    }
                }
                Ok(())
            }
            GitCommand::Diff { staged, path } => {
                let diff = client.git_diff(path.as_deref(), staged).await?;
                let mut stdout = tokio::io::stdout();
                stdout
                    .write_all(diff.as_bytes())
                    .await
                    .map_err(|err| io_error("writing stdout", err))?;
                stdout
                    .flush()
                    .await
                    .map_err(|err| io_error("writing stdout", err))?;
                Ok(())
            }
            GitCommand::Stage { paths } => client.git_stage(paths).await,
            GitCommand::Commit { message } => client.git_commit(&message).await,
        },
        Command::Term { cols, rows, cmd } => run_term(client, cols, rows, cmd).await,
        Command::Watch => run_watch(client).await,
    }
}

async fn run_term(
    client: &dyn WorkspaceClient,
    cols: u16,
    rows: u16,
    cmd: Vec<String>,
) -> RpcResult<()> {
    let session = client
        .term_open(
            cols,
            rows,
            None,
            if cmd.is_empty() { None } else { Some(cmd) },
        )
        .await?;
    let (stdin_tx, mut stdin_rx) = mpsc::channel::<Vec<u8>>(32);
    // Line-oriented stdin reader on a dedicated thread so the async loop never blocks.
    std::thread::spawn(move || {
        use std::io::Read;
        let mut stdin = std::io::stdin();
        let mut buf = [0u8; 4096];
        let mut pending: Vec<u8> = Vec::new();
        loop {
            match stdin.read(&mut buf) {
                Ok(0) => {
                    if !pending.is_empty() {
                        let _ = stdin_tx.blocking_send(std::mem::take(&mut pending));
                    }
                    break;
                }
                Ok(n) => {
                    pending.extend_from_slice(&buf[..n]);
                    if let Some(pos) = pending.iter().rposition(|byte| *byte == b'\n') {
                        let line: Vec<u8> = pending.drain(..=pos).collect();
                        if stdin_tx.blocking_send(line).is_err() {
                            break;
                        }
                    }
                }
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
    });

    let mut stdout = tokio::io::stdout();
    let mut responder = CursorReportResponder::new();
    let mut stdin_open = true;
    loop {
        tokio::select! {
            event = session.recv() => {
                match event? {
                    Some(TerminalEvent::Output(data)) => {
                        stdout.write_all(&data).await.map_err(|err| io_error("writing stdout", err))?;
                        stdout.flush().await.map_err(|err| io_error("writing stdout", err))?;
                        let responses = responder.feed(&data);
                        if !responses.is_empty() {
                            session.input(responses).await?;
                        }
                    }
                    Some(TerminalEvent::Exit { .. }) => {}
                    None => break,
                }
            }
            input = stdin_rx.recv(), if stdin_open => {
                match input {
                    Some(bytes) => session.input(bytes).await?,
                    None => stdin_open = false,
                }
            }
        }
    }
    Ok(())
}

async fn run_watch(client: &dyn WorkspaceClient) -> RpcResult<()> {
    let mut receiver = client.subscribe_fs().await?;
    loop {
        let lines: Vec<String> = match receiver.recv().await {
            Ok(change) => {
                if change.is_full_reload() {
                    vec!["*".to_string()]
                } else {
                    change.paths
                }
            }
            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => vec!["*".to_string()],
            Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
        };
        {
            let stdout = std::io::stdout();
            let mut lock = stdout.lock();
            for line in lines {
                writeln!(lock, "{line}").map_err(|err| io_error("writing stdout", err))?;
            }
            lock.flush()
                .map_err(|err| io_error("writing stdout", err))?;
        }
    }
    Ok(())
}
