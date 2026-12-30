// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

mod app;
mod editor;
mod icons;
mod markdown;
mod terminal;
mod theme;
mod workspace;

#[cfg(test)]
mod tests;

use gpui::{App, WindowOptions, prelude::*};

fn main() {
    let runtime = tokio::runtime::Runtime::new().expect("could not start workspace runtime");
    let _entered = runtime.enter();
    let root = std::env::args_os().nth(1).map(std::path::PathBuf::from);
    gpui_platform::application()
        .with_assets(icons::Icons)
        .run(move |cx: &mut App| {
            app::bind_keys(cx);
            editor::bind(cx);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();

            let opening = cx.open_window(WindowOptions::default(), move |window, cx| {
                window.set_window_title("acpit");
                let workspace = cx.new(|cx| app::Workspace::new(window, cx));
                if let Some(root) = root {
                    workspace.update(cx, |app, cx| app.switch(root, window, cx));
                }
                let weak = workspace.downgrade();
                window.on_window_should_close(cx, move |window, cx| {
                    weak.update(cx, |app, cx| app.request_close(window, cx))
                        .unwrap_or(true)
                });
                workspace
            });
            cx.spawn(async move |cx| {
                opening.await.expect("could not open the acpit window");
                cx.update(|cx| cx.activate(true));
            })
            .detach();
        });
}
