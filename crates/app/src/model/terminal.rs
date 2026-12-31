// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! Terminal model: the PTY session driver on Tokio plus the Alacritty grid, key encoding
//! and cell-to-style projection. Only `WorkspaceClient` owns the PTY.

use std::ops::Range;

use acpit_transport::TerminalEvent;
use alacritty_terminal::{
    Term,
    event::{Event, EventListener},
    grid::{Dimensions, Scroll},
    term::{TermMode, cell::Flags},
    vte::ansi::{Color, CursorShape, Processor},
};
use tokio::sync::mpsc;

use crate::workspace::Client;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SizeCells(pub(crate) u16, pub(crate) u16);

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

/// Terminal cell size for a pixel-sized panel (7.7 x 18 px per cell).
pub(crate) fn cells_for(width_px: f32, height_px: f32) -> SizeCells {
    SizeCells(
        (width_px / 7.7).clamp(2., 500.) as u16,
        (height_px / 18.).clamp(2., 200.) as u16,
    )
}

pub(crate) enum Command {
    Write(Vec<u8>),
    Resize(SizeCells),
}

/// Forwards the terminal's replies (cursor reports and similar) to the PTY.
#[derive(Clone)]
pub(crate) struct Replies(pub(crate) mpsc::UnboundedSender<Command>);

impl EventListener for Replies {
    fn send_event(&self, event: Event) {
        // The VTE parser reports the real grid position, including split CSI sequences.
        if let Event::PtyWrite(text) = event {
            let _ = self.0.send(Command::Write(text.into_bytes()));
        }
    }
}

