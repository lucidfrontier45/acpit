// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! Markdown preview model: parsing to a framework-neutral block tree, code highlighting,
//! and the image cache with its byte budget.
//!
//! Selective port of Markion v0.8.3's preview blocks, Markdown options and code_line_text
//! span projection. See assets/LICENSE.markion.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::{Arc, LazyLock};

use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use syntect::{easy::HighlightLines, highlighting::ThemeSet, parsing::SyntaxSet};

use crate::model::document::affected;
use crate::workspace::Client;

const LINK_COLOR: u32 = 0x3983db;
const CODE_COLOR: u32 = 0xc45b78;
pub(crate) const IMAGE_BUDGET: usize = 64 * 1024 * 1024;

/// Inline style of a byte range of text. `link` marks ranges that open a URL.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct SpanStyle {
    pub bold: bool,
    pub italic: bool,
    /// 0xRRGGBB.
    pub color: Option<u32>,
    pub link: Option<String>,
}

/// Text plus styled byte ranges covering it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct RichText {
    pub text: String,
    pub spans: Vec<(Range<usize>, SpanStyle)>,
}

impl RichText {
    fn push(&mut self, text: &str, style: SpanStyle) {
        let start = self.text.len();
        self.text.push_str(text);
        self.spans.push((start..self.text.len(), style));
    }

    fn push_plain(&mut self, text: &str) {
        let start = self.text.len();
        self.text.push_str(text);
        self.spans
            .push((start..self.text.len(), SpanStyle::default()));
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Clickable (range, url) pairs, one per span carrying a link.
    pub(crate) fn links(&self) -> Vec<(Range<usize>, String)> {
        self.spans
            .iter()
            .filter_map(|(range, style)| style.link.clone().map(|url| (range.clone(), url)))
            .collect()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Block {
    /// Paragraph, heading (level 1-6) or list item text.
    Text(RichText, u8),
    /// Table row; the flag marks the header row.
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
                rich.push(
                    span,
                    SpanStyle {
                        color: Some(u32::from_be_bytes([0, c.r, c.g, c.b])),
                        ..Default::default()
                    },
                );
            }
        } else {
            rich.push_plain(line);
        }
    }
    rich
}

