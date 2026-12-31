// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! PTY session manager with isolated reader, aggregator and waiter paths.

use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use acpit_protocol::{ErrorCode, RpcError, RpcResult};
use portable_pty::{Child, ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use tokio::sync::{mpsc, oneshot, watch};

use crate::paths::WorkspacePaths;

const EVENTS_CAPACITY: usize = 64;
const CHUNKS_CAPACITY: usize = 16;
const MAX_CHUNK_SIZE: usize = 16 * 1024;
const FLUSH_INTERVAL_MS: u64 = 6;
const DEFAULT_CLEANUP_TIMEOUT_MS: u64 = 5_000;

/// Messages delivered to a terminal consumer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TermMessage {
    Output(Vec<u8>),
    Exit { code: Option<i32> },
    Failed { error: RpcError },
}

/// How a terminal session ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TermFinish {
    /// Child exited and all output was delivered before Exit.
    Completed,
    /// Session was closed or dropped by the consumer.
    Closed,
    /// Drain timed out; output may be incomplete.
    TimedOut,
    /// The reader stopped before EOF, possibly leaving output unread.
    ReadFailed(RpcError),
}

/// Registered terminal session returned by open.
#[derive(Debug)]
pub struct TerminalHandle {
    pub term_id: String,
    pub events: mpsc::Receiver<TermMessage>,
    pub finish: watch::Receiver<Option<TermFinish>>,
}

enum Chunk {
    Data(Vec<u8>),
    Eof,
    Error(String),
}

struct WaitOutcome {
    code: Option<i32>,
}

/// OS-level grouping for the PTY child so that termination reaches descendants too.
///
/// On Windows the child is placed in a job object with KILL_ON_JOB_CLOSE. Killing
/// only the direct child leaves grandchildren (for example a CLI launched from the
/// interactive shell) alive after the session ends.
pub(crate) struct ProcessJob {
    #[cfg(windows)]
    handle: Option<std::os::windows::io::OwnedHandle>,
}

impl ProcessJob {
    #[cfg(windows)]
    fn attach(child: &(dyn Child + Send + Sync)) -> Self {
        Self::from_handle(child.as_raw_handle())
    }

    #[cfg(windows)]
    pub(crate) fn from_handle(process: Option<std::os::windows::io::RawHandle>) -> Self {
        use std::ffi::c_void;
        use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};

        #[repr(C)]
        struct BasicLimitInformation {
            per_process_user_time_limit: i64,
            per_job_user_time_limit: i64,
            limit_flags: u32,
            minimum_working_set_size: usize,
            maximum_working_set_size: usize,
            active_process_limit: u32,
            affinity: usize,
            priority_class: u32,
            scheduling_class: u32,
        }

        #[repr(C)]
        struct IoCounters {
            read_operation_count: u64,
            write_operation_count: u64,
            other_operation_count: u64,
            read_transfer_count: u64,
            write_transfer_count: u64,
            other_transfer_count: u64,
        }

        #[repr(C)]
        struct ExtendedLimitInformation {
            basic_limit_information: BasicLimitInformation,
            io_info: IoCounters,
            process_memory_limit: usize,
            job_memory_limit: usize,
            peak_process_memory_used: usize,
            peak_job_memory_used: usize,
        }

        type Handle = *mut c_void;
        const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x2000;
        const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION: i32 = 9;

        unsafe extern "system" {
            fn CreateJobObjectW(attributes: *mut c_void, name: *const u16) -> Handle;
            fn SetInformationJobObject(
                job: Handle,
                class: i32,
                info: *mut c_void,
                length: u32,
            ) -> i32;
            fn AssignProcessToJobObject(job: Handle, process: Handle) -> i32;
        }

        let Some(process) = process else {
            return Self { handle: None };
        };
        // SAFETY: Passing null attributes/name and a zeroed structure is valid per the
        // Win32 contract; the returned handle is owned by OwnedHandle and closed once.
        let raw = unsafe { CreateJobObjectW(std::ptr::null_mut(), std::ptr::null()) };
        if raw.is_null() {
            tracing::warn!(
                error = %std::io::Error::last_os_error(),
                "failed to create terminal job object"
            );
            return Self { handle: None };
        }
        let handle = unsafe { OwnedHandle::from_raw_handle(raw as RawHandle) };