pub(crate) async fn drive(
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

pub(crate) async fn pump(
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

/// A key press as the platform reported it, without toolkit types.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct KeyInput {
    /// Toolkit key name: "enter", "left", "a", "space", …
    pub key: String,
    /// The character the layout produced, when any. Set for plain typing and for layout
    /// characters such as AltGr's, which insert text and are never control chords.
    pub key_char: Option<String>,
    /// A control chord is held: Ctrl or Command, and the key is not layout text.
    pub ctrl: bool,
}

/// Bytes a key press sends to the PTY, or `None` when it produces no input. `clipboard`
/// is the clipboard text for a paste.
pub(crate) fn key_bytes(mode: TermMode, k: &KeyInput, clipboard: Option<&str>) -> Option<Vec<u8>> {
    let data = match k.key.as_str() {
        "v" if k.ctrl => {
            let text = clipboard?;
            if mode.contains(TermMode::BRACKETED_PASTE) {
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
            let prefix = if mode.contains(TermMode::APP_CURSOR) {
                'O'
            } else {
                '['
            };
            format!("\x1b{prefix}{dir}")
        }
        "space" => " ".into(),
        // A character the layout produced (AltGr on Windows) inserts as text, even when
        // Ctrl is reported with it: masking it would send a control byte instead.
        _ if k.key_char.is_some() => k.key_char.clone()?,
        key if k.ctrl && key.len() == 1 => char::from(key.as_bytes()[0] & 31).to_string(),
        _ => return None,
    };
    Some(data.into_bytes())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CellStyle {
    /// 0xRRGGBB foreground.
    pub fg: u32,
    /// 0xRRGGBB background.
    pub bg: u32,
    pub bold: bool,
    pub wide: bool,
}

/// One rendered row: the text and a style per byte range.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Line {
    pub text: String,
    pub styles: Vec<(Range<usize>, CellStyle)>,
}

/// Projects the visible grid into styled lines. The cursor cell is drawn inverted.
pub(crate) fn rows(term: &Term<Replies>) -> Vec<Line> {
    let content = term.renderable_content();
    let mut lines = Vec::new();
    let mut text = String::new();
    let mut styles = Vec::new();
    for cell in content.display_iter {
        if cell.point.column.0 == 0 && !text.is_empty() {
            lines.push(Line {
                text: std::mem::take(&mut text),
                styles: std::mem::take(&mut styles),
            });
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
            || (cell.point == content.cursor.point && content.cursor.shape != CursorShape::Hidden)
        {
            std::mem::swap(&mut fg, &mut bg);
        }
        styles.push((
            start..text.len(),
            CellStyle {
                fg,
                bg,
                bold: cell.flags.contains(Flags::BOLD),
                wide: cell.flags.contains(Flags::WIDE_CHAR),
            },
        ));
    }
    lines.push(Line { text, styles });
    lines
}

/// Default palette colour for a terminal colour, as 0xRRGGBB.
pub(crate) fn color(color: Color) -> u32 {
    let n = match color {
        Color::Spec(c) => return u32::from_be_bytes([0, c.r, c.g, c.b]),
        Color::Named(n) => n as usize,
        Color::Indexed(n) => usize::from(n),
    };
    const ANSI: [u32; 16] = [
        0x121722, 0xf06c75, 0x98c379, 0xe5c07b, 0x61afef, 0xc678dd, 0x56b6c2, 0xd7dae0, 0x687384,
        0xff8080, 0xb2e38c, 0xffda88, 0x85c8ff, 0xdd90ff, 0x76e1ee, 0xffffff,
    ];
    match n {
        0..16 => ANSI[n],
        16..232 => {
            let v = n - 16;
            let component = |x: usize| [0, 95, 135, 175, 215, 255][x % 6];
            u32::from_be_bytes([0, component(v / 36), component(v / 6), component(v)])
        }
        232..=255 => (8 + 10 * (n as u32 - 232)) * 0x010101,
        257 => 0x121722,
        _ => 0xe3e7ef,
    }
}

/// Grid, parser and PTY command channel of one terminal tab.
pub(crate) struct TerminalModel {
    pub(crate) term: Term<Replies>,
    pub(crate) size: SizeCells,
    commands: mpsc::UnboundedSender<Command>,
    parser: Processor,
}

impl TerminalModel {
    /// `commands` is the sender half of the channel the `drive` task consumes.
    pub(crate) fn new(size: SizeCells, commands: mpsc::UnboundedSender<Command>) -> Self {
        Self {
            term: Term::new(Default::default(), &size, Replies(commands.clone())),
            size,
            commands,
            parser: Processor::new(),
        }
    }

    /// Feeds PTY output through the ANSI parser.
    pub(crate) fn advance(&mut self, bytes: &[u8]) {
        self.parser.advance(&mut self.term, bytes);
    }

    pub(crate) fn scroll(&mut self, delta: i32) {
        self.term.scroll_display(Scroll::Delta(delta));
    }

    pub(crate) fn scroll_to_bottom(&mut self) {
        self.term.scroll_display(Scroll::Bottom);
    }

    /// Resizes the grid; returns true when the PTY must be told.
    pub(crate) fn resize(&mut self, size: SizeCells) -> bool {
        if size == self.size {
            return false;
        }
        self.size = size;
        self.term.resize(size);
        true
    }

    pub(crate) fn write(&self, bytes: Vec<u8>) {
        let _ = self.commands.send(Command::Write(bytes));
    }

    pub(crate) fn resize_pty(&self, size: SizeCells) {
        let _ = self.commands.send(Command::Resize(size));
    }

    /// Encodes a key press and sends it, jumping to the bottom of the scrollback.
    pub(crate) fn key(&mut self, k: &KeyInput, clipboard: Option<&str>) -> bool {
        let Some(bytes) = key_bytes(*self.term.mode(), k, clipboard) else {
            return false;
        };
        self.scroll_to_bottom();
        self.write(bytes);
        true
    }

    pub(crate) fn rows(&self) -> Vec<Line> {
        rows(&self.term)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::vte::ansi::NamedColor;

    fn key(name: &str, ctrl: bool) -> KeyInput {
        KeyInput {
            key: name.into(),
            key_char: None,
            ctrl,
        }
    }

    #[test]
    fn keys_encode_like_a_terminal() {
        let normal = TermMode::NONE;
        let app = TermMode::APP_CURSOR;
        assert_eq!(
            key_bytes(normal, &key("enter", false), None).unwrap(),
            b"\r"
        );
        assert_eq!(
            key_bytes(normal, &key("backspace", false), None).unwrap(),
            b"\x7f"
        );
        assert_eq!(
            key_bytes(normal, &key("escape", false), None).unwrap(),
            b"\x1b"
        );
        assert_eq!(key_bytes(normal, &key("tab", false), None).unwrap(), b"\t");
        assert_eq!(
            key_bytes(normal, &key("up", false), None).unwrap(),
            b"\x1b[A"
        );
        assert_eq!(
            key_bytes(app, &key("left", false), None).unwrap(),
            b"\x1bOD"
        );
        assert_eq!(key_bytes(normal, &key("c", true), None).unwrap(), b"\x03");
        assert_eq!(key_bytes(normal, &key("space", false), None).unwrap(), b" ");
        assert_eq!(
            key_bytes(
                normal,
                &KeyInput {
                    key: "a".into(),
                    key_char: Some("a".into()),
                    ctrl: false
                },
                None
            )
            .unwrap(),
            b"a"
        );
        assert!(
            key_bytes(
                normal,
                &KeyInput {
                    key: "shift".into(),
                    key_char: None,
                    ctrl: false
                },
                None
            )
            .is_none()
        );
        assert!(
            key_bytes(normal, &key("v", true), None).is_none(),
            "paste without clipboard"
        );
        assert_eq!(
            key_bytes(
                normal,
                &KeyInput {
                    key: "@".into(),
                    key_char: Some("@".into()),
                    ctrl: true
                },
                None
            )
            .unwrap(),
            b"@",
            "layout text inserts even when Ctrl is reported with it"
        );
    }

    #[test]
    fn paste_respects_bracketed_paste_mode() {
        let k = key("v", true);
        assert_eq!(
            key_bytes(TermMode::BRACKETED_PASTE, &k, Some("a\x1bb\n")).unwrap(),
            b"\x1b[200~ab\n\x1b[201~"
        );
        assert_eq!(
            key_bytes(TermMode::NONE, &k, Some("a\r\nb\n")).unwrap(),
            b"a\rb\r"
        );
    }

    #[test]
    fn cells_follow_the_panel_size_with_clamps() {
        assert_eq!(cells_for(770., 180.), SizeCells(100, 10));
        assert_eq!(cells_for(0., 0.), SizeCells(2, 2));
        assert_eq!(cells_for(100000., 100000.), SizeCells(500, 200));
    }

    #[test]
    fn grid_projects_styled_lines_and_the_cursor_is_inverted() {
        let (tx, _rx) = mpsc::unbounded_channel();
        let mut model = TerminalModel::new(SizeCells(10, 3), tx);
        model.advance(b"\x1b[31mAB\x1b[0m C\r\n\x1b[1mD\x1b[7mE");
        let lines = model.rows();
        assert_eq!(lines.len(), 3, "every screen row is emitted");
        assert_eq!(lines[0].text, "AB C      ");
        let red = CellStyle {
            fg: 0xf06c75,
            bg: 0x121722,
            bold: false,
            wide: false,
        };
        assert_eq!(
            &lines[0].styles[..2],
            &[(0..1, red), (1..2, red)],
            "one span per cell"
        );
        assert_eq!(&lines[1].text[0..1], "D");
        let (_, bold) = lines[1].styles[0].clone();
        assert!(bold.bold);
        let (_, inverse) = lines[1].styles[1].clone();
        assert_eq!(
            (inverse.fg, inverse.bg),
            (0x121722, 0xe3e7ef),
            "inverse swaps fg/bg"
        );
        assert!(model.key(&key("enter", false), None));
        assert!(model.resize(SizeCells(20, 5)));
        assert!(!model.resize(SizeCells(20, 5)));
        assert_eq!(model.term.columns(), 20);
    }

    #[test]
    fn palette_maps_named_indexed_and_true_colour() {
        assert_eq!(color(Color::Named(NamedColor::Background)), 0x121722);
        assert_eq!(color(Color::Indexed(1)), 0xf06c75);
        assert_eq!(color(Color::Indexed(16)), 0x000000);
        assert_eq!(color(Color::Indexed(231)), 0xffffff);
        assert_eq!(color(Color::Indexed(255)), 0xeeeeee);
        assert_eq!(
            color(Color::Spec(alacritty_terminal::vte::ansi::Rgb {
                r: 1,
                g: 2,
                b: 3
            })),
            0x010203
        );
    }
}
