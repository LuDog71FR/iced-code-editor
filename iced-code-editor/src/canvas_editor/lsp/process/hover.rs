//! A single read-only selection buffer across Markdown blocks. Keep byte
//! ranges alongside the displayed text so copying never includes fences.
use iced::advanced::text::{Highlighter, highlighter::Format};
use iced::widget::{
    markdown::{self, Item},
    text_editor,
};
use iced::{Font, Theme};
use std::{ops::Range, sync::Arc};

type Run = (Range<usize>, Format<Font>);
type Lines = Arc<Vec<Vec<Run>>>;

#[derive(Default)]
pub(super) struct Hover {
    pub content: text_editor::Content,
    pub lines: Lines,
    pub plain: String,
    pub copied_at: Option<iced::time::Instant>,
    pub menu_hovered: bool,
}

impl Hover {
    pub fn new(items: &[Item], source: &str) -> Self {
        let mut builder = Builder::default();
        // Iced keeps table cells private. Preserve the complete source in
        // this case instead of omitting rows from the selectable text.
        if !builder.blocks(items) || builder.text.is_empty() {
            builder = Builder::default();
            builder.push(source.trim(), Format::default());
        }
        Self {
            content: text_editor::Content::with_text(&builder.text),
            lines: Arc::new(builder.lines),
            plain: builder.text,
            copied_at: None,
            menu_hovered: false,
        }
    }
}

#[derive(Default)]
struct Builder {
    text: String,
    lines: Vec<Vec<Run>>,
    column: usize,
}

impl Builder {
    fn push(&mut self, value: &str, format: Format<Font>) {
        for (i, part) in value.split('\n').enumerate() {
            if i > 0 {
                self.text.push('\n');
                self.column = 0;
            }
            if i > 0 || self.lines.is_empty() {
                self.lines.push(Vec::new());
            }
            if !part.is_empty() {
                let end = self.column + part.len();
                if let Some(line) = self.lines.last_mut() {
                    line.push((self.column..end, format));
                }
                self.column = end;
                self.text.push_str(part);
            }
        }
    }

    fn spans(&mut self, text: &markdown::Text, code: bool) {
        let style = markdown::Style::from(Theme::Dark);
        for span in text.spans(style).iter() {
            let mut font = span.font.unwrap_or_default();
            if code {
                font.family = iced::font::Family::Monospace;
            }
            let color = if code {
                span.color
            } else if span.link.is_some() || span.highlight.is_some() {
                Some(style.link_color)
            } else {
                None
            };
            self.push(&span.text, Format { color, font: Some(font) });
        }
    }

    fn blocks(&mut self, items: &[Item]) -> bool {
        for (i, item) in items.iter().enumerate() {
            if i > 0 {
                self.push("\n", Format::default());
            }
            match item {
                Item::Paragraph(t)
                | Item::Heading(_, t)
                | Item::Image { alt: t, .. } => self.spans(t, false),
                Item::CodeBlock { lines, code, .. } => {
                    if lines.is_empty() {
                        self.push(
                            code.trim_end_matches('\n'),
                            Format { font: Some(Font::MONOSPACE), color: None },
                        );
                    }
                    for (n, line) in lines.iter().enumerate() {
                        if n > 0 {
                            self.push("\n", Format::default());
                        }
                        self.spans(line, true);
                    }
                }
                Item::List { start, bullets } => {
                    for (n, bullet) in bullets.iter().enumerate() {
                        if n > 0 {
                            self.push("\n", Format::default());
                        }
                        let (items, prefix) = match bullet {
                            markdown::Bullet::Point { items } => (
                                items,
                                start.map_or_else(
                                    || "• ".to_owned(),
                                    |s| format!("{}. ", s + n as u64),
                                ),
                            ),
                            markdown::Bullet::Task { items, done } => (
                                items,
                                if *done { "[x] " } else { "[ ] " }.to_owned(),
                            ),
                        };
                        self.push(&prefix, Format::default());
                        if !self.blocks(items) {
                            return false;
                        }
                    }
                }
                Item::Quote(items) => {
                    if !self.blocks(items) {
                        return false;
                    }
                }
                Item::Rule => {}
                Item::Table { .. } => return false,
            }
        }
        true
    }
}

pub(super) struct Highlights {
    lines: Lines,
    index: usize,
}

impl Highlighter for Highlights {
    type Settings = Lines;
    type Highlight = Format<Font>;
    type Iterator<'a> = std::iter::Cloned<std::slice::Iter<'a, Run>>;

    fn new(lines: &Lines) -> Self {
        Self { lines: lines.clone(), index: 0 }
    }
    fn update(&mut self, lines: &Lines) {
        *self = Self::new(lines);
    }
    fn current_line(&self) -> usize {
        self.index
    }
    fn change_line(&mut self, line: usize) {
        self.index = line;
    }
    fn highlight_line(&mut self, _: &str) -> Self::Iterator<'_> {
        let runs = self.lines.get(self.index);
        self.index += 1;
        runs.map_or(&[][..], Vec::as_slice).iter().cloned()
    }
}

pub(super) fn format(run: &Format<Font>, theme: &Theme) -> Format<Font> {
    let mut result = *run;
    result.color = run.color.map(|color| {
        if color == Theme::Dark.palette().primary {
            super::overlay::accent(theme)
        } else if !theme.extended_palette().is_dark {
            // Markdown's code highlighter emits a dark-theme palette.
            iced::Color::from_rgb(
                color.r * 0.56,
                color.g * 0.56,
                color.b * 0.56,
            )
        } else {
            color
        }
    });
    result
}