        let mut info: ExtendedLimitInformation = unsafe { std::mem::zeroed() };
        info.basic_limit_information.limit_flags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let info_ptr = (&raw mut info).cast::<c_void>();
        let info_len = std::mem::size_of::<ExtendedLimitInformation>() as u32;
        // SAFETY: info is a valid extended limit information structure for the call.
        let configured = unsafe {
            SetInformationJobObject(
                handle.as_raw_handle().cast(),
                JOB_OBJECT_EXTENDED_LIMIT_INFORMATION,
                info_ptr,
                info_len,
            )
        };
        if configured == 0 {
            tracing::warn!(
                error = %std::io::Error::last_os_error(),
                "failed to configure terminal job object"
            );
            return Self { handle: None };
        }
        // SAFETY: Both handles are valid and owned; the process handle is only borrowed.
        let assigned =
            unsafe { AssignProcessToJobObject(handle.as_raw_handle().cast(), process.cast()) };
        if assigned == 0 {
            tracing::warn!(
                error = %std::io::Error::last_os_error(),
                "failed to assign terminal child to job object"
            );
            return Self { handle: None };
        }
        Self {
            handle: Some(handle),
        }
    }

    #[cfg(not(windows))]
    fn attach(_child: &(dyn Child + Send + Sync)) -> Self {
        Self {}
    }

    fn terminate(&self) {
        #[cfg(windows)]
        if let Some(handle) = self.handle.as_ref() {
            use std::os::windows::io::AsRawHandle;

            type Handle = *mut std::ffi::c_void;
            unsafe extern "system" {
                fn TerminateJobObject(job: Handle, exit_code: u32) -> i32;
            }
            // SAFETY: The job handle is valid and owned by this ProcessJob.
            unsafe {
                TerminateJobObject(handle.as_raw_handle().cast(), 1);
            }
        }
    }
}

struct Spawned {
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    reader: Box<dyn Read + Send>,
    child: Box<dyn Child + Send + Sync>,
    job: ProcessJob,
}

struct Session {
    writer: Mutex<Box<dyn Write + Send>>,
    master: Mutex<Option<Box<dyn MasterPty + Send>>>,
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
    job: ProcessJob,
    close_tx: watch::Sender<bool>,
    done_tx: watch::Sender<bool>,
    finish_tx: watch::Sender<Option<TermFinish>>,
}

impl Session {
    fn request_close(&self) {
        self.close_tx.send_replace(true);
        self.job.terminate();
        if let Ok(mut killer) = self.killer.lock() {
            let _ = killer.kill();
        }
    }

    async fn wait_done(&self, timeout: Duration) -> bool {
        let mut rx = self.done_tx.subscribe();
        if *rx.borrow() {
            return true;
        }
        matches!(
            tokio::time::timeout(timeout, rx.wait_for(|done| *done)).await,
            Ok(Ok(_))
        )
    }
}

pub struct TerminalManager {
    paths: Arc<WorkspacePaths>,
    sessions: Arc<Mutex<HashMap<String, Arc<Session>>>>,
    shutting_down: AtomicBool,
    cleanup_timeout_ms: AtomicU64,
    events_capacity: AtomicU64,
}

impl TerminalManager {
    pub fn new(paths: Arc<WorkspacePaths>) -> Self {
        Self {
            paths,
            sessions: Arc::new(Mutex::new(HashMap::new())),
            shutting_down: AtomicBool::new(false),
            cleanup_timeout_ms: AtomicU64::new(DEFAULT_CLEANUP_TIMEOUT_MS),
            events_capacity: AtomicU64::new(EVENTS_CAPACITY as u64),
        }
    }

    #[cfg(test)]
    pub(crate) fn set_events_capacity(&self, capacity: usize) {
        self.events_capacity
            .store(capacity.max(1) as u64, Ordering::SeqCst);
    }

