use std::hash::{DefaultHasher, Hash, Hasher};
use std::iter::Peekable;
use std::path::Path;

use eframe::egui::{
    self, Align, Checkbox, FontFamily, FontId, Frame, Grid, Hyperlink, Image, Label, Layout,
    RichText, Stroke, TextFormat, TextStyle, text::LayoutJob,
};
use pulldown_cmark::{Alignment, CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

use crate::editor::grammar::{Grammar, STYLES};
use crate::editor::syntax::{self, Span};
use crate::render::fonts::SF_ITALIC;
use crate::render::theme::{self, BORDER, CARD, CODE, STATUS_COLOR, TEXT};

const BOLD: f32 = 700.0;
const HEADING_SCALES: [f32; 6] = [2.0, 1.5, 1.25, 1.1, 1.0, 0.9];

#[derive(Debug, PartialEq)]
enum Block {
    Paragraph(Vec<Inline>),
    Heading(usize, Vec<Inline>),
    Code(String, Vec<Span>),
    Quote(Vec<Block>),
    List(Option<u64>, Vec<Vec<Block>>),
    Table(Vec<Alignment>, Vec<Vec<Vec<Inline>>>),
    Rule,
}

#[derive(Debug, PartialEq)]
enum Inline {
    Text(String, Style),
    Image {
        url: String,
        alt: String,
        link: Option<String>,
    },
    Check(bool),
    Break,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Style {
    bold: bool,
    italic: bool,
    strike: bool,
    code: bool,
    link: Option<String>,
}

/// Parses again only when the text changes, so code blocks aren't highlighted every frame.
#[derive(Default)]
pub struct Preview {
    hash: u64,
    blocks: Vec<Block>,
}

impl Preview {
    /// Relative image paths resolve against `dir`, the folder of the markdown file.
    pub fn show(&mut self, ui: &mut egui::Ui, text: &str, dir: &Path) {
        let mut hasher = DefaultHasher::new();
        text.hash(&mut hasher);
        let hash = hasher.finish();
        if hash != self.hash || self.blocks.is_empty() {
            self.hash = hash;
            self.blocks = parse(text);
        }

        let body = ui.style().text_styles[&TextStyle::Body].size;
        ui.spacing_mut().item_spacing.y = body * 0.6;
        draw_blocks(ui, &self.blocks, dir, body);
    }
}

fn parse(text: &str) -> Vec<Block> {
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS;
    blocks(&mut Parser::new_ext(text, options).peekable())
}

type Events<'a> = Peekable<Parser<'a>>;

/// Reads blocks up to the end of the enclosing tag, which it consumes.
fn blocks(events: &mut Events) -> Vec<Block> {
    let mut found = Vec::new();
    loop {
        if events.peek().is_some_and(is_inline) {
            found.push(Block::Paragraph(inlines(events)));
            continue;
        }
        let Some(event) = events.next() else {
            return found;
        };
        match event {
            Event::End(_) => return found,
            Event::Rule => found.push(Block::Rule),
            Event::Start(Tag::Paragraph) => {
                found.push(Block::Paragraph(inlines(events)));
                events.next();
            }
            Event::Start(Tag::Heading { level, .. }) => {
                found.push(Block::Heading(level as usize, inlines(events)));
                events.next();
            }
            Event::Start(Tag::CodeBlock(kind)) => {
                let lang = match kind {
                    CodeBlockKind::Fenced(info) => info.to_string(),
                    CodeBlockKind::Indented => String::new(),
                };
                found.push(code(&lang, raw(events)));
            }
            Event::Start(Tag::MetadataBlock(_)) => found.push(code("yaml", raw(events))),
            Event::Start(Tag::HtmlBlock) => found.push(code("html", raw(events))),
            Event::Start(Tag::BlockQuote(_)) => found.push(Block::Quote(blocks(events))),
            Event::Start(Tag::List(start)) => found.push(Block::List(start, items(events))),
            Event::Start(Tag::Table(alignments)) => {
                found.push(Block::Table(alignments, rows(events)));
            }
            Event::Start(_) => found.extend(blocks(events)),
            _ => {}
        }
    }
}

fn is_inline(event: &Event) -> bool {
    match event {
        Event::Start(tag) => matches!(
            tag,
            Tag::Emphasis | Tag::Strong | Tag::Strikethrough | Tag::Link { .. } | Tag::Image { .. }
        ),
        Event::End(_) | Event::Rule => false,
        _ => true,
    }
}

/// Reads inline content and leaves the event that ends it unread.
fn inlines(events: &mut Events) -> Vec<Inline> {
    let mut found = Vec::new();
    let mut style = Style::default();
    let (mut bold, mut italic, mut strike) = (0, 0, 0);
    while let Some(event) = events.next_if(|event| is_inline(event) || is_inline_end(event)) {
        match event {
            Event::Start(Tag::Strong) => bold += 1,
            Event::End(TagEnd::Strong) => bold -= 1,
            Event::Start(Tag::Emphasis) => italic += 1,
            Event::End(TagEnd::Emphasis) => italic -= 1,
            Event::Start(Tag::Strikethrough) => strike += 1,
            Event::End(TagEnd::Strikethrough) => strike -= 1,
            Event::Start(Tag::Link { dest_url, .. }) => style.link = Some(dest_url.to_string()),
            Event::End(TagEnd::Link) => style.link = None,
            Event::Start(Tag::Image { dest_url, .. }) => found.push(Inline::Image {
                url: dest_url.to_string(),
                alt: raw(events),
                link: style.link.clone(),
            }),
            Event::Text(text) => found.push(Inline::Text(text.to_string(), style.clone())),
            Event::Code(text) => found.push(Inline::Text(
                text.to_string(),
                Style {
                    code: true,
                    ..style.clone()
                },
            )),
            Event::FootnoteReference(label) => {
                found.push(Inline::Text(format!("[{label}]"), style.clone()));
            }
            Event::SoftBreak => found.push(Inline::Text(" ".to_owned(), style.clone())),
            Event::HardBreak => found.push(Inline::Break),
            Event::InlineHtml(html) if html.trim_start_matches('<').starts_with("br") => {
                found.push(Inline::Break);
            }
            Event::TaskListMarker(checked) => found.push(Inline::Check(checked)),
            _ => {}
        }
        style.bold = bold > 0;
        style.italic = italic > 0;
        style.strike = strike > 0;
    }
    found
}

fn is_inline_end(event: &Event) -> bool {
    matches!(
        event,
        Event::End(
            TagEnd::Emphasis
                | TagEnd::Strong
                | TagEnd::Strikethrough
                | TagEnd::Link
                | TagEnd::Image
        )
    )
}

/// The text up to the end of the enclosing tag, which it consumes.
fn raw(events: &mut Events) -> String {
    let mut text = String::new();
    let mut depth = 0;
    for event in events.by_ref() {
        match event {
            Event::Start(_) => depth += 1,
            Event::End(_) if depth == 0 => break,
            Event::End(_) => depth -= 1,
            Event::Text(part) | Event::Code(part) | Event::Html(part) => text.push_str(&part),
            _ => {}
        }
    }
    text
}

fn code(info: &str, text: String) -> Block {
    let lang = info.split([',', ' ', '{']).next().unwrap_or_default();
    let text = text.strip_suffix('\n').unwrap_or(&text).to_owned();
    let spans =
        Grammar::named(lang).map_or_else(Vec::new, |grammar| syntax::highlight(grammar, &text));
    Block::Code(text, spans)
}

fn items(events: &mut Events) -> Vec<Vec<Block>> {
    let mut found = Vec::new();
    while let Some(event) = events.next() {
        match event {
            Event::Start(Tag::Item) => found.push(blocks(events)),
            Event::End(_) => break,
            _ => {}
        }
    }
    found
}

fn rows(events: &mut Events) -> Vec<Vec<Vec<Inline>>> {
    let mut found = Vec::new();
    while let Some(event) = events.next() {
        match event {
            Event::Start(Tag::TableHead | Tag::TableRow) => found.push(cells(events)),
            Event::End(_) => break,
            _ => {}
        }
    }
    found
}

fn cells(events: &mut Events) -> Vec<Vec<Inline>> {
    let mut found = Vec::new();
    while let Some(event) = events.next() {
        match event {
            Event::Start(Tag::TableCell) => {
                found.push(inlines(events));
                events.next();
            }
            Event::End(_) => break,
            _ => {}
        }
    }
    found
}

fn draw_blocks(ui: &mut egui::Ui, blocks: &[Block], dir: &Path, body: f32) {
    for block in blocks {
        draw_block(ui, block, dir, body);
    }
}

fn draw_block(ui: &mut egui::Ui, block: &Block, dir: &Path, body: f32) {
    match block {
        Block::Paragraph(inlines) => draw_inlines(ui, inlines, dir, body, false),
        Block::Heading(level, inlines) => {
            let size = body * HEADING_SCALES[level.saturating_sub(1).min(5)];
            ui.add_space(body * 0.4);
            draw_inlines(ui, inlines, dir, size, true);
            if *level <= 2 {
                ui.separator();
            }
        }
        Block::Code(text, spans) => {
            Frame::NONE
                .fill(CARD)
                .stroke(Stroke::new(1.0, BORDER))
                .corner_radius(6)
                .inner_margin(10)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let mut job = highlighted(text, spans, FontId::monospace(body * 0.95));
                    job.wrap.max_width = ui.available_width();
                    ui.add(Label::new(job).wrap());
                });
        }
        Block::Quote(blocks) => {
            let response = Frame::NONE
                .inner_margin(egui::Margin {
                    left: 14,
                    ..Default::default()
                })
                .show(ui, |ui| {
                    ui.visuals_mut().override_text_color = Some(STATUS_COLOR);
                    draw_blocks(ui, blocks, dir, body);
                })
                .response;
            let rect = response.rect;
            ui.painter()
                .vline(rect.left() + 2.0, rect.y_range(), Stroke::new(3.0, BORDER));
        }
        Block::List(start, items) => {
            for (index, item) in items.iter().enumerate() {
                let marker = match start {
                    Some(first) => format!("{}.", first + index as u64),
                    None if starts_with_check(item) => String::new(),
                    None => "•".to_owned(),
                };
                ui.horizontal_top(|ui| {
                    let width = body * 1.6;
                    ui.allocate_ui_with_layout(
                        egui::vec2(width, body),
                        Layout::right_to_left(Align::Min),
                        |ui| {
                            ui.set_min_width(width);
                            ui.label(RichText::new(marker).size(body));
                        },
                    );
                    ui.vertical(|ui| draw_blocks(ui, item, dir, body));
                });
            }
        }
        Block::Table(alignments, rows) => {
            Grid::new(ui.next_auto_id())
                .striped(true)
                .spacing([body, body * 0.5])
                .show(ui, |ui| {
                    for (row, cells) in rows.iter().enumerate() {
                        for (column, cell) in cells.iter().enumerate() {
                            let align = match alignments.get(column) {
                                Some(Alignment::Center) => Align::Center,
                                Some(Alignment::Right) => Align::Max,
                                _ => Align::Min,
                            };
                            ui.with_layout(Layout::top_down(align), |ui| {
                                draw_inlines(ui, cell, dir, body, row == 0);
                            });
                        }
                        ui.end_row();
                    }
                });
        }
        Block::Rule => {
            ui.separator();
        }
    }
}

