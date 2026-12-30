// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! Selective port of Markion v0.8.3's preview blocks, Markdown options
//! and code_line_text span projection. See assets/LICENSE.markion.

use crate::{theme::Palette, workspace::Client};
use gpui::{prelude::*, *};
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use std::{
    collections::HashMap,
    ops::Range,
    sync::{Arc, LazyLock},
};
use syntect::{easy::HighlightLines, highlighting::ThemeSet, parsing::SyntaxSet};

#[derive(Default)]
struct RichText {
    text: String,
    styles: Vec<(Range<usize>, HighlightStyle)>,
    links: Vec<(Range<usize>, String)>,
}

impl RichText {
    fn push(&mut self, text: &str, style: HighlightStyle) {
        let start = self.text.len();
        self.text.push_str(text);
        self.styles.push((start..self.text.len(), style));
    }

    fn render(&self, id: usize) -> AnyElement {
        let text = StyledText::new(self.text.clone()).with_highlights(self.styles.clone());
        if self.links.is_empty() {
            return text.into_any_element();
        }
        let links = self.links.clone();
        InteractiveText::new(("link", id), text)
            .on_click(
                links.iter().map(|(range, _)| range.clone()).collect(),
                move |i, _, cx| {
                    let url = &links[i].1;
                    if url.starts_with("https://") || url.starts_with("http://") {
                        cx.open_url(url);
                    }
                },
            )
            .into_any_element()
    }
}

enum PreviewBlock {
    Text(RichText, u8),
    Row(Vec<RichText>, bool),
    Code(RichText),
    Image(String),
    Rule,
}

fn highlight(code: String, language: &str) -> RichText {
    static SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(SyntaxSet::load_defaults_newlines);
    static THEMES: LazyLock<ThemeSet> = LazyLock::new(ThemeSet::load_defaults);
    let syntax = SYNTAXES
        .find_syntax_by_token(language)
        .unwrap_or_else(|| SYNTAXES.find_syntax_plain_text());
    let mut lexer = HighlightLines::new(syntax, &THEMES.themes["base16-ocean.dark"]);
    let mut rich = RichText::default();
    for line in code.split_inclusive('\n') {
        if let Ok(tokens) = lexer.highlight_line(line, &SYNTAXES) {
            for (style, span) in tokens {
                let c = style.foreground;
                let color = rgb(u32::from_be_bytes([0, c.r, c.g, c.b]));
                rich.push(
                    span,
                    HighlightStyle {
                        color: Some(color.into()),
                        ..Default::default()
                    },
                );
            }
        } else {
            rich.text.push_str(line);
        }
    }
    rich
}

