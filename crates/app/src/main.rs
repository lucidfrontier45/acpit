// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

#![forbid(unsafe_code)]

mod bridge;
mod model;
mod runtime;
mod state;
mod theme;
mod view;
mod workspace;

#[cfg(test)]
mod tests;

use rune::{App, AppSpec};

use crate::state::AppState;

fn main() {
    let app = App::new(AppSpec::<AppState> {
        setup: Some(crate::state::set_waker),
        poll: Some(crate::state::poll),
        on_key: Some(crate::state::on_key),
        ..AppSpec::new(
            "acpit",
            (1280.0, 820.0),
            crate::state::init,
            crate::view::view,
        )
    })
    .on_quit_request(crate::state::on_quit_request);

    let handle = app.handle();
    app.on_ready(move |_| {
        handle.update(crate::state::on_ready);
    })
    .run();
}
