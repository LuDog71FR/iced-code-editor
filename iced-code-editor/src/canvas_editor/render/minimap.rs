//! A compact view of the same folded and wrapped rows as the main canvas.
//! Only cached token colors are read here, so jumping in a large file never
//! asks the syntax parser to traverse the document for the minimap.
use std::cell::RefCell;
use std::rc::{Rc, Weak};

use iced::widget::canvas::{self, Action, Frame, Geometry};
use iced::{Color, Event, Point, Rectangle, Size, mouse};
use unicode_width::UnicodeWidthChar;

use super::wrapping::{VisualLine, WrappingCalculator};
use crate::canvas_editor::{CodeEditor, Message, TAB_WIDTH};

pub(super) struct Minimap<'a>(pub &'a CodeEditor);

#[derive(Default)]
pub(super) struct State {
    grab: Option<f32>,
    code: canvas::Cache,
    source: RefCell<Option<Source>>,
}

// Weak identities invalidate the drawing on rewrap, edit, tab switch or
// syntax catch-up without retaining old buffers or preventing in-place edits.
struct Source {
    rows: Weak<Vec<VisualLine>>,
    last_spans: Weak<Vec<(Color, String)>>,
    ink: Color,
    background: Color,
}

struct Track {
    height: f32,
    thumb: f32,
    top: f32,
    max_scroll: f32,
}

impl Track {
    fn new(editor: &CodeEditor, height: f32) -> Self {
        let viewport = editor.viewport_height();
        let max_scroll = editor.max_vertical_scroll.get();
        let height = height.min(editor.visual_lines().len() as f32 * 3.0);
        let thumb = (height * viewport / (viewport + max_scroll).max(1.0))
            .max(14.0_f32.min(height * 0.3))
            .min(height);
        let top =
            (height - thumb) * editor.viewport_scroll() / max_scroll.max(1.0);
        Self { height, thumb, top, max_scroll }
    }

    fn offset(&self, y: f32, grab: f32) -> f32 {
        let travel = (self.height - self.thumb).max(1.0);
        ((y - grab) / travel).clamp(0.0, 1.0) * self.max_scroll
    }
}

impl canvas::Program<Message> for Minimap<'_> {
    type State = State;

    fn update(
        &self,
        state: &mut State,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<Action<Message>> {
        if matches!(event, Event::Window(iced::window::Event::Unfocused)) {
            state.grab = None;
        }
        let Event::Mouse(event) = event else { return None };
        let position = cursor.position_in(bounds);
        let offset = match event {
            mouse::Event::ButtonPressed(mouse::Button::Left) => {
                let y = position?.y;
                let track = Track::new(self.0, bounds.height);
                let grab = if (track.top..track.top + track.thumb).contains(&y)
                {
                    y - track.top
                } else {
                    track.thumb / 2.0
                };
                state.grab = Some(grab);
                track.offset(y, grab)
            }
            mouse::Event::CursorMoved { .. } if state.grab.is_some() => {
                let y = cursor.land().position()?.y - bounds.y;
                Track::new(self.0, bounds.height).offset(y, state.grab?)
            }
            mouse::Event::ButtonReleased(mouse::Button::Left)
                if state.grab.take().is_some() =>
            {
                return Some(Action::request_redraw().and_capture());
            }
            mouse::Event::WheelScrolled { delta } if position.is_some() => {
                let pixels = match delta {
                    mouse::ScrollDelta::Lines { y, .. } => {
                        y * self.0.line_height * 3.0
                    }
                    mouse::ScrollDelta::Pixels { y, .. } => *y,
                };
                self.0.viewport_scroll() - pixels
            }
            _ => return None,
        };
        Some(Action::publish(Message::MinimapScroll(offset)).and_capture())
    }

    fn mouse_interaction(
        &self,
        state: &State,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if state.grab.is_some() {
            mouse::Interaction::Grabbing
        } else if cursor.is_over(bounds) {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::None
        }
    }

    fn draw(
        &self,
        state: &State,
        renderer: &iced::Renderer,
        _: &iced::Theme,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let editor = self.0;
        let rows = editor.visual_lines();
        let track = Track::new(editor, bounds.height);
        let ink = editor.style.text_color;
        let highlights = editor.highlight_cache.borrow();
        let cache =
            highlights.as_ref().filter(|c| c.syntax() == editor.syntax());
        let source = Source {
            rows: Rc::downgrade(&rows),
            last_spans: cache
                .and_then(|c| c.spans(c.valid_len().checked_sub(1)?))
                .map_or_else(Weak::new, |spans| Rc::downgrade(&spans)),
            ink,
            background: editor.style.background,
        };
        if state.source.borrow().as_ref().is_none_or(|old| {
            !old.rows.ptr_eq(&source.rows)
                || !old.last_spans.ptr_eq(&source.last_spans)
                || old.ink != ink
                || old.background != source.background
        }) {
            state.code.clear();
            state.source.replace(Some(source));
        }

        let code = state.code.draw(renderer, bounds.size(), |frame| {
            frame.fill_rectangle(
                Point::ORIGIN,
                bounds.size(),
                editor.style.background,
            );
            frame.fill_rectangle(
                Point::ORIGIN,
                Size::new(1.0, bounds.height),
                ink.scale_alpha(0.09),
            );
            // Sample at most one visual row per screen pixel on large files.
            let count = rows.len().min(track.height.ceil() as usize);
            if count == 0 {
                return;
            }
            let pitch = track.height / count as f32;
            let mut samples = (0..count)
                .map(|index| {
                    let row = &rows[(index as u64 * rows.len() as u64
                        / count as u64)
                        as usize];
                    (row, index as f32 * pitch)
                })
                .peekable();
            while let Some(&(first, _)) = samples.peek() {
                let line = first.logical_line;
                let spans = cache.and_then(|c| c.spans(line));
                let colored = spans.iter().flat_map(|spans| {
                    spans.iter().map(|(c, t)| (*c, t.as_str()))
                });
                let plain =
                    spans.is_none().then(|| (ink, editor.buffer.line(line)));
                // Carry the iterator across wrapped segments. Restarting at
                // column zero for each one is quadratic on a long line.
                let mut chars = colored
                    .chain(plain)
                    .flat_map(|(color, text)| {
                        text.chars().map(move |ch| (color, ch))
                    })
                    .enumerate()
                    .peekable();
                while let Some((row, y)) =
                    samples.next_if(|(row, _)| row.logical_line == line)
                {
                    while chars
                        .next_if(|(col, _)| *col < row.start_col)
                        .is_some()
                    {}
                    let segment = std::iter::from_fn(|| {
                        chars
                            .next_if(|(col, _)| *col < row.end_col)
                            .map(|(_, ch)| ch)
                    });
                    draw_row(frame, segment, y, (pitch * 0.62).max(0.8));
                }
            }
        });

        let mut overlay = Frame::new(renderer, bounds.size());
        let alpha = if state.grab.is_some() {
            0.24
        } else if cursor.is_over(bounds) {
            0.18
        } else {
            0.10
        };
        overlay.fill_rectangle(
            Point::new(0.0, track.top),
            Size::new(bounds.width, track.thumb),
            ink.scale_alpha(alpha),
        );
        let (line, col) = editor.cursor_position();
        if let Some(row) =
            WrappingCalculator::logical_to_visual(&rows, line, col)
        {
            let y = track.height * row as f32 / rows.len() as f32;
            overlay.fill_rectangle(
                Point::new(0.0, y),
                Size::new(bounds.width, 1.0),
                ink.scale_alpha(0.48),
            );
        }
        vec![code, overlay.into_geometry()]
    }
}

