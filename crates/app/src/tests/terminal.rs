// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

use crate::model::terminal::{Command, Replies, SizeCells, drive, pump};
use alacritty_terminal::{
    Term,
    grid::{Dimensions, Scroll},
    term::TermMode,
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
fn altgr_text_inserts_while_ctrl_c_interrupts() {
    use crate::model::terminal::key_bytes;
    use crate::state::console::key_input;
    use rune::{Key, KeyEvent, Mods};

    // Windows Left Ctrl + Left Alt + Q on a German layout arrives as text "@" with the
    // command flags still set: it must insert "@", not NUL.
    let altgr = KeyEvent {
        key: Key::Text("@".into()),
        mods: Mods {
            ctrl: true,
            alt: true,
            cmd: true,
            ..Mods::default()
        },
    };
    let input = key_input(&altgr);
    assert_eq!(input.key_char.as_deref(), Some("@"));
    assert!(!input.ctrl);
    assert_eq!(
        key_bytes(TermMode::NONE, &input, None).unwrap(),
        b"@",
        "layout text is never masked into a control byte"
    );

    let interrupt = KeyEvent {
        key: Key::Command('c'),
        mods: Mods {
            ctrl: true,
            cmd: true,
            ..Mods::default()
        },
    };
    let input = key_input(&interrupt);
    assert_eq!(
        key_bytes(TermMode::NONE, &input, None).unwrap(),
        b"\x03",
        "Ctrl+C still interrupts"
    );
}

#[test]
fn macos_control_c_interrupts_without_command() {
    use crate::model::terminal::key_bytes;
    use crate::state::console::key_input;
    use rune::{Key, KeyEvent, Mods};

    let interrupt = KeyEvent {
        key: Key::Text("c".into()),
        mods: Mods {
            ctrl: true,
            ..Mods::default()
        },
    };
    assert_eq!(
        key_bytes(TermMode::NONE, &key_input(&interrupt), None).unwrap(),
        b"\x03"
    );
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
