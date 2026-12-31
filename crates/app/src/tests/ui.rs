// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

use crate::{
    model::events::Event,
    state::{AppState, Phase, poll},
    view::view,
};
use rune::{Env, Ime, Key, KeyEvent, Mods, Runtime, Tx};

fn runtime() -> Runtime<AppState> {
    let mut s = AppState::without_runtime();
    s.phase = Phase::Connected("demo".into());
    s.bridge.handle().send(
        0,
        Event::FileOpened {
            path: "note.txt".into(),
            request: 0,
            result: Ok(String::new()),
        },
    );
    poll(&mut s, 0., &mut Tx::at(0.));
    let mut rt = Runtime::new(
        s,
        view,
        (1000., 700.),
        Env {
            system_dark: false,
            scale: 2.,
        },
    );
    rt.frame(0.);
    rt
}
fn tap(rt: &mut Runtime<AppState>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.05);
}
fn command(rt: &mut Runtime<AppState>, ch: char, shift: bool) {
    rt.key(KeyEvent {
        key: Key::Command(ch),
        mods: Mods {
            cmd: true,
            shift,
            ..Default::default()
        },
    });
    rt.frame(0.05);
}
#[test]
fn chat_renders_and_answers_only_once() {
    use crate::state::chat::{Command, Notice, Status};
    use acpit_transport::acp::Update;
    use serde_json::json;
    let mut rt = runtime();
    tap(&mut rt, "acp-toggle");
    rt.frame(0.5);
    assert!(rt.state.chat.pane.is_open());
    let (tx, mut rx) = tokio::sync::mpsc::channel(4);
    rt.state.chat.sender = Some(tx);
    rt.state.chat.status = Status::Generating;
    rt.state.chat_notice(Notice::Update(Update::Permission{id:json!(7),params:json!({
        "toolCall":{"title":"Edit","content":[{"type":"diff","path":"test.txt","oldText":"a","newText":"b"}]},
        "options":[{"optionId":"deny","name":"Reject","kind":"reject_once"}]
    })}));
    rt.invalidate();
    rt.frame(0.5);
    tap(&mut rt, "approve:0:0");
    assert!(rt.find("approve:0:0").is_none());
    rt.state.chat.answer(0, Some(0));
    assert!(matches!(rx.try_recv(),Ok(Command::Answer(id,Some(choice))) if id==7&&choice=="deny"));
    assert!(rx.try_recv().is_err());
    rt.state.chat_notice(Notice::Update(Update::Terminal {
        id: "term".into(),
        data: b"hello".to_vec(),
    }));
    assert!(rt.state.panel);
    assert_eq!(rt.state.shells[0].agent.as_deref(), Some("term"));
    rt.state.chat_notice(Notice::Closed(None));
    assert!(rt.state.chat.sender.is_none());
    rt.state.chat_notice(Notice::Markdown {
        start: true,
        blocks: crate::model::markdown::parse(&format!(
            "{}\n\n~~~rs\nlet n=1;\n~~~",
            "Long text ".repeat(128)
        )),
    });
    rt.invalidate();
    rt.frame(0.6);
    assert!(rt.find("acp-start").is_some());
}

#[test]
fn unicode_input_history_and_modal_protection() {
    let mut rt = runtime();
    tap(&mut rt, "edit:note.txt");
    rt.ime(Ime::Preedit("にほん".into(), None, vec![]));
    rt.frame(0.02);
    assert_eq!(rt.focused_preedit().unwrap().0, "にほん");
    assert!(!rt.state.any_dirty());
    rt.ime(Ime::Preedit(String::new(), None, vec![]));
    assert!(!rt.state.any_dirty());
    rt.ime(Ime::Commit("日本".into()));
    rt.frame(0.02);
    rt.paste("😀e\u{301}\n第二行");
    rt.frame(0.02);
    let saved = rt.state.files[0].buffer.text.clone();
    assert_eq!(saved, "日本😀e\u{301}\n第二行");
    command(&mut rt, 'z', false);
    assert_ne!(rt.state.files[0].buffer.text, saved);
    command(&mut rt, 'z', true);
    assert_eq!(rt.state.files[0].buffer.text, saved);
    command(&mut rt, 'w', false);
    assert!(rt.state.confirming());
    tap(&mut rt, "prompt-cancel");
    assert!(!rt.state.confirming());
    assert_eq!(rt.state.files[0].buffer.text, saved);
}
#[test]
fn appearance_and_tabs() {
    let mut rt = runtime();
    tap(&mut rt, "settings");
    tap(&mut rt, "Ink");
    assert_eq!(rt.state.dark, Some(true));
    tap(&mut rt, "done");
    tap(&mut rt, "tab:0");
    assert_eq!(rt.state.tabs.active, 0);
    tap(&mut rt, "tab:1");
    assert_eq!(rt.state.tabs.active, 1);
}
#[test]
fn cut_copy_paste_and_caret_reveal() {
    let mut rt = runtime();
    rt.use_clipboard(&rune::clipboard::memory());
    tap(&mut rt, "edit:note.txt");
    rt.paste("世界");
    command(&mut rt, 'a', false);
    command(&mut rt, 'x', false);
    rt.frame(0.1);
    assert!(rt.state.files[0].buffer.text.is_empty());
    command(&mut rt, 'v', false);
    rt.frame(0.1);
    assert_eq!(rt.state.files[0].buffer.text, "世界");
    command(&mut rt, 'a', false);
    command(&mut rt, 'c', false);
    rt.key(KeyEvent {
        key: Key::Right,
        mods: Mods::default(),
    });
    command(&mut rt, 'v', false);
    rt.frame(0.1);
    assert_eq!(rt.state.files[0].buffer.text, "世界世界");
    let before = rt.presented("edit:note.txt").unwrap().0;
    rt.paste(&"\n日本語".repeat(130));
    for _ in 0..30 {
        rt.frame(0.03);
    }
    let after = rt.presented("edit:note.txt").unwrap().0;
    assert!(after[1] < before[1], "{before:?} -> {after:?}");
}

