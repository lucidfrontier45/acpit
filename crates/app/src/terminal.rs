// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! GPUI projection of an Alacritty grid. Only WorkspaceClient owns the PTY.
use crate::workspace::Client;
use acpit_transport::TerminalEvent;
use alacritty_terminal::{
    Term,
    event::{Event, EventListener},
    grid::{Dimensions, Scroll},
    term::{TermMode, cell::Flags},
    vte::ansi::{Color, CursorShape, Processor},
};
use gpui::{prelude::*, *};
use tokio::sync::mpsc;

#[derive(Clone, Copy, PartialEq)]
struct SizeCells(u16, u16);
impl Dimensions for SizeCells {
    fn columns(&self) -> usize {
        self.0.into()
    }
    fn screen_lines(&self) -> usize {
        self.1.into()
    }
    fn total_lines(&self) -> usize {
        self.screen_lines()
    }
}

enum Command {
    Write(Vec<u8>),
    Resize(SizeCells),
}

#[derive(Clone)]
struct Replies(mpsc::UnboundedSender<Command>);
impl EventListener for Replies {
    fn send_event(&self, event: Event) {
        // The VTE parser reports the real grid position, including split CSI sequences.
        if let Event::PtyWrite(text) = event {
            let _ = self.0.send(Command::Write(text.into_bytes()));
        }
    }
}

async fn drive(
    client: Client,
    size: SizeCells,
    mut commands: mpsc::UnboundedReceiver<Command>,
    output: mpsc::Sender<Vec<u8>>,
) -> Result<String, acpit_protocol::RpcError> {
    let session = client.term_open(size.0, size.1, None, None).await?;
    // Keep ordered input independent of output draining and tab cancellation.
    let input = async {
        while let Some(command) = commands.recv().await {
            match command {
                Command::Write(bytes) => session.input(bytes).await?,
                Command::Resize(size) => session.resize(size.0, size.1).await?,
            }
        }
        Ok("Closed".into())
    };
    let result = pump(&session, &output, input).await;
    session.close().await?;
    result
}

async fn pump(
    session: &acpit_transport::TerminalSession,
    output: &mpsc::Sender<Vec<u8>>,
    input: impl Future<Output = acpit_protocol::RpcResult<String>>,
) -> acpit_protocol::RpcResult<String> {
    let drain = async {
        while let Some(event) = session.recv().await? {
            match event {
                TerminalEvent::Output(data) => {
                    if output.send(data).await.is_err() {
                        break;
                    }
                }
                TerminalEvent::Exit { code } => {
                    return Ok(code.map_or_else(|| "Exit".into(), |c| format!("Exit: {c}")));
                }
            }
        }
        Ok("Closed".into())
    };
    tokio::select! {
        _ = output.closed() => Ok("Closed".into()),
        result = input => result,
        result = drain => result,
    }
}

pub struct Console {
    pub focus: FocusHandle,
    term: Term<Replies>,
    size: SizeCells,
    commands: mpsc::UnboundedSender<Command>,
    parser: Processor,
    status: Option<String>,
    _reader: Task<()>,
}

#[cfg(test)]
#[path = "tests/terminal.rs"]
mod tests;

impl Console {
    pub fn new(client: Client, cx: &mut Context<Self>) -> Self {
        let size = SizeCells(100, 12);
        let (commands, rx) = mpsc::unbounded_channel();
        let (tx, mut output) = mpsc::channel(32);
        let job = tokio::spawn(drive(client, size, rx, tx));
        let reader = cx.spawn(async move |this, cx| {
            while let Some(bytes) = output.recv().await {
                if this
                    .update(cx, |view, cx| {
                        view.parser.advance(&mut view.term, &bytes);
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
            }
            let status = match job.await {
                Ok(Ok(s)) => s,
                Ok(Err(e)) => e.to_string(),
                Err(e) => e.to_string(),
            };
            let _ = this.update(cx, |view, cx| {
                view.status = Some(status);
                cx.notify();
            });
        });
        Self {
            focus: cx.focus_handle(),
            term: Term::new(Default::default(), &size, Replies(commands.clone())),
            commands,
            size,
            parser: Processor::new(),
            status: None,
            _reader: reader,
        }
    }

    fn key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let k = &event.keystroke;
        let ctrl = k.modifiers.control || k.modifiers.platform;
        let data = match k.key.as_str() {
            "v" if ctrl => {
                let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) else {
                    return;
                };
                if self.term.mode().contains(TermMode::BRACKETED_PASTE) {
                    format!("\x1b[200~{}\x1b[201~", text.replace('\x1b', ""))
                } else {
                    text.replace("\r\n", "\n").replace('\n', "\r")
                }
            }
            "enter" => "\r".into(),
            "backspace" => "\x7f".into(),
            "escape" => "\x1b".into(),
            "tab" => "\t".into(),
            "home" => "\x1b[H".into(),
            "end" => "\x1b[F".into(),
            "delete" => "\x1b[3~".into(),
            "pageup" => "\x1b[5~".into(),
            "pagedown" => "\x1b[6~".into(),
            "up" | "down" | "right" | "left" => {
                let dir = match k.key.as_str() {
                    "up" => 'A',
                    "down" => 'B',
                    "right" => 'C',
                    _ => 'D',
                };
                let prefix = if self.term.mode().contains(TermMode::APP_CURSOR) {
                    'O'
                } else {
                    '['
                };
                format!("\x1b{prefix}{dir}")
            }
            "space" => " ".into(),
            key if ctrl && key.len() == 1 => char::from(key.as_bytes()[0] & 31).to_string(),
            _ => match &k.key_char {
                Some(s) => s.clone(),
                None => return,
            },
        };
        cx.stop_propagation();
        self.term.scroll_display(Scroll::Bottom);
        let _ = self.commands.send(Command::Write(data.into_bytes()));
        cx.notify();
    }