fn starts_with_check(item: &[Block]) -> bool {
    matches!(item.first(), Some(Block::Paragraph(inlines)) if matches!(inlines.first(), Some(Inline::Check(_))))
}

/// Draws a run of text that wraps as one paragraph, with `strong` making every part of it bold.
fn draw_inlines(ui: &mut egui::Ui, inlines: &[Inline], dir: &Path, size: f32, strong: bool) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        for inline in inlines {
            match inline {
                Inline::Text(text, style) => {
                    let text = rich(text, style, size, strong);
                    match &style.link {
                        Some(url) => ui.add(Hyperlink::from_label_and_url(text, url)),
                        None => ui.label(text),
                    };
                }
                Inline::Image { url, alt, link } => {
                    let image = Image::new(image_uri(url, dir))
                        .fit_to_original_size(1.0)
                        .max_width(ui.available_width())
                        .sense(egui::Sense::click());
                    let response = ui.add(image).on_hover_text(alt);
                    if let Some(link) = link
                        && response.clicked()
                    {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(link));
                    }
                }
                Inline::Check(checked) => {
                    let mut checked = *checked;
                    ui.add_enabled(false, Checkbox::without_text(&mut checked));
                    ui.add_space(size * 0.3);
                }
                Inline::Break => ui.end_row(),
            }
        }
    });
}

