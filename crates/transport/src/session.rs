// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! Terminal session handle and client-facing event types.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use acpit_host_core::HostCore;
use acpit_host_core::terminal::{TermFinish, TermMessage};
use acpit_protocol::{ErrorCode, RpcError, RpcResult};
use tokio::sync::{Mutex, mpsc, watch};

/// Events delivered by a terminal session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalEvent {
    Output(Vec<u8>),
    Exit { code: Option<i32> },
}

/// Events delivered by the ACP subscription (Phase 2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AcpEvent {
    Message(String),
    Exited { code: Option<i32> },
}

/// Handle to a single terminal session. The wire term id stays private.
pub struct TerminalSession {
    term_id: String,
    host: Arc<HostCore>,
    events: Mutex<mpsc::Receiver<TermMessage>>,
    finish: watch::Receiver<Option<TermFinish>>,
    closed: AtomicBool,
    close_lock: Mutex<()>,
}

impl TerminalSession {
    pub(crate) fn new(
        term_id: String,
        host: Arc<HostCore>,
        events: mpsc::Receiver<TermMessage>,
        finish: watch::Receiver<Option<TermFinish>>,
    ) -> Self {
        Self {
            term_id,
            host,
            events: Mutex::new(events),
            finish,
            closed: AtomicBool::new(false),
            close_lock: Mutex::new(()),
        }
    }

    #[cfg(test)]
    pub(crate) fn raw_term_id(&self) -> &str {
        &self.term_id
    }

    fn check_open(&self) -> RpcResult<()> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(RpcError::new(
                ErrorCode::Cancelled,
                "terminal session is closed",
            ));
        }
        Ok(())
    }

    /// Write raw bytes to the terminal input.
    pub async fn input(&self, data: Vec<u8>) -> RpcResult<()> {
        self.check_open()?;
        self.host.term_input(&self.term_id, data).await
    }

    /// Resize the terminal.
    pub async fn resize(&self, cols: u16, rows: u16) -> RpcResult<()> {
        self.check_open()?;
        self.host.term_resize(&self.term_id, cols, rows).await
    }

    /// Receive the next event.
    ///
    /// Output is delivered in order. On normal exit Exit is the final event and the
    /// following call returns Ok(None). Drain failures and disconnects return Err.
    ///
    /// The host publishes the finish status before it closes the event channel, so a
    /// closed channel always has a verdict: a timed-out drain is reported even when the
    /// Failed message itself was dropped by a full queue.
    pub async fn recv(&self) -> RpcResult<Option<TerminalEvent>> {
        let mut receiver = self.events.lock().await;
        match receiver.recv().await {
            Some(TermMessage::Output(data)) => Ok(Some(TerminalEvent::Output(data))),
            Some(TermMessage::Exit { code }) => Ok(Some(TerminalEvent::Exit { code })),
            Some(TermMessage::Failed { error }) => Err(error),
            None => match *self.finish.borrow() {
                Some(TermFinish::TimedOut) => Err(RpcError::new(
                    ErrorCode::Timeout,
                    "terminal output drain timed out; output may be incomplete",
                )),
                Some(TermFinish::Completed | TermFinish::Closed) => Ok(None),
                None => Err(RpcError::new(
                    ErrorCode::Cancelled,
                    "terminal session ended without a result",
                )),
            },
        }
    }

    /// Terminate and reap this session. Idempotent.
    pub async fn close(&self) -> RpcResult<()> {
        let _guard = self.close_lock.lock().await;
        if self.closed.load(Ordering::SeqCst) {
            return Ok(());
        }
        let result = self.host.term_close(&self.term_id).await;
        if self.closed.swap(true, Ordering::SeqCst) {
            return Ok(());
        }
        match result {
            Ok(()) => Ok(()),
            Err(err) if err.code == ErrorCode::NotFound => Ok(()),
            Err(err) => Err(err),
        }
    }
}

impl std::fmt::Debug for TerminalSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TerminalSession")
            .field("closed", &self.closed.load(Ordering::SeqCst))
            .finish_non_exhaustive()
    }
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        if !self.closed.load(Ordering::SeqCst) {
            self.host.term_close_sync(&self.term_id);
        }
    }
}