    #[cfg(test)]
    pub(crate) fn set_cleanup_timeout(&self, timeout: Duration) {
        self.cleanup_timeout_ms
            .store(timeout.as_millis() as u64, Ordering::SeqCst);
    }

    fn cleanup_timeout(&self) -> Duration {
        Duration::from_millis(self.cleanup_timeout_ms.load(Ordering::SeqCst))
    }

    pub async fn open(
        self: &Arc<Self>,
        cols: u16,
        rows: u16,
        cwd: Option<String>,
        cmd: Option<Vec<String>>,
    ) -> RpcResult<TerminalHandle> {
        self.open_with_env(cols, rows, cwd, cmd, Vec::new()).await
    }

    pub(crate) async fn open_with_env(
        self: &Arc<Self>,
        cols: u16,
        rows: u16,
        cwd: Option<String>,
        cmd: Option<Vec<String>>,
        env: Vec<(String, String)>,
    ) -> RpcResult<TerminalHandle> {
        if self.shutting_down.load(Ordering::SeqCst) {
            return Err(RpcError::new(ErrorCode::Cancelled, "host is shutting down"));
        }
        let term_id = uuid::Uuid::new_v4().to_string();
        let events_capacity = self.events_capacity.load(Ordering::SeqCst) as usize;
        let (events_tx, events_rx) = mpsc::channel(events_capacity.max(1));
        let (chunk_tx, chunk_rx) = mpsc::channel(CHUNKS_CAPACITY);
        let paths = self.paths.clone();
        let spawned = tokio::task::spawn_blocking(move || -> RpcResult<Spawned> {
            let dir = match cwd.as_deref() {
                Some(rel) => paths.resolve_dir(rel)?,
                None => paths.root().to_path_buf(),
            };
            let pty = native_pty_system();
            let pair = pty
                .openpty(PtySize {
                    rows,
                    cols,
                    pixel_width: 0,
                    pixel_height: 0,
                })
                .map_err(|err| {
                    RpcError::new(ErrorCode::Terminal, format!("failed to open pty: {err}"))
                })?;
            let mut builder = match cmd {
                Some(args) => {
                    if args.is_empty() {
                        return Err(RpcError::invalid_argument(
                            "terminal command must not be empty",
                        ));
                    }
                    let mut builder = CommandBuilder::new(&args[0]);
                    if args.len() > 1 {
                        builder.args(&args[1..]);
                    }
                    builder
                }
                None => CommandBuilder::new_default_prog(),
            };
            builder.cwd(crate::paths::child_path(&dir));
            for (key, value) in env {
                builder.env(key, value);
            }
            let master = pair.master;
            // Clone the reader and take the writer before spawning so a setup failure
            // cannot leave an unreferenced child process running.
            let reader = master.try_clone_reader().map_err(|err| {
                RpcError::new(
                    ErrorCode::Terminal,
                    format!("failed to clone pty reader: {err}"),
                )
            })?;
            let writer = master.take_writer().map_err(|err| {
                RpcError::new(
                    ErrorCode::Terminal,
                    format!("failed to take pty writer: {err}"),
                )
            })?;
            let child = pair.slave.spawn_command(builder).map_err(|err| {
                RpcError::new(
                    ErrorCode::Terminal,
                    format!("failed to spawn terminal process: {err}"),
                )
            })?;
            drop(pair.slave);
            let job = ProcessJob::attach(child.as_ref());
            Ok(Spawned {
                master,
                writer,
                reader,
                child,
                job,
            })
        })
        .await
        .map_err(|err| {
            RpcError::new(ErrorCode::Internal, format!("pty spawn task failed: {err}"))
        })??;

        let Spawned {
            master,
            writer,
            reader,
            mut child,
            job,
        } = spawned;
        let killer = child.clone_killer();
        let (exit_tx, exit_rx) = oneshot::channel();
        let (close_tx, _) = watch::channel(false);
        let (done_tx, _) = watch::channel(false);
        let (finish_tx, finish_rx) = watch::channel(None);
        let session = Arc::new(Session {
            writer: Mutex::new(writer),
            master: Mutex::new(Some(master)),
            killer: Mutex::new(killer),
            job,
            close_tx,
            done_tx,
            finish_tx,
        });

        let reader_name = format!("acpit-pty-reader-{term_id}");
        let reader_result = std::thread::Builder::new()
            .name(reader_name)
            .spawn(move || {
                let mut reader = reader;
                let mut buf = vec![0u8; 8192];
                loop {
                    match reader.read(&mut buf) {
                        // portable-pty maps Unix slave-close EIO to EOF. Its Windows
                        // pipe reader likewise maps a disconnected pipe to Ok(0).
                        Ok(0) => {
                            let _ = chunk_tx.blocking_send(Chunk::Eof);
                            break;
                        }
                        Ok(n) => {
                            if chunk_tx
                                .blocking_send(Chunk::Data(buf[..n].to_vec()))
                                .is_err()
                            {
                                break;
                            }
                        }
                        Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(err) => {
                            let _ = chunk_tx.blocking_send(Chunk::Error(err.to_string()));
                            break;
                        }
                    }
                }
            });
        if let Err(err) = reader_result {
            session.request_close();
            let _ = child.kill();
            let _ = child.wait();
            return Err(RpcError::new(
                ErrorCode::Terminal,
                format!("failed to start pty reader thread: {err}"),
            ));
        }

        let waiter_name = format!("acpit-pty-waiter-{term_id}");
        // Hand the child through a slot so a failed thread spawn can still reap it.
        let child_slot = Arc::new(Mutex::new(Some(child)));
        let waiter_child = child_slot.clone();
        let waiter_result = std::thread::Builder::new()
            .name(waiter_name)
            .spawn(move || {
                let Some(mut child) = waiter_child.lock().ok().and_then(|mut slot| slot.take())
                else {
                    return;
                };
                let outcome = match child.wait() {
                    Ok(status) => WaitOutcome {
                        code: if status.signal().is_some() {
                            None
                        } else {
                            Some(status.exit_code() as i32)
                        },
                    },
                    Err(err) => {
                        tracing::warn!(error = %err, "terminal child wait failed");
                        WaitOutcome { code: None }
                    }
                };
                let _ = exit_tx.send(outcome);
            });
        if let Err(err) = waiter_result {
            session.request_close();
            if let Some(mut child) = child_slot.lock().ok().and_then(|mut slot| slot.take()) {
                let _ = child.kill();
                let _ = child.wait();
            }
            return Err(RpcError::new(
                ErrorCode::Terminal,
                format!("failed to start pty waiter thread: {err}"),
            ));
        }

        {
            let mut map = self
                .sessions
                .lock()
                .map_err(|_| RpcError::new(ErrorCode::Internal, "terminal registry poisoned"))?;
            if self.shutting_down.load(Ordering::SeqCst) {
                session.request_close();
                return Err(RpcError::new(ErrorCode::Cancelled, "host is shutting down"));
            }
            map.insert(term_id.clone(), session.clone());
        }

        let timeout = self.cleanup_timeout();
        let sessions = self.sessions.clone();
        let id_for_task = term_id.clone();
        tokio::spawn(supervise(
            session,
            id_for_task,
            sessions,
            events_tx,
            chunk_rx,
            exit_rx,
            timeout,
        ));

        Ok(TerminalHandle {
            term_id,
            events: events_rx,
            finish: finish_rx,
        })
    }

