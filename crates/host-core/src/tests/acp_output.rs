// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

use super::*;

#[tokio::test]
async fn lost_output_is_an_error_for_both_waiters_and_output_queries() {
    let (failed, finish) = crate::terminal::reader_failure::supervise_failure(2).await;
    let Some(TermMessage::Failed { ref error }) = failed else {
        panic!("expected read failure, got {failed:?}")
    };
    assert_eq!(error.code, ErrorCode::Terminal);
    assert!(error.message.contains("device failure"));
    assert_eq!(finish, TermFinish::ReadFailed(error.clone()));
    let (dropped, fallback) = crate::terminal::reader_failure::supervise_failure(1).await;
    assert!(dropped.is_none());
    assert_eq!(fallback, finish);
    for failure in [
        Snapshot::finish(None, Some(TermFinish::TimedOut)),
        Snapshot::finish(failed, Some(finish)),
        Snapshot::finish(dropped, Some(fallback)),
    ] {
        assert!(failure.is_err());
        let (tx, rx) = watch::channel(Snapshot::default());
        let wait = tokio::spawn(Snapshot::wait(rx.clone()));
        tx.send_modify(|snapshot| snapshot.exit = Some(failure.clone()));
        assert_eq!(wait.await.unwrap(), failure);
        assert_eq!(rx.borrow().output(), failure);
    }
    assert_eq!(Snapshot::closed(Some(TermFinish::Closed)), Ok(json!({})));
}
