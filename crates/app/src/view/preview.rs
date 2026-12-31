// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

use super::*;
use crate::model::markdown::{Block, RichText, local_image};
use rune::{Link, Span, rich};

pub(super) fn inline(r: &RichText, size: f32, p: Palette, code: bool) -> El {
    let spans = r
        .spans
        .iter()
        .map(|(range, style)| {
            let mut span = Span::new(range.start, range.end);
            if style.bold {
                span = span.bold()
            }
            if style.italic {
                span = span.italic()
            }
            if let Some(color) = style.color {
                span = span.color(srgb(color))
            }
            span
        })
        .collect();
    let mut line = rich(r.text.clone(), spans)
        .font(font(size, code))
        .wrap()
        .w_full()
        .color(srgb(if code { 0xe5e7eb } else { p.text }));
    for (range, url) in r.links() {
        if url.starts_with("https://") || url.starts_with("http://") {
            line = line.link(Link::new(range, url.clone()).href(url));
        }
    }
    line.on_link(|s: &mut AppState, url, tx| {
        if let Err(e) = tx.open_url_redacted(url) {
            s.notify_at(e.to_string(), tx)
        }
    })
}
pub(super) fn panel(s: &AppState, i: usize, p: Palette) -> El {
    let preview = &s.files[i].preview;
    let path = &s.tabs.tabs[i + 1];
    col()
        .key("preview")
        .w(0.)
        .grow(1.)
        .h_full()
        .scroll(Default::default())
        .padding(PAD)
        .gap(PAD)
        .fill(srgb(p.panel))
        .border(1., srgb(p.border))
        .children(preview.blocks.iter().map(|block| {
            match block {
                Block::Text(r, level) => inline(
                    r,
                    match level {
                        0 => 15.,
                        1 => 27.,
                        2 => 22.,
                        _ => 18.,
                    },
                    p,
                    false,
                ),
                Block::Code(r) => col()
                    .padding(PAD)
                    .radius(ROUND)
                    .fill(srgb(0x172033))
                    .child(inline(r, 13., p, true)),
                Block::Row(cells, header) => row()
                    .w_full()
                    .fill(srgb(if *header { p.active } else { p.panel }))
                    .children(cells.iter().map(|cell| {
                        col()
                            .w(0.)
                            .grow(1.)
                            .border(1., srgb(p.border))
                            .padding(5.)
                            .child(inline(cell, 14., p, false))
                    })),
                Block::Rule => el().h(1.).w_full().fill(srgb(p.border)),
                Block::Image(url) => {
                    match local_image(path, url).and_then(|key| preview.images.get(&key)) {
                        Some(image) if image.error().is_none() => el()
                            .w_full()
                            .h(200.)
                            .label(url.clone())
                            .pixels_fit(image.pixels(), rune::SurfaceFit::Fit),
                        _ => text(format!("Image unavailable: {url}"))
                            .wrap()
                            .color(srgb(p.muted)),
                    }
                }
            }
        }))
}