    fn lookup(&self, term_id: &str) -> RpcResult<Arc<Session>> {
        let map = self
            .sessions
            .lock()
            .map_err(|_| RpcError::new(ErrorCode::Internal, "terminal registry poisoned"))?;
        map.get(term_id).cloned().ok_or_else(|| {
            RpcError::new(
                ErrorCode::NotFound,
                format!("unknown terminal id: {term_id}"),
            )
        })
    }

    pub async fn input(&self, term_id: &str, data: Vec<u8>) -> RpcResult<()> {
        let session = self.lookup(term_id)?;
        if *session.close_tx.borrow() {
            return Err(RpcError::new(ErrorCode::Cancelled, "terminal is closing"));
        }
        tokio::task::spawn_blocking(move || -> RpcResult<()> {
            let mut writer = session
                .writer
                .lock()
                .map_err(|_| RpcError::new(ErrorCode::Terminal, "terminal writer poisoned"))?;
            writer.write_all(&data).map_err(|err| {
                RpcError::new(ErrorCode::Terminal, format!("terminal write failed: {err}"))
            })?;
            writer.flush().map_err(|err| {
                RpcError::new(ErrorCode::Terminal, format!("terminal flush failed: {err}"))
            })
        })
        .await
        .map_err(|err| {
            RpcError::new(
                ErrorCode::Internal,
                format!("terminal input task failed: {err}"),
            )
        })?
    }

