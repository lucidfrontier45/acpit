// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! Resizable workspace inspector for ACP.
use super::*;
use crate::{
    model::markdown::Block,
    state::chat::{Command, Item, Status},
};
use rune::ScrollSpec;

fn body(value: impl Into<String>, color: u32) -> El {
    text(value.into())
        .font(font(14., false))
        .w_full()
        .wrap()
        .color(srgb(color))
}

fn item(index: usize, item: &Item, k: &Kit, p: Palette) -> El {
    let key = format!("acp-item:{index}");
    let card = col()
        .key(key.clone())
        .w_full()
        .gap(GAP)
        .padding(GAP)
        .radius(ROUND);
    match item {
        Item::Info(message) => card.child(body(message.clone(), p.muted)),
        Item::User(prompt) => card
            .fill(srgb(p.active))
            .child(body("You", p.accent))
            .child(body(prompt.clone(), p.text)),
        Item::Reply(blocks) => {
            card.child(body("pi-bolt", p.accent))
                .children(blocks.iter().enumerate().map(|(n, block)| {
                    match block {
                        Block::Text(r, level) => {
                            preview::inline(r, if *level == 0 { 14. } else { 18. }, p, false)
                        }
                        Block::Code(r) => {
                            let code = r.text.clone();
                            col()
                                .w_full()
                                .padding(GAP)
                                .gap(4.)
                                .fill(srgb(0x172033))
                                .radius(ROUND)
                                .child(
                                    action(
                                        k,
                                        &format!("copy:{index}:{n}"),
                                        "Copy code",
                                        move |_, tx| tx.copy(code.clone()),
                                    )
                                    .fill(srgb(p.panel)),
                                )
                                .child(preview::inline(r, 13., p, true))
                        }
                        Block::Row(cells, _) => body(
                            cells
                                .iter()
                                .map(|c| c.text.as_str())
                                .collect::<Vec<_>>()
                                .join("  |  "),
                            p.text,
                        ),
                        Block::Rule => el().w_full().h(1.).fill(srgb(p.border)),
                        Block::Image(url) => body(format!("Image · {url}"), p.muted),
                    }
                }))
        }
        Item::Tool(_, open) | Item::Thought(_, open) => {
            let (title, detail) = match item {
                Item::Tool(v, _) => (
                    format!(
                        "{} · {}",
                        v["title"].as_str().unwrap_or("Tool"),
                        v["status"].as_str().unwrap_or("pending")
                    ),
                    open.then(|| serde_json::to_string_pretty(v).unwrap_or_default()),
                ),
                Item::Thought(text, _) => ("Thinking".into(), open.then(|| text.clone())),
                _ => unreachable!(),
            };
            let label = format!("{} {title}", if *open { "−" } else { "+" });
            card.border(1., srgb(p.border))
                .child(
                    action(k, &format!("detail:{index}"), &label, move |s, _| {
                        s.chat.toggle_detail(index)
                    })
                    .shrink(),
                )
                .children(detail.map(|value| body(value, p.muted)))
        }
        Item::Permission { params, answer, .. } => {
            let call = &params["toolCall"];
            let mut card = card
                .border(1., srgb(p.accent))
                .child(body("Permission request", p.accent))
                .child(body(
                    call["title"].as_str().unwrap_or("Tool request"),
                    p.text,
                ));
            for field in ["locations", "rawInput"] {
                if !call[field].is_null() {
                    card = card.child(body(
                        serde_json::to_string_pretty(&call[field]).unwrap_or_default(),
                        p.text,
                    ));
                }
            }
            for entry in call["content"].as_array().into_iter().flatten() {
                if entry["type"] == "diff" {
                    card = card.child(body(entry["path"].as_str().unwrap_or("Diff"), p.muted));
                    for (field, mark, color) in
                        [("oldText", "−", 0xe57373), ("newText", "+", 0x20996b)]
                    {
                        if let Some(value) = entry[field].as_str() {
                            card = card.child(body(
                                value
                                    .lines()
                                    .map(|line| format!("{mark} {line}"))
                                    .collect::<Vec<_>>()
                                    .join("\n"),
                                color,
                            ));
                        }
                    }
                } else {
                    card = card.child(body(entry.to_string(), p.text));
                }
            }
            if let Some(answer) = answer {
                return card.child(body(answer.clone(), p.muted));
            }
            for (n, option) in params["options"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
            {
                let label = option["name"]
                    .as_str()
                    .or_else(|| option["optionId"].as_str())
                    .unwrap_or("Unknown");
                card = card.child(action(
                    k,
                    &format!("approve:{index}:{n}"),
                    label,
                    move |s, _| s.chat.answer(index, Some(n)),
                ));
            }
            card.child(action(
                k,
                &format!("dismiss:{index}"),
                "Cancel",
                move |s, _| s.chat.answer(index, None),
            ))
        }
    }
}

pub(super) fn panel(s: &AppState, k: &Kit, p: Palette) -> El {
    let chat = &s.chat;
    let status = match chat.status {
        Status::Offline => "Offline",
        Status::Ready => "Ready",
        Status::Generating => "Generating…",
        Status::Starting => "Starting…",
        Status::Stopping => "Stopping…",
        Status::Cancelling => "Cancelling…",
    };
    let mut bar = row()
        .w_full()
        .center_y()
        .child(text("pi-bolt").font(type_::TITLE).color(srgb(p.text)))
        .child(el().grow(1.));
    if chat.status == Status::Ready {
        bar = bar.child(action(k, "acp-new", "New", |s, tx| {
            s.chat_action(Command::New, tx)
        }));
    }
    if !matches!(chat.status, Status::Offline | Status::Stopping) {
        bar = bar.child(action(k, "acp-stop", "Stop", |s, tx| {
            s.chat_action(Command::Stop, tx)
        }));
    }
    bar =
        bar.child(action(k, "acp-close", "×", |s, _| s.chat.pane.toggle()).label("Close ACP pane"));
    let mut log = col()
        .key("acp-history")
        .w_full()
        .h(0.)
        .grow(1.)
        .gap(GAP)
        .scroll(ScrollSpec::stick_bottom());
    if chat.items.is_empty() {
        log=log.child(body("Ask about this workspace",p.text))
            .child(body("Default mode can edit files and run commands directly. Only ACP permission requests appear here. Start only in a trusted folder.",p.muted));
    }
    log = log.children(
        chat.items
            .iter()
            .enumerate()
            .map(|(i, message)| item(i, message, k, p)),
    );
    let mut panel = col()
        .key("acp-pane")
        .w_full()
        .h_full()
        .fill(srgb(p.panel))
        .padding(PAD)
        .gap(GAP)
        .child(bar)
        .child(body(status, p.muted))
        .child(log);
    if chat.status == Status::Offline {
        panel = panel.child(
            Button::new("Start pi-bolt")
                .on_press(AppState::start_chat)
                .build(k)
                .key("acp-start"),
        );
    } else {
        panel = panel.child(
            col()
                .w_full()
                .h(92.)
                .scroll(Default::default())
                .fill(srgb(p.surface))
                .border(1., srgb(p.border))
                .radius(ROUND)
                .child(
                    text_input(&chat.input, type_::BODY)
                        .key("acp-input")
                        .label("ACP prompt")
                        .placeholder("Message pi-bolt…", srgb(p.muted))
                        .return_inserts_newline(true)
                        .padding(GAP)
                        .min_h(88.)
                        .w_full()
                        .color(srgb(p.text))
                        .on_edit(|s: &mut AppState| &mut s.chat.input),
                ),
        );
        let button = if chat.status == Status::Generating {
            Button::new("Cancel generation")
                .on_press(|s: &mut AppState, tx: &mut Tx| s.chat_action(Command::Cancel, tx))
                .build(k)
                .key("acp-cancel")
        } else {
            Button::new("Send")
                .disabled(chat.status != Status::Ready || chat.input.text.trim().is_empty())
                .on_press(AppState::submit_chat)
                .build(k)
                .key("acp-send")
        };
        panel = panel.child(
            row()
                .w_full()
                .child(action(k, "acp-latest", "Latest ↓", |_, tx| {
                    tx.scroll_to_bottom("acp-history")
                }))
                .child(el().grow(1.))
                .child(button),
        );
    }
    panel
}