    fn resize(&mut self, bounds: Bounds<Pixels>, cx: &mut Context<Self>) {
        let size = SizeCells(
            (f32::from(bounds.size.width) / 7.7).clamp(2., 500.) as u16,
            (f32::from(bounds.size.height) / 18.).clamp(2., 200.) as u16,
        );
        if size != self.size {
            self.size = size;
            self.term.resize(size);
            let _ = self.commands.send(Command::Resize(size));
            cx.notify();
        }
    }

    fn rows(&self) -> Vec<StyledText> {
        let content = self.term.renderable_content();
        let mut lines = Vec::new();
        let mut text = String::new();
        let mut styles = Vec::new();
        for cell in content.display_iter {
            if cell.point.column.0 == 0 && !text.is_empty() {
                lines.push(
                    StyledText::new(std::mem::take(&mut text))
                        .with_highlights(std::mem::take(&mut styles)),
                );
            }
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                continue;
            }
            let start = text.len();
            text.push(if cell.flags.contains(Flags::HIDDEN) {
                ' '
            } else {
                cell.c
            });
            if let Some(extra) = cell.zerowidth() {
                text.extend(extra);
            }
            let (mut fg, mut bg) = (color(cell.fg), color(cell.bg));
            if cell.flags.contains(Flags::INVERSE)
                || (cell.point == content.cursor.point
                    && content.cursor.shape != CursorShape::Hidden)
            {
                std::mem::swap(&mut fg, &mut bg);
            }
            styles.push((
                start..text.len(),
                HighlightStyle {
                    color: Some(fg.into()),
                    background_color: Some(bg.into()),
                    font_weight: cell.flags.contains(Flags::BOLD).then_some(FontWeight::BOLD),
                    ..Default::default()
                },
            ));
        }
        lines.push(StyledText::new(text).with_highlights(styles));
        lines
    }
}

fn color(color: Color) -> Rgba {
    let n = match color {
        Color::Spec(c) => return rgb(u32::from_be_bytes([0, c.r, c.g, c.b])),
        Color::Named(n) => n as usize,
        Color::Indexed(n) => usize::from(n),
    };
    const ANSI: [u32; 16] = [
        0x121722, 0xf06c75, 0x98c379, 0xe5c07b, 0x61afef, 0xc678dd, 0x56b6c2, 0xd7dae0, 0x687384,
        0xff8080, 0xb2e38c, 0xffda88, 0x85c8ff, 0xdd90ff, 0x76e1ee, 0xffffff,
    ];
    match n {
        0..16 => rgb(ANSI[n]),
        16..232 => {
            let v = n - 16;
            let component = |x: usize| [0, 95, 135, 175, 215, 255][x % 6];
            rgb(u32::from_be_bytes([
                0,
                component(v / 36),
                component(v / 6),
                component(v),
            ]))
        }
        232..=255 => rgb((8 + 10 * (n as u32 - 232)) * 0x010101),
        257 => rgb(0x121722),
        _ => rgb(0xe3e7ef),
    }
}

impl Render for Console {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.weak_entity();
        div()
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(rgb(0x121722))
            .text_color(rgb(0xe3e7ef))
            .track_focus(&self.focus)
            .font_family("Consolas")
            .text_size(px(14.))
            .line_height(px(18.))
            .whitespace_nowrap()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, _, window, cx| window.focus(&s.focus, cx)),
            )
            .on_key_down(cx.listener(Self::key))
            .on_scroll(cx.listener(|s, e: &ScrollEvent, _, cx| {
                let delta = f32::from(e.delta.pixel_delta(px(18.)).y) / 18.;
                s.term.scroll_display(Scroll::Delta(delta.round() as i32));
                cx.notify();
            }))
            .child(
                canvas(
                    move |bounds, _, cx| {
                        let _ = this.update(cx, |s, cx| s.resize(bounds, cx));
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .children(
                self.rows()
                    .into_iter()
                    .map(|row| div().h(px(18.)).child(row)),
            )
            .when_some(self.status.clone(), |view, status| {
                view.child(
                    div()
                        .absolute()
                        .bottom_0()
                        .right_0()
                        .bg(rgb(0x334155))
                        .px_2()
                        .child(status),
                )
            })
    }
}