    pub async fn resize(&self, term_id: &str, cols: u16, rows: u16) -> RpcResult<()> {
        let session = self.lookup(term_id)?;
        let guard = session
            .master
            .lock()
            .map_err(|_| RpcError::new(ErrorCode::Terminal, "terminal master poisoned"))?;
        match guard.as_ref() {
            Some(master) => master
                .resize(PtySize {
                    rows,
                    cols,
                    pixel_width: 0,
                    pixel_height: 0,
                })
                .map_err(|err| {
                    RpcError::new(
                        ErrorCode::Terminal,
                        format!("terminal resize failed: {err}"),
                    )
                }),
            None => Ok(()),
        }
    }

    pub async fn close(&self, term_id: &str) -> RpcResult<()> {
        let session = self.lookup(term_id)?;
        session.request_close();
        if !session
            .wait_done(self.cleanup_timeout() + Duration::from_secs(1))
            .await
        {
            tracing::warn!(term_id = %term_id, "terminal cleanup timed out");
            return Err(RpcError::new(
                ErrorCode::Timeout,
                "terminal cleanup timed out",
            ));
        }
        Ok(())
    }

    /// Synchronously request termination of a single session (best effort, used by Drop).
    pub fn close_sync(&self, term_id: &str) {
        if let Ok(map) = self.sessions.lock()
            && let Some(session) = map.get(term_id)
        {
            session.request_close();
        }
    }

    /// Stop accepting new sessions and synchronously request termination of all children.
    pub fn request_close_all_sync(&self) {
        self.shutting_down.store(true, Ordering::SeqCst);
        if let Ok(map) = self.sessions.lock() {
            for session in map.values() {
                session.request_close();
            }
        }
    }

    /// Close and reap all sessions, waiting for each supervisor to finish.
    pub async fn close_all(&self) {
        self.shutting_down.store(true, Ordering::SeqCst);
        let sessions: Vec<(String, Arc<Session>)> = match self.sessions.lock() {
            Ok(map) => map
                .iter()
                .map(|(id, session)| (id.clone(), session.clone()))
                .collect(),
            Err(_) => return,
        };
        for (_, session) in &sessions {
            session.request_close();
        }
        let deadline = self.cleanup_timeout() + Duration::from_secs(1);
        for (term_id, session) in sessions {
            if !session.wait_done(deadline).await {
                tracing::warn!(term_id = %term_id, "terminal cleanup timed out during shutdown");
            }
        }
    }
}

#[derive(PartialEq, Eq)]
struct Aggregator {
    buf: Vec<u8>,
    deadline: Option<tokio::time::Instant>,
}

impl Aggregator {
    fn new() -> Self {
        Self {
            buf: Vec::new(),
            deadline: None,
        }
    }

    fn push(&mut self, data: &[u8]) {
        if self.buf.is_empty() {
            self.deadline =
                Some(tokio::time::Instant::now() + Duration::from_millis(FLUSH_INTERVAL_MS));
        }
        self.buf.extend_from_slice(data);
    }

    fn take(&mut self) -> Vec<u8> {
        self.deadline = None;
        std::mem::take(&mut self.buf)
    }