#[test]
fn terminal_clicks_keep_focus_when_a_file_read_finishes() {
    use crate::state::console::Console;

    for target in ["terminal", "shell:1"] {
        let mut rt = runtime();
        rt.state.shells = vec![Console::fixture(1), Console::fixture(2)];
        rt.state.panel = true;
        rt.frame(0.05);
        tap(&mut rt, "edit:note.txt");
        rt.state.open_file("slow.txt".into());
        let request = rt.state.selection_id();
        tap(&mut rt, target);
        assert_eq!(rt.presented_focus_key(), Some("terminal"), "{target}");

        rt.state.bridge.handle().send(
            rt.state.generation(),
            Event::FileOpened {
                path: "slow.txt".into(),
                request,
                result: Ok("late".into()),
            },
        );
        rt.update(|state, tx| assert!(poll(state, 0., tx)));
        rt.frame(0.05);
        assert_eq!(rt.presented_focus_key(), Some("terminal"), "{target}");
        assert_eq!(rt.state.tabs.active_path(), Some("note.txt"));
        assert!(rt.state.tabs.find("slow.txt").is_some());
    }
}

#[test]
fn terminal_bursts_render_only_the_visible_grid() {
    let mut rt = runtime();
    rt.state
        .shells
        .push(crate::state::console::Console::fixture(1));
    rt.state.panel = true;
    rt.frame(0.05);
    let (rect, _) = rt.presented("terminal").unwrap();
    let batch = "\x1b[32m日本語 output 1234\x1b[0m\r\n".repeat(1800);
    for _ in 0..8 {
        let (ack, mut wait) = tokio::sync::oneshot::channel();
        rt.state
            .bridge
            .handle()
            .send(0, Event::Output(1, batch.as_bytes().to_vec(), ack));
        poll(&mut rt.state, 0., &mut Tx::at(0.));
        wait.try_recv().unwrap();
        rt.frame(1. / 60.);
    }
    let model = rt.state.shells[0].grid();
    assert_eq!(
        model.size,
        crate::model::terminal::cells_for(rect[2], rect[3])
    );
    let rows = model.rows();
    assert_eq!(rows.len(), model.size.1 as usize);
    assert!(rows[0].text.contains("日本語 output 1234"));
}

#[test]
fn delayed_permission_after_cancel_does_not_send_another_response() {
    use crate::state::chat::{Command, Notice, Status};
    use acpit_transport::acp::Update;
    let mut state = AppState::without_runtime();
    let (tx, mut rx) = tokio::sync::mpsc::channel(4);
    state.chat.sender = Some(tx);
    state.chat.status = Status::Generating;
    let delayed = Notice::Update(Update::Permission {
        id: 7.into(),
        params: serde_json::json!({}),
    });
    state.chat_action(Command::Cancel, &mut Tx::at(0.));
    assert!(matches!(rx.try_recv(), Ok(Command::Cancel)));
    state.chat_notice(delayed);
    assert!(rx.try_recv().is_err());
    assert!(state.chat.items.is_empty());
    state.chat_notice(Notice::Update(Update::Complete("cancelled".into())));
    assert!(state.chat.status == Status::Ready);
}

#[test]
fn tool_update_does_not_replace_a_previous_reply_segment() {
    use crate::model::markdown;
    use crate::state::chat::{Item, Notice, ReplyStream};
    use acpit_transport::acp::Update;
    let mut state = AppState::without_runtime();
    let tool = |kind| {
        Notice::Update(Update::Tool(
            serde_json::json!({"toolCallId":"A","sessionUpdate":kind}),
        ))
    };
    state.chat_notice(tool("tool_call"));
    let mut segment = ReplyStream::default();
    segment.text.push_str("fir");
    state.chat_notice(segment.snapshot());
    segment.text.push_str("st");
    state.chat_notice(segment.snapshot());
    state.chat_notice(tool("tool_call_update"));
    let mut segment = ReplyStream::default();
    segment.text.push_str("second");
    state.chat_notice(segment.snapshot());
    state.chat_notice(Notice::Update(Update::Complete("end_turn".into())));
    let [Item::Tool(..), Item::Reply(first), Item::Reply(second)] = state.chat.items.as_slice()
    else {
        panic!("expected two reply segments")
    };
    assert_eq!(*first, markdown::parse("first"));
    assert_eq!(*second, markdown::parse("second"));
}

#[test]
fn dismissed_terminal_stays_closed_until_new_session() {
    let mut state = AppState::without_runtime();
    state.agent_output("one", b"first");
    state.agent_output("two", b"other");
    state.close_shell(0, &mut Tx::at(0.));
    state.panel = false;
    state.agent_output("one", b"second");
    assert!(!state.panel);
    assert_eq!(state.shells.len(), 1);
    assert_eq!(
        state.shells[state.active_shell].agent.as_deref(),
        Some("two")
    );
    state.chat_notice(crate::state::chat::Notice::Ready);
    state.agent_output("one", b"new session");
    assert_eq!(state.shells.len(), 2);
}
