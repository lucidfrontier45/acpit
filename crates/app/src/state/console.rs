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

impl AppState {
    pub(crate) fn toggle_panel(&mut self, tx: &mut Tx) {
        if !self.panel && self.shells.is_empty() {
            self.new_shell(tx);
            return;
        }
        self.panel = !self.panel;
        if self.panel {
            tx.focus("terminal", false)
        } else {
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
        tx.focus("terminal", false);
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
    }
    pub(crate) fn close_shell(&mut self, i: usize, tx: &mut Tx) {
        self.active_shell =
            crate::model::session::remove_console(&mut self.shells, self.active_shell, i);
        if self.shells.is_empty() {
            self.panel = false;
            self.focus_editor(tx)
        } else {
            tx.focus("terminal", false)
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
        let (key, key_char) = match &event.key {
            Key::Command(c) => (c.to_string(), None),
            Key::Text(t) => (t.to_lowercase(), Some(t.clone())),
            k => (format!("{k:?}").to_lowercase(), None),
        };
        shell.grid_mut().key(
            &KeyInput {
                key,
                key_char,
                ctrl: event.mods.ctrl || event.mods.cmd,
            },
            None,
        )
    }
}
