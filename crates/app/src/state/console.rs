// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

use super::AppState;
use crate::model::{
    events::Event,
    terminal::{KeyInput, SizeCells, TerminalModel, drive},
};
use rune::{Key, KeyEvent, Tx};
use tokio::sync::{mpsc, oneshot};

pub(crate) struct Console {
    pub id: u64,
    pub agent: Option<String>,
    grid: TerminalModel,
    rows: std::cell::OnceCell<Vec<std::rc::Rc<rune::GridRow>>>,
    wheel_remainder: f32,
    pub exit: Option<String>,
}

impl Console {
    fn new(id: u64, grid: TerminalModel) -> Self {
        Self {
            id,
            grid,
            agent: None,
            rows: Default::default(),
            wheel_remainder: 0.,
            exit: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn fixture(id: u64) -> Self {
        let (tx, _) = mpsc::unbounded_channel();
        Self::new(id, TerminalModel::new(SizeCells(90, 12), tx))
    }

    pub(crate) fn grid(&self) -> &TerminalModel {
        &self.grid
    }

    pub(crate) fn grid_mut(&mut self) -> &mut TerminalModel {
        self.rows.take();
        &mut self.grid
    }

    // A non-terminal UI change must not re-shape the entire terminal.
    pub(crate) fn rows(
        &self,
        render: fn(crate::model::terminal::Line) -> std::rc::Rc<rune::GridRow>,
    ) -> Vec<std::rc::Rc<rune::GridRow>> {
        self.rows
            .get_or_init(|| self.grid.rows().into_iter().map(render).collect())
            .clone()
    }

    pub(crate) fn scroll(&mut self, dy: f32) {
        self.wheel_remainder += dy;
        let lines = (self.wheel_remainder / 18.) as i32;
        if lines != 0 {
            self.wheel_remainder -= lines as f32 * 18.;
            self.grid_mut().scroll(lines)
        }
    }
}

/// Rune reports physical Control on macOS as text with Ctrl, not Command.
/// Keep Ctrl+Alt text literal: Windows layouts use that combination for AltGr.
pub(crate) fn key_input(event: &KeyEvent) -> KeyInput {
    let chord = event.mods.ctrl || event.mods.cmd;
    match &event.key {
        Key::Text(text)
            if event.mods.ctrl && !event.mods.alt && !event.mods.cmd && text.len() == 1 =>
        {
            KeyInput {
                key: text.to_ascii_lowercase(),
                key_char: None,
                ctrl: true,
            }
        }
        Key::Text(text) => KeyInput {
            key: text.to_lowercase(),
            key_char: Some(text.clone()),
            ctrl: false,
        },
        Key::Command(c) => KeyInput {
            key: c.to_string(),
            key_char: None,
            ctrl: chord,
        },
        other => KeyInput {
            key: format!("{other:?}").to_lowercase(),
            key_char: None,
            ctrl: chord,
        },
    }
}

impl AppState {
    pub(crate) fn agent_output(&mut self, id: &str, data: &[u8]) {
        if self.chat.dismissed_terminals.contains(id) {
            return;
        }
        let index = self
            .shells
            .iter()
            .position(|shell| shell.agent.as_deref() == Some(id))
            .unwrap_or_else(|| {
                self.sequence += 1;
                let (tx, _) = mpsc::unbounded_channel();
                let mut shell =
                    Console::new(self.sequence, TerminalModel::new(SizeCells(100, 30), tx));
                shell.agent = Some(id.into());
                self.shells.push(shell);
                self.active_shell = self.shells.len() - 1;
                self.panel = true;
                self.active_shell
            });
        self.shells[index].grid_mut().advance(data);
    }
    pub(crate) fn focus_terminal(&mut self, tx: &mut Tx) {
        self.next_selection();
        tx.focus("terminal", false);
    }

    pub(crate) fn toggle_panel(&mut self, tx: &mut Tx) {
        if !self.panel && self.shells.is_empty() {
            self.new_shell(tx);
            return;
        }
        self.panel = !self.panel;
        if self.panel {
            self.focus_terminal(tx)
        } else {
            self.next_selection();
            self.focus_editor(tx)
        }
    }
    pub(crate) fn new_shell(&mut self, tx: &mut Tx) {
        let (Some(client), Some(jobs)) = (self.client.clone(), &self.jobs) else {
            self.notify_at("Open a folder before starting a shell".into(), tx);
            return;
        };
        let size = self
            .shells
            .first()
            .map_or(SizeCells(90, 12), |c| c.grid.size);
        self.sequence += 1;
        let id = self.sequence;
        let (commands, input) = mpsc::unbounded_channel();
        self.active_shell = self.shells.len();
        self.shells
            .push(Console::new(id, TerminalModel::new(size, commands)));
        self.panel = true;
        let bridge = self.bridge.handle();
        let generation = self.generation;
        jobs.spawn(async move {
            let (output, mut rx) = mpsc::channel::<Vec<u8>>(16);
            let forward = async {
                while let Some(mut data) = rx.recv().await {
                    while data.len() < 65536 {
                        let Ok(bytes) = rx.try_recv() else { break };
                        data.extend(bytes);
                    }
                    let (ack, wait) = oneshot::channel();
                    bridge.send(generation, Event::Output(id, data, ack));
                    if wait.await.is_err() {
                        break;
                    }
                }
            };
            let (result, ()) = tokio::join!(drive(client, size, input, output), forward);
            bridge.send(
                generation,
                Event::ShellExit(id, result.unwrap_or_else(|e| e.to_string())),
            );
        });
        self.focus_terminal(tx);
    }
    pub(crate) fn close_shell(&mut self, i: usize, tx: &mut Tx) {
        if let Some(id) = self.shells.get(i).and_then(|s| s.agent.as_ref()) {
            self.chat.dismissed_terminals.insert(id.clone());
        }
        self.active_shell =
            crate::model::session::remove_console(&mut self.shells, self.active_shell, i);
        if self.shells.is_empty() {
            self.panel = false;
            self.next_selection();
            self.focus_editor(tx)
        } else {
            self.focus_terminal(tx)
        }
    }
    pub(crate) fn paste_shell(&mut self, id: u64, value: &str) {
        if let Some(shell) = self.shells.iter_mut().find(|c| c.id == id) {
            shell.grid_mut().key(
                &KeyInput {
                    key: "v".into(),
                    ctrl: true,
                    key_char: None,
                },
                Some(value),
            );
        }
    }
    pub(crate) fn shell_key(&mut self, event: &KeyEvent, tx: &mut Tx) -> bool {
        let Some(shell) = self.shells.get_mut(self.active_shell) else {
            return false;
        };
        if event.is_command('v') {
            let id = shell.id;
            tx.read_clipboard(move |s: &mut AppState, c, _| s.paste_shell(id, c.text()));
            return true;
        }
        shell.grid_mut().key(&key_input(event), None)
    }
}
