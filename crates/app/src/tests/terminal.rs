// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

use crate::model::terminal::{Command, Replies, SizeCells, drive, pump};
use alacritty_terminal::{
    Term,
    grid::{Dimensions, Scroll},
    vte::ansi::Processor,
};
use tokio::sync::mpsc;

#[test]
fn split_cursor_request_uses_current_position_once() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut term = Term::new(Default::default(), &SizeCells(24, 5), Replies(tx));
    let mut parser: Processor = Processor::new();
    parser.advance(&mut term, b"\x1b[2;5H\x1b[31mABC\x1b[6");
    assert!(rx.try_recv().is_err());
    parser.advance(&mut term, b"n");
    let Command::Write(reply) = rx.try_recv().unwrap() else {
        panic!("expected cursor response")
    };
    assert_eq!(reply, b"\x1b[2;8R");
    assert!(rx.try_recv().is_err());
    term.resize(SizeCells(48, 10));
    assert_eq!(term.columns(), 48);
    for _ in 0..20 {
        parser.advance(&mut term, b"abc\r\n");
    }
    term.scroll_display(Scroll::Delta(3));
    assert_eq!(term.renderable_content().display_offset, 3);
}

#[tokio::test]
async fn closing_output_cancels_a_blocked_writer() {
    let root = tempfile::tempdir().unwrap();
    let connection = crate::workspace::replace(None, Some(root.path().to_owned()))
        .await
        .unwrap()
        .unwrap();
    let session = connection
        .client
        .term_open(80, 25, None, None)
        .await
        .unwrap();
    let (tx, output) = mpsc::channel(1);
    let (started, writing) = tokio::sync::oneshot::channel();
    let blocked = async {
        started.send(()).unwrap();
        std::future::pending().await
    };
    let close = async {
        writing.await.unwrap();
        drop(output);
    };
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        let (result, ()) = tokio::join!(pump(&session, &tx, blocked), close);
        assert_eq!(result.unwrap(), "Closed");
        session.close().await.unwrap();
    })
    .await
    .unwrap();
    connection.client.shutdown().await.unwrap();
}

#[tokio::test]
async fn dropping_terminal_tab_closes_actor_while_shell_is_running() {
    let root = tempfile::tempdir().unwrap();
    let connection = crate::workspace::replace(None, Some(root.path().to_owned()))
        .await
        .unwrap()
        .unwrap();
    let (commands, rx) = mpsc::unbounded_channel();
    let (tx, output) = mpsc::channel(1);
    let job = tokio::spawn(drive(connection.client.clone(), SizeCells(80, 25), rx, tx));
    commands.send(Command::Resize(SizeCells(90, 30))).unwrap();
    drop(commands);
    drop(output);
    let result = tokio::time::timeout(std::time::Duration::from_secs(10), job)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(result.unwrap(), "Closed");
    connection.client.shutdown().await.unwrap();
}
#[test]
fn full_width_combining_and_output_flood_keep_cursor_alignment() {
    use crate::model::terminal::TerminalModel;
    let (tx, _rx) = mpsc::unbounded_channel();
    let mut model = TerminalModel::new(SizeCells(80, 24), tx);
    model.advance(&b"line\r\n".repeat(20_000));
    model.advance("日e\u{301}X".as_bytes());
    let lines = model.rows();
    let last = lines.last().unwrap();
    assert!(last.text.starts_with("日e\u{301}X"));
    assert!(last.styles[0].1.wide);
    assert_eq!(last.styles.len(), 79);
    assert_eq!(last.styles[1].0, 3..6);
    model.scroll(20);
    assert_eq!(model.term.renderable_content().display_offset, 20);
}