    fn len(&self) -> usize {
        self.buf.len()
    }

    fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }
}

async fn wait_close(rx: &mut watch::Receiver<bool>) {
    if *rx.borrow() {
        return;
    }
    let _ = rx.changed().await;
}

async fn supervise(
    session: Arc<Session>,
    term_id: String,
    sessions: Arc<Mutex<HashMap<String, Arc<Session>>>>,
    events_tx: mpsc::Sender<TermMessage>,
    mut chunk_rx: mpsc::Receiver<Chunk>,
    mut exit_rx: oneshot::Receiver<WaitOutcome>,
    cleanup_timeout: Duration,
) {
    let mut close_rx = session.close_tx.subscribe();
    let mut agg = Aggregator::new();
    let mut outbox: VecDeque<TermMessage> = VecDeque::new();
    let mut exit: Option<WaitOutcome> = None;
    let mut exit_queued = false;
    let mut reader_finished = false;
    let mut read_failure = None;
    let mut master_closed = false;
    let mut drain_deadline: Option<tokio::time::Instant> = None;
    let mut timed_out = false;
    let mut forced = false;

    loop {
        if *close_rx.borrow() {
            forced = true;
            break;
        }
        if exit.is_some() && !master_closed {
            let master = session
                .master
                .lock()
                .ok()
                .and_then(|mut guard| guard.take());
            if let Some(master) = master {
                // Closing the pseudoconsole may block until output is drained; do it on a
                // detached thread so the supervisor can still enforce its deadline.
                drop(tokio::task::spawn_blocking(move || drop(master)));
            }
            master_closed = true;
            drain_deadline = Some(tokio::time::Instant::now() + cleanup_timeout);
        }
        if outbox.is_empty() && !agg.is_empty() {
            let now = tokio::time::Instant::now();
            let flush_due = agg.len() >= MAX_CHUNK_SIZE
                || agg.deadline.is_some_and(|deadline| deadline <= now)
                || (reader_finished && exit.is_some())
                || read_failure.is_some();
            if flush_due {
                outbox.push_back(TermMessage::Output(agg.take()));
            }
        }
        if exit_queued && outbox.is_empty() {
            break;
        }
        // A broken reader cannot deliver more output. Flush the bytes already
        // read, but do not wait indefinitely for a child blocked on the PTY.
        if read_failure.is_some() && outbox.is_empty() {
            break;
        }
        if let Some(outcome) = exit.as_ref()
            && reader_finished
            && agg.is_empty()
            && outbox.is_empty()
            && !exit_queued
        {
            outbox.push_back(TermMessage::Exit { code: outcome.code });
            exit_queued = true;
            continue;
        }
        if let Some(deadline) = drain_deadline
            && tokio::time::Instant::now() >= deadline
        {
            timed_out = true;
            break;
        }
        let agg_deadline = agg.deadline;
        let outbox_ready = !outbox.is_empty();
        let can_read = !reader_finished && outbox.is_empty() && agg.len() < MAX_CHUNK_SIZE;
        tokio::select! {
            biased;
            _ = wait_close(&mut close_rx) => {
                forced = true;
                break;
            }
            res = &mut exit_rx, if exit.is_none() => {
                exit = Some(match res {
                    Ok(outcome) => outcome,
                    Err(_) => WaitOutcome { code: None },
                });
            }
            permit = events_tx.reserve(), if outbox_ready => {
                match permit {
                    Ok(permit) => {
                        if let Some(msg) = outbox.pop_front() {
                            permit.send(msg);
                        }
                    }
                    Err(_) => {
                        forced = true;
                        break;
                    }
                }
            }
            chunk = chunk_rx.recv(), if can_read => {
                match chunk.unwrap_or_else(|| Chunk::Error("reader disconnected before EOF".into())) {
                    Chunk::Data(data) => agg.push(&data),
                    Chunk::Eof => reader_finished = true,
                    Chunk::Error(detail) => {
                        tracing::warn!(error = %detail, "terminal reader error");
                        read_failure = Some(RpcError::new(ErrorCode::Terminal,
                            format!("terminal read failed: {detail}")));
                        reader_finished = true;
                        drain_deadline.get_or_insert_with(|| tokio::time::Instant::now() + cleanup_timeout);
                    }
                }
            }
            _ = async move {
                match agg_deadline {
                    Some(deadline) => tokio::time::sleep_until(deadline).await,
                    None => std::future::pending::<()>().await,
                }
            }, if agg_deadline.is_some() => {}
            _ = async move {
                match drain_deadline {
                    Some(deadline) => tokio::time::sleep_until(deadline).await,
                    None => std::future::pending::<()>().await,
                }
            }, if drain_deadline.is_some() => {}
        }
    }

    if let Some(error) = &read_failure {
        let _ = events_tx.try_send(TermMessage::Failed {
            error: error.clone(),
        });
        forced |= exit.is_none();
    }
    if forced {
        session.request_close();
        // The drain loop may already have consumed the exit notification; polling the
        // completed oneshot again would panic, so only wait when the child is outstanding.
        if exit.is_none()
            && tokio::time::timeout(cleanup_timeout, &mut exit_rx)
                .await
                .is_err()
        {
            tracing::warn!(term_id = %term_id, "terminal child did not exit after kill");
        }
        if !master_closed {
            let master = session
                .master
                .lock()
                .ok()
                .and_then(|mut guard| guard.take());
            if let Some(master) = master {
                drop(tokio::task::spawn_blocking(move || drop(master)));
            }
        }
    } else if timed_out && read_failure.is_none() {
        tracing::warn!(
            term_id = %term_id,
            "terminal output drain timed out; output may be incomplete"
        );
        let _ = events_tx.try_send(TermMessage::Failed {
            error: RpcError::new(
                ErrorCode::Timeout,
                "terminal output drain timed out; output may be incomplete",
            ),
        });
    }

    let finish = if let Some(error) = read_failure {
        TermFinish::ReadFailed(error)
    } else if timed_out {
        TermFinish::TimedOut
    } else if forced {
        TermFinish::Closed
    } else {
        TermFinish::Completed
    };
    // Publish the outcome before closing the event channel: the Failed message may have
    // been dropped by a full queue, and consumers consult this value once the channel
    // closes to tell a clean end from output loss.
    let _ = session.finish_tx.send_replace(Some(finish));
    drop(chunk_rx);
    drop(events_tx);
    if let Ok(mut map) = sessions.lock() {
        map.remove(&term_id);
    }
    let _ = session.done_tx.send_replace(true);
}

