//! Gutter rendering: line numbers, wrap indicators, and fold chevrons for
//! [`CodeEditor`].

use iced::Point;
use iced::widget::canvas;

use super::text::RenderContext;
use super::wrapping::VisualLine;
use crate::canvas_editor::features::folding;
use crate::canvas_editor::{CodeEditor, measure_text_width};

impl CodeEditor {
    pub(super) fn line_number_color(&self, active: bool) -> iced::Color {
        if active {
            self.style.text_color
        } else {
            self.style.line_number_color
        }
    }

    /// Draws line numbers and wrap indicators in the gutter area.
    ///
    /// # Arguments
    ///
    /// * `frame` - The canvas frame to draw on
    /// * `ctx` - Rendering context containing visual lines and metrics
    /// * `visual_line` - The visual line to render
    /// * `y` - Y position for rendering
    /// * `active` - Whether this logical line contains a caret
    pub(super) fn draw_line_numbers(
        &self,
        frame: &mut canvas::Frame,
        ctx: &RenderContext,
        visual_line: &VisualLine,
        y: f32,
        active: bool,
    ) {
        // The line numbers and the fold margin sit side by side, in the order
        // chosen by `fold_marker_position`.
        let columns = self.gutter_columns();
        let number_area_start = columns.line_numbers.start;
        let number_area_width = columns.line_numbers.end - number_area_start;

        if self.line_numbers_enabled {
            if visual_line.is_first_segment() {
                // Draw line number for first segment, centered in the number area.
                let line_num = visual_line.logical_line + 1;
                let line_num_text = format!("{}", line_num);
                let text_width = measure_text_width(
                    &line_num_text,
                    ctx.full_char_width,
                    ctx.char_width,
                );
                let x_pos =
                    number_area_start + (number_area_width - text_width) / 2.0;
                frame.fill_text(canvas::Text {
                    content: line_num_text,
                    position: Point::new(x_pos, y + 2.0),
                    color: self.line_number_color(active),
                    size: ctx.font_size.into(),
                    font: ctx.font,
                    ..canvas::Text::default()
                });
            } else {
                // Draw wrap indicator for continuation lines.
                frame.fill_text(canvas::Text {
                    content: "↪".to_string(),
                    position: Point::new(
                        columns.line_numbers.end - 20.0,
                        y + 2.0,
                    ),
                    color: self.style.line_number_color,
                    size: ctx.font_size.into(),
                    font: ctx.font,
                    ..canvas::Text::default()
                });
            }
        }
    }

    /// Sample once per frame, including the final frame of a fade-out.
    pub(super) fn advance_fold_hover(&self, now: iced::time::Instant) -> bool {
        if !self.folding_enabled
            || self.fold_markers != crate::FoldMarkers::OnGutterHover
        {
            return false;
        }
        let fade = self.fold_hover.borrow();
        let opacity = fade.interpolate(0.0_f32, 1.0, now);
        if self.fold_opacity.replace(opacity).to_bits() != opacity.to_bits() {
            self.overlay_cache.clear();
        }
        fade.is_animating(now)
    }

    /// Draws the fold chevron in the fold margin for a foldable header line.
    ///
    /// Draws nothing when folding is disabled, on continuation (wrapped)
    /// segments, on lines that are not fold headers, or when the
    /// [`crate::FoldMarkers`] mode hides the marker.
    ///
    /// # Arguments
    ///
    /// * `frame` - The canvas frame to draw on
    /// * `ctx` - Rendering context containing metrics
    /// * `visual_line` - The visual line to render
    /// * `y` - Y position for rendering
    /// * `center_x` - Horizontal center of the fold margin
    pub(super) fn draw_fold_chevron(
        &self,
        frame: &mut canvas::Frame,
        ctx: &RenderContext,
        visual_line: &VisualLine,
        y: f32,
        center_x: f32,
    ) {
        if !self.shows_fold_marker(visual_line) {
            return;
        }

        let folded = self.is_folded(visual_line.logical_line);
        let opacity = if !folded
            && self.fold_markers == crate::FoldMarkers::OnGutterHover
        {
            self.fold_opacity.get()
        } else {
            1.0
        };
        let center_y = y + ctx.line_height * 0.5;
        let radius = (ctx.line_height * 0.25).min(4.5);
        let point = |x: f32, y: f32| {
            let (dx, dy) = if folded { (y, -x) } else { (x, y) };
            Point::new(center_x + dx * radius, center_y + dy * radius)
        };
        let path = canvas::Path::new(|path| {
            path.move_to(point(-1.0, -0.5));
            path.line_to(point(0.0, 0.5));
            path.line_to(point(1.0, -0.5));
        });
        frame.stroke(
            &path,
            canvas::Stroke::default()
                .with_width(1.25)
                .with_line_cap(canvas::LineCap::Round)
                .with_line_join(canvas::LineJoin::Round)
                .with_color(self.style.text_color.scale_alpha(0.72 * opacity)),
        );
    }

    /// Whether `visual_line` shows a fold marker in the gutter.
    ///
    /// True for the first segment of a fold header when folding is enabled
    /// and the [`crate::FoldMarkers`] mode shows it (always, never, or only
    /// on gutter hover and collapsed lines).
    pub(crate) fn shows_fold_marker(&self, visual_line: &VisualLine) -> bool {
        self.folding_enabled
            && visual_line.is_first_segment()
            && self.fold_markers.is_visible(
                self.is_folded(visual_line.logical_line),
                self.fold_opacity.get() > 0.0,
            )
            && folding::is_line_fold_header(
                &self.buffer,
                visual_line.logical_line,
            )
    }

    /// Draws a `⋯` marker after the text of a collapsed fold header, signalling
    /// that lines are hidden below it (VS Code-style cue).
    ///
    /// Draws nothing unless folding is enabled and `visual_line` is the header
    /// of a currently collapsed region. Intended to be called inside the clipped
    /// code area so the marker cannot bleed into the gutter.
    pub(super) fn draw_fold_collapsed_marker(
        &self,
        frame: &mut canvas::Frame,
        ctx: &RenderContext,
        visual_line: &VisualLine,
        y: f32,
    ) {
        if !self.folding_enabled
            || !visual_line.is_first_segment()
            || !self.is_folded(visual_line.logical_line)
        {
            return;
        }

        let line = visual_line.logical_line;
        let preedit_width =
            self.ime_preedit_on_line(line).map_or(0.0, |(_, preedit)| {
                self.measure_text_width(&preedit.content)
            });
        let x = ctx.gutter_width + 5.0 - ctx.horizontal_scroll_offset
            + self.measure_text_width(self.buffer.line(line))
            + preedit_width
            + 6.0;
        frame.fill_text(canvas::Text {
            content: "⋯".to_string(),
            position: Point::new(x, y + 2.0),
            color: self.style.line_number_color,
            size: ctx.font_size.into(),
            font: ctx.font,
            ..canvas::Text::default()
        });
    }
}