fn rich(text: &str, style: &Style, size: f32, strong: bool) -> RichText {
    let mut rich = RichText::new(text).size(size);
    if style.code {
        rich = rich.code().size(size * 0.9);
    } else if style.italic {
        rich = rich.family(FontFamily::Name(SF_ITALIC.into()));
    }
    if style.bold || strong {
        rich = rich.variation("wght", BOLD).color(TEXT);
    }
    if style.strike {
        rich = rich.strikethrough();
    }
    rich
}

/// Web and file URLs pass through; any other path is taken relative to the markdown file.
fn image_uri(url: &str, dir: &Path) -> String {
    if url.contains("://") {
        url.to_owned()
    } else {
        format!("file://{}", dir.join(url).display())
    }
}

fn highlighted(text: &str, spans: &[Span], font: FontId) -> LayoutJob {
    let mut job = LayoutJob::default();
    let format = |color| TextFormat::simple(font.clone(), color);
    let mut at = 0;
    for span in spans {
        if span.range.start < at {
            continue;
        }
        job.append(&text[at..span.range.start], 0.0, format(CODE));
        let color = theme::syntax(STYLES[span.style as usize]);
        job.append(&text[span.range.clone()], 0.0, format(color));
        at = span.range.end;
    }
    job.append(&text[at..], 0.0, format(CODE));
    job
}