/// Shared responder for Windows ConPTY cursor position requests (ESC [ 6 n).
///
/// Handles requests split across arbitrary chunk boundaries. Used only by the headless
/// CLI and tests; the host itself never answers these requests automatically.
pub struct CursorReportResponder {
    pending: Vec<u8>,
}

const CURSOR_REQUEST: &[u8] = b"\x1b[6n";
const CURSOR_RESPONSE: &[u8] = b"\x1b[1;1R";

impl CursorReportResponder {
    pub fn new() -> Self {
        Self {
            pending: Vec::new(),
        }
    }

    /// Feed output bytes and return the response bytes to write to the terminal input.
    pub fn feed(&mut self, data: &[u8]) -> Vec<u8> {
        let mut combined = std::mem::take(&mut self.pending);
        combined.extend_from_slice(data);
        let mut responses = Vec::new();
        let mut index = 0;
        while index < combined.len() {
            if combined[index] == CURSOR_REQUEST[0] {
                let remaining = &combined[index..];
                if remaining.starts_with(CURSOR_REQUEST) {
                    responses.extend_from_slice(CURSOR_RESPONSE);
                    index += CURSOR_REQUEST.len();
                    continue;
                }
                if CURSOR_REQUEST.starts_with(remaining) {
                    self.pending = remaining.to_vec();
                    break;
                }
            }
            index += 1;
        }
        responses
    }
}

impl Default for CursorReportResponder {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
#[path = "tests/reader_failure.rs"]
pub(crate) mod reader_failure;