fn parse(source: &str) -> Vec<PreviewBlock> {
    let mut blocks = Vec::new();
    let mut text = RichText::default();
    let mut heading = 0;
    let mut style = HighlightStyle::default();
    let mut link = None;
    let mut row = Vec::new();
    let mut code = String::new();
    let mut language = String::new();
    let mut in_code = false;
    let mut image = false;
    let flush = |blocks: &mut Vec<_>, text: &mut RichText, heading| {
        if !text.text.is_empty() {
            blocks.push(PreviewBlock::Text(std::mem::take(text), heading));
        }
    };
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_SMART_PUNCTUATION
        | Options::ENABLE_GFM;
    for event in Parser::new_ext(source, options) {
        if image {
            if matches!(event, Event::End(TagEnd::Image)) {
                image = false;
            }
            continue;
        }
        match event {
            Event::Start(Tag::Heading { level, .. }) => heading = level as u8,
            Event::Start(Tag::Strong) => style.font_weight = Some(FontWeight::BOLD),
            Event::End(TagEnd::Strong) => style.font_weight = None,
            Event::Start(Tag::Emphasis) => style.font_style = Some(FontStyle::Italic),
            Event::End(TagEnd::Emphasis) => style.font_style = None,
            Event::Start(Tag::Item) => text.text.push_str("• "),
            Event::TaskListMarker(done) => text.text.push_str(if done { "☑ " } else { "☐ " }),
            Event::Start(Tag::BlockQuote(_)) => text.text.push_str("│ "),
            Event::Start(Tag::CodeBlock(kind)) => {
                in_code = true;
                language = match kind {
                    CodeBlockKind::Fenced(info) => {
                        info.split_whitespace().next().unwrap_or("").to_string()
                    }
                    _ => String::new(),
                };
            }
            Event::Text(s) if in_code => code.push_str(&s),
            Event::End(TagEnd::CodeBlock) => {
                blocks.push(PreviewBlock::Code(highlight(
                    std::mem::take(&mut code),
                    &language,
                )));
                in_code = false;
            }
            Event::Start(Tag::Link { dest_url, .. }) => {
                link = Some((text.text.len(), dest_url.to_string()));
                style.color = Some(rgb(0x3983db).into());
            }
            Event::End(TagEnd::Link) => {
                if let Some((start, url)) = link.take()
                    && start < text.text.len()
                {
                    text.links.push((start..text.text.len(), url));
                }
                style.color = None;
            }
            Event::Start(Tag::Image { dest_url, .. }) => {
                flush(&mut blocks, &mut text, heading);
                blocks.push(PreviewBlock::Image(dest_url.to_string()));
                image = true;
            }
            Event::Text(s) => text.push(&s, style),
            Event::Code(s) => text.push(
                &s,
                HighlightStyle {
                    color: Some(rgb(0xc45b78).into()),
                    ..style
                },
            ),
            Event::HardBreak => text.text.push('\n'),
            Event::SoftBreak => text.text.push(' '),
            Event::Rule => blocks.push(PreviewBlock::Rule),
            Event::End(TagEnd::TableCell) => row.push(std::mem::take(&mut text)),
            Event::End(end @ (TagEnd::TableHead | TagEnd::TableRow)) => {
                blocks.push(PreviewBlock::Row(
                    std::mem::take(&mut row),
                    end == TagEnd::TableHead,
                ));
            }
            Event::End(TagEnd::Paragraph | TagEnd::Heading(_) | TagEnd::Item) => {
                flush(&mut blocks, &mut text, heading);
                heading = 0;
            }
            _ => {}
        }
    }
    blocks
}

pub(crate) fn local_image(document: &str, url: &str) -> Option<String> {
    let url = url.split(['?', '#']).next()?;
    let path = percent_encoding::percent_decode_str(url)
        .decode_utf8()
        .ok()?;
    if path.is_empty() || path.starts_with('/') || path.contains([':', '\\']) {
        return None;
    }
    let mut parts: Vec<_> = document.split('/').collect();
    parts.pop();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            name => parts.push(name),
        }
    }
    Some(parts.join("/"))
}

const IMAGE_BUDGET: usize = 64 * 1024 * 1024;
type Images = HashMap<String, Option<(Arc<Image>, usize)>>;

async fn load_images(
    path: &str,
    blocks: &[PreviewBlock],
    cache: Images,
    client: Client,
    mut remaining: usize,
) -> Images {
    let mut images = Images::new();
    for block in blocks {
        let PreviewBlock::Image(url) = block else {
            continue;
        };
        let Some(key) = local_image(path, url) else {
            continue;
        };
        if images.contains_key(&key) {
            continue;
        }
        let format = match key
            .rsplit('.')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str()
        {
            "png" => ImageFormat::Png,
            "jpg" | "jpeg" => ImageFormat::Jpeg,
            "webp" => ImageFormat::Webp,
            "gif" => ImageFormat::Gif,
            _ => continue,
        };
        // Keep rejected keys for watcher invalidation, but retry them when the source changes.
        let image = if remaining == 0 {
            None
        } else if let Some(Some(cached)) = cache.get(&key) {
            Some(cached.clone())
        } else {
            let client = client.clone();
            let name = key.clone();
            tokio::spawn(async move {
                let bytes = client.read_binary_file(&name).await.ok()?;
                let len = bytes.len();
                (len <= remaining).then(|| (Arc::new(Image::from_bytes(format, bytes)), len))
            })
            .await
            .ok()
            .flatten()
        };
        let image = image.filter(|(_, len)| *len <= remaining);
        if let Some((_, len)) = &image {
            remaining -= len;
        }
        images.insert(key, image);
    }
    images
}