pub(crate) fn parse(source: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut text = RichText::default();
    let mut heading = 0;
    let mut style = SpanStyle::default();
    let mut row = Vec::new();
    let mut code = String::new();
    let mut language = String::new();
    let mut in_code = false;
    let mut image = false;
    let flush = |blocks: &mut Vec<_>, text: &mut RichText, heading| {
        if !text.is_empty() {
            blocks.push(Block::Text(std::mem::take(text), heading));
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
            Event::Start(Tag::Strong) => style.bold = true,
            Event::End(TagEnd::Strong) => style.bold = false,
            Event::Start(Tag::Emphasis) => style.italic = true,
            Event::End(TagEnd::Emphasis) => style.italic = false,
            Event::Start(Tag::Item) => text.push_plain("• "),
            Event::TaskListMarker(done) => text.push_plain(if done { "☑ " } else { "☐ " }),
            Event::Start(Tag::BlockQuote(_)) => text.push_plain("│ "),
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
                blocks.push(Block::Code(highlight(std::mem::take(&mut code), &language)));
                in_code = false;
            }
            Event::Start(Tag::Link { dest_url, .. }) => {
                style.color = Some(LINK_COLOR);
                style.link = Some(dest_url.to_string());
            }
            Event::End(TagEnd::Link) => {
                style.color = None;
                style.link = None;
            }
            Event::Start(Tag::Image { dest_url, .. }) => {
                flush(&mut blocks, &mut text, heading);
                blocks.push(Block::Image(dest_url.to_string()));
                image = true;
            }
            Event::Text(s) => text.push(&s, style.clone()),
            Event::Code(s) => text.push(
                &s,
                SpanStyle {
                    color: Some(CODE_COLOR),
                    ..style.clone()
                },
            ),
            Event::HardBreak => text.push_plain("\n"),
            Event::SoftBreak => text.push_plain(" "),
            Event::Rule => blocks.push(Block::Rule),
            Event::End(TagEnd::TableCell) => row.push(std::mem::take(&mut text)),
            Event::End(end @ (TagEnd::TableHead | TagEnd::TableRow)) => {
                blocks.push(Block::Row(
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

/// Resolves a relative image URL against the document path, never leaving the workspace.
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ImageFormat {
    Png,
    Jpeg,
    Webp,
    Gif,
}

impl ImageFormat {
    /// Format for a workspace-relative key, by extension.
    pub(crate) fn for_key(key: &str) -> Option<Self> {
        match key
            .rsplit('.')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str()
        {
            "png" => Some(Self::Png),
            "jpg" | "jpeg" => Some(Self::Jpeg),
            "webp" => Some(Self::Webp),
            "gif" => Some(Self::Gif),
            _ => None,
        }
    }
}

/// Decoded-image bytes per workspace key. `None` keeps a key that was rejected by the
/// budget or by the format so watcher invalidation still sees it.
pub(crate) type ImageCache = HashMap<String, Option<(Arc<Vec<u8>>, usize)>>;

/// Distinct (key, format) pairs the blocks reference and the workspace can serve.
pub(crate) fn image_requests(path: &str, blocks: &[Block]) -> Vec<(String, ImageFormat)> {
    let mut requests = Vec::new();
    for block in blocks {
        let Block::Image(url) = block else {
            continue;
        };
        let Some(key) = local_image(path, url) else {
            continue;
        };
        if requests
            .iter()
            .any(|(known, _): &(String, ImageFormat)| known == &key)
        {
            continue;
        }
        if let Some(format) = ImageFormat::for_key(&key) {
            requests.push((key, format));
        }
    }
    requests
}

/// Loads the images the blocks reference through the workspace client, sharing one byte
/// budget and reusing cached bytes. Unknown formats stay absent; over-budget keys are kept
/// as `None` so they are not fetched again until the source changes.
pub(crate) async fn load_images(
    path: &str,
    blocks: &[Block],
    cache: ImageCache,
    client: Client,
    mut remaining: usize,
) -> ImageCache {
    let mut images = ImageCache::new();
    for (key, _) in image_requests(path, blocks) {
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
                (len <= remaining).then(|| (Arc::new(bytes), len))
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

/// Applies a watcher notification to the cache. Returns true when the preview must be
/// re-parsed: a full reload, or a change that touches a cached image key.
pub(crate) fn invalidate(cache: &mut ImageCache, changes: &[String]) -> bool {
    let reload = changes.is_empty() || cache.keys().any(|key| affected(changes, key));
    if reload {
        cache.retain(|key, _| !affected(changes, key));
    }
    reload
}

/// Drops the images of a finished job that a change touched while it was running. Returns
/// true when anything was dropped, so the caller re-parses to load the current bytes.
pub(crate) fn retain_unaffected(images: &mut ImageCache, changes: &[String]) -> bool {
    let before = images.len();
    images.retain(|key, _| !affected(changes, key));
    images.len() != before
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(text: &str) -> RichText {
        let mut rich = RichText::default();
        rich.push_plain(text);
        rich
    }

    #[test]
    fn headings_emphasis_links_and_inline_code_keep_their_spans() {
        let blocks = parse(
            "# Title\n\nSome **bold** and *it* with \x60code\x60 and [site](https://a.b).\nnext line.\n\n---",
        );
        assert_eq!(blocks[0], Block::Text(plain("Title"), 1));
        let Block::Text(paragraph, 0) = &blocks[1] else {
            panic!("{:?}", blocks);
        };
        assert_eq!(
            paragraph.text,
            "Some bold and it with code and site. next line."
        );
        let style = |extra: fn(SpanStyle) -> SpanStyle| extra(SpanStyle::default());
        assert!(
            paragraph
                .spans
                .contains(&(5..9, style(|s| SpanStyle { bold: true, ..s })))
        );
        assert!(
            paragraph
                .spans
                .contains(&(14..16, style(|s| SpanStyle { italic: true, ..s })))
        );
        assert!(paragraph.spans.contains(&(
            22..26,
            style(|s| SpanStyle {
                color: Some(CODE_COLOR),
                ..s
            })
        )));
        let link = SpanStyle {
            color: Some(LINK_COLOR),
            link: Some("https://a.b".into()),
            ..Default::default()
        };
        assert!(paragraph.spans.contains(&(31..35, link)));
        assert_eq!(paragraph.links(), vec![(31..35, "https://a.b".into())]);
        assert_eq!(blocks[2], Block::Rule);
    }

    #[test]
    fn lists_quotes_tables_and_code_blocks_are_blocks() {
        let source = "- one\n- [x] done\n\n> quoted\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n\x60\x60\x60rust\nfn main() {}\n\x60\x60\x60\n\n![alt](img/pic.png)";
        let blocks = parse(source);
        let item = |index: usize| match &blocks[index] {
            Block::Text(text, level) => (text.text.as_str(), *level),
            other => panic!("{other:?}"),
        };
        assert_eq!(item(0), ("• one", 0));
        assert_eq!(item(1), ("• ☑ done", 0));
        assert_eq!(item(2), ("│ quoted", 0));
        let cells = |index: usize| match &blocks[index] {
            Block::Row(cells, header) => (
                cells.iter().map(|c| c.text.as_str()).collect::<Vec<_>>(),
                *header,
            ),
            other => panic!("{other:?}"),
        };
        assert_eq!(cells(3), (vec!["a", "b"], true));
        assert_eq!(cells(4), (vec!["1", "2"], false));
        let Block::Code(code) = &blocks[5] else {
            panic!("{:?}", blocks);
        };
        assert_eq!(code.text, "fn main() {}\n");
        assert!(
            code.spans.iter().any(|(_, s)| s.color.is_some()),
            "rust is highlighted"
        );
        assert_eq!(blocks[6], Block::Image("img/pic.png".into()));
    }

    #[test]
    fn plain_code_and_empty_input() {
        assert!(parse("").is_empty());
        let blocks = parse("\x60\x60\x60\nraw <b>\n\x60\x60\x60");
        let Block::Code(code) = &blocks[0] else {
            panic!("{:?}", blocks);
        };
        assert_eq!(code.text, "raw <b>\n");
    }

    #[test]
    fn image_requests_are_unique_and_format_checked() {
        let blocks = parse(
            "![](a.png?v=1) ![](./a.png#v) ![](b.txt) ![](https://x/y.png) ![](/abs.png) ![](c.JPG)",
        );
        assert_eq!(
            image_requests("x.md", &blocks),
            vec![
                ("a.png".into(), ImageFormat::Png),
                ("c.JPG".into(), ImageFormat::Jpeg)
            ]
        );
        assert_eq!(ImageFormat::for_key("d.webp"), Some(ImageFormat::Webp));
        assert_eq!(ImageFormat::for_key("d.gif"), Some(ImageFormat::Gif));
    }

    #[test]
    fn invalidation_drops_affected_images_and_asks_for_a_reload() {
        let mut cache = ImageCache::new();
        cache.insert("photos/a.png".into(), Some((Arc::new(vec![1]), 1)));
        cache.insert("b.png".into(), None);
        assert!(invalidate(&mut cache, &[]), "full reload");
        assert!(cache.is_empty());
        cache.insert("photos/a.png".into(), None);
        assert!(invalidate(&mut cache, &["photos".into()]));
        assert!(!cache.contains_key("photos/a.png"));
        cache.insert("b.png".into(), None);
        assert!(
            !invalidate(&mut cache, &["other.md".into()]),
            "unrelated change keeps images"
        );
        assert_eq!(cache.len(), 1);
    }

    #[test]
    fn a_finished_job_keeps_images_no_change_touched() {
        let mut images = ImageCache::new();
        images.insert("photos/a.png".into(), Some((Arc::new(vec![1]), 1)));
        images.insert("b.png".into(), None);
        assert!(
            !retain_unaffected(&mut images, &["other.md".into()]),
            "unrelated changes keep every image"
        );
        assert_eq!(images.len(), 2);
        assert!(retain_unaffected(&mut images, &["photos".into()]));
        assert_eq!(
            images.keys().collect::<Vec<_>>(),
            ["b.png"],
            "the touched image is dropped for a re-parse"
        );
        assert!(retain_unaffected(&mut images, &[]), "full reload");
        assert!(images.is_empty());
    }
}
