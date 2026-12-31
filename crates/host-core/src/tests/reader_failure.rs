// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! Drive the real supervisor without depending on a platform-specific I/O fault.
use super::*;

#[derive(Debug)]
struct NoChild;
impl ChildKiller for NoChild {
    fn kill(&mut self) -> std::io::Result<()> {
        Ok(())
    }
    fn clone_killer(&self) -> Box<dyn ChildKiller + Send + Sync> {
        Box::new(Self)
    }
}

pub(crate) async fn supervise_failure(capacity: usize) -> (Option<TermMessage>, TermFinish) {
    simulate(capacity, Chunk::Error("device failure".into())).await
}

#[tokio::test]
async fn eof_preserves_normal_child_exit() {
    let (message, finish) = simulate(2, Chunk::Eof).await;
    assert_eq!(message, Some(TermMessage::Exit { code: Some(0) }));
    assert_eq!(finish, TermFinish::Completed);
}

async fn simulate(capacity: usize, last: Chunk) -> (Option<TermMessage>, TermFinish) {
    let (finish_tx, finish) = watch::channel(None);
    let session = Arc::new(Session {
        writer: Mutex::new(Box::new(std::io::sink())),
        master: Mutex::new(None),
        killer: Mutex::new(Box::new(NoChild)),
        job: ProcessJob {
            #[cfg(windows)]
            handle: None,
        },
        close_tx: watch::channel(false).0,
        done_tx: watch::channel(false).0,
        finish_tx,
    });
    let (events_tx, mut events) = mpsc::channel(capacity);
    let (chunks, chunk_rx) = mpsc::channel(2);
    let (exit, exit_rx) = oneshot::channel();
    let task = tokio::spawn(supervise(
        session,
        "test".into(),
        Default::default(),
        events_tx,
        chunk_rx,
        exit_rx,
        Duration::from_millis(100),
    ));
    chunks.send(Chunk::Data(b"partial".to_vec())).await.unwrap();
    chunks.send(last).await.unwrap();
    // Wait for the supervisor to consume both chunks before reporting exit.
    let _permits = chunks.reserve_many(2).await.unwrap();
    assert!(exit.send(WaitOutcome { code: Some(0) }).is_ok());
    task.await.unwrap();
    assert_eq!(
        events.recv().await,
        Some(TermMessage::Output(b"partial".to_vec()))
    );
    let verdict = finish.borrow().clone().unwrap();
    let message = events.recv().await;
    assert!(events.recv().await.is_none());
    (message, verdict)
}
