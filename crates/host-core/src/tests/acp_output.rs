// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

use super::*;

#[tokio::test]
async fn lost_output_is_an_error_for_both_waiters_and_output_queries() {
    for failure in [
        Snapshot::finish(None, Some(TermFinish::TimedOut)),
        Snapshot::finish(
            Some(TermMessage::Failed {
                error: RpcError::new(ErrorCode::Terminal, "reader failed"),
            }),
            None,
        ),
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