/// Group adjacent glyphs into tiny colored strokes, preserving indentation.
fn draw_row(
    frame: &mut Frame,
    chars: impl Iterator<Item = (Color, char)>,
    y: f32,
    height: f32,
) {
    let unit = ((frame.width() - 8.0) / 90.0).clamp(0.65, 1.25);
    let limit = frame.width() - 3.0;
    let mut x = 5.0;
    let mut start = x;
    let mut color = Color::TRANSPARENT;
    let mut stroke = |start: f32, end: f32, color: Color| {
        if end > start {
            frame.fill_rectangle(
                Point::new(start, y),
                Size::new(end - start, height),
                color.scale_alpha(0.82),
            );
        }
    };
    for (ink, ch) in chars {
        if x >= limit {
            break;
        }
        if ink != color || ch.is_whitespace() {
            stroke(start, x, color);
            start = x;
            color = ink;
        }
        let cells =
            if ch == '\t' { TAB_WIDTH } else { ch.width().unwrap_or(1) };
        x = (x + cells as f32 * unit).min(limit);
        if ch.is_whitespace() {
            start = x;
        }
    }
    stroke(start, x, color);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumb_tracks_visual_rows_and_clamps_drag_outside_editor() {
        let mut editor = CodeEditor::new(&"abc\n".repeat(5000), "txt")
            .with_minimap_enabled(true)
            .with_viewport_height(300.);
        let max =
            editor.visual_lines().len() as f32 * editor.line_height - 300.;
        editor.max_vertical_scroll.set(max);
        editor.viewport_scroll = max * 0.5;
        let track = Track::new(&editor, 300.);
        assert!(track.thumb >= 14.);
        let grab = track.thumb * 0.25;
        assert!(
            (track.offset(track.top + grab, grab) - editor.viewport_scroll())
                .abs()
                < 0.1
        );
        assert!(track.offset(-10., grab).abs() < 0.1);
        assert!((track.offset(400., grab) - max).abs() < 0.1);
    }

    #[test]
    fn minimap_follows_wrapping_and_folding() {
        let mut editor =
            CodeEditor::new("header\n    abcdefghijklmnop\nend", "txt")
                .with_minimap_enabled(true);
        editor.max_vertical_scroll.set(0.);
        editor.set_wrap_enabled(true);
        editor.set_wrap_column(Some(8));
        let wrapped = Track::new(&editor, 300.);
        editor.set_wrap_enabled(false);
        let full = Track::new(&editor, 300.);
        assert!(wrapped.height > full.height);
        let _ = editor.update(&Message::ToggleFold(0));
        let folded = Track::new(&editor, 300.);
        assert!(folded.height < full.height);
        assert!(folded.offset(100., 0.).abs() < f32::EPSILON);
    }
}