#[cfg(test)]
#[path = "tests/markdown.rs"]
mod tests;

#[derive(Default)]
pub struct Preview {
    source: Option<String>,
    blocks: Vec<PreviewBlock>,
    images: Images,
    pending: Option<Task<()>>,
}

impl Preview {
    pub fn invalidate(&mut self, changes: &[String]) {
        let affected = |key: &str| {
            changes.is_empty()
                || changes
                    .iter()
                    .any(|p| key.eq_ignore_ascii_case(p) || key.starts_with(&format!("{p}/")))
        };
        if changes.is_empty()
            || self.images.keys().any(|url| affected(url))
            || self.pending.as_ref().is_some_and(|task| !task.is_ready())
        {
            self.source = None;
            self.pending = None;
            self.images.retain(|url, _| !affected(url));
        }
    }
    pub fn update<T: 'static>(
        &mut self,
        path: String,
        source: &str,
        client: Client,
        cx: &mut Context<T>,
        locate: impl Fn(&mut T) -> Option<&mut Self> + 'static,
    ) {
        if self.source.as_deref() == Some(source) {
            return;
        }
        self.source = Some(source.to_owned());
        let source = source.to_owned();
        let cache = self.images.clone();
        self.pending = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(90))
                .await;
            let parsed = tokio::task::spawn_blocking(move || parse(&source)).await;
            let Ok(blocks) = parsed else { return };
            let images = load_images(&path, &blocks, cache, client, IMAGE_BUDGET).await;
            let _ = this.update(cx, |app, cx| {
                if let Some(preview) = locate(app) {
                    preview.blocks = blocks;
                    preview.images = images;
                    cx.notify();
                }
            });
        }));
    }

    pub fn render(&self, p: Palette, path: &str) -> AnyElement {
        let mut id = 0;
        let mut span = |s: &RichText| {
            id += 1;
            s.render(id)
        };
        div()
            .id("preview")
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .border_l_1()
            .border_color(p.border)
            .p_5()
            .text_size(px(16.))
            .children(self.blocks.iter().map(|block| {
                match block {
                    PreviewBlock::Text(text, h) => div()
                        .mb_3()
                        .when(*h > 0, |v| {
                            v.text_size(px(32. - 2.5 * f32::from(*h)))
                                .font_weight(FontWeight::BOLD)
                        })
                        .child(span(text)),
                    PreviewBlock::Rule => div().border_b_1().border_color(p.border).my_3(),
                    PreviewBlock::Row(cells, header) => div()
                        .flex()
                        .when(*header, |v| v.bg(p.active).font_weight(FontWeight::BOLD))
                        .children(cells.iter().map(|cell| {
                            div()
                                .flex_1()
                                .min_w_0()
                                .p_2()
                                .border_1()
                                .border_color(p.border)
                                .child(span(cell))
                        })),
                    PreviewBlock::Code(code) => div()
                        .p_3()
                        .mb_3()
                        .bg(rgb(0x2b303b))
                        .text_color(rgb(0xc0c5ce))
                        .font_family("Consolas")
                        .text_size(px(13.))
                        .rounded_md()
                        .child(span(code)),
                    PreviewBlock::Image(url) => {
                        let fallback = format!("Image unavailable: {url}");
                        if let Some(Some((image, _))) =
                            local_image(path, url).and_then(|key| self.images.get(&key))
                        {
                            div().mb_3().child(
                                img(image.clone())
                                    .max_w_full()
                                    .max_h(px(360.))
                                    .object_fit(ObjectFit::Contain)
                                    .with_fallback(move || {
                                        div().child(fallback.clone()).into_any_element()
                                    }),
                            )
                        } else {
                            div().text_color(p.muted).child(fallback)
                        }
                    }
                }
            }))
            .into_any_element()
    }
}
