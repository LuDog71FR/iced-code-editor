//! Canvas rendering implementation using Iced's `canvas::Program`.

use iced::mouse;
use iced::widget::canvas::{self, Action, Geometry};
use iced::{Event, Rectangle, Theme, keyboard};
use std::rc::Rc;

use super::text::RenderContext;
use super::wrapping::VisualLine;
use crate::canvas_editor::features::color_preview;
#[cfg(not(target_arch = "wasm32"))]
use std::time::Instant;
#[cfg(target_arch = "wasm32")]
use web_time::Instant;

use crate::canvas_editor::{
    CodeEditor, HIGHLIGHT_LINES_PER_FRAME, HIGHLIGHT_TIME_PER_FRAME, Message,
};

impl canvas::Program<Message> for CodeEditor {
    type State = Option<iced::time::Instant>;

    /// Renders the code editor's visual elements on the canvas, including text layout, syntax highlighting,
    /// cursor positioning, and other graphical aspects.
    ///
    /// # Arguments
    ///
    /// * `state` - The current state of the canvas
    /// * `renderer` - The renderer used for drawing
    /// * `theme` - The theme for styling
    /// * `bounds` - The rectangle bounds of the canvas
    /// * `cursor` - The mouse cursor position
    ///
    /// # Returns
    ///
    /// A vector of `Geometry` objects representing the drawn elements
    fn draw(
        &self,
        _state: &Self::State,
        renderer: &iced::Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        // Iced skips scroll notifications when the content fits.
        self.viewport_width.set(bounds.width);

        let ime_position =
            self.active_ime_preedit().map(|(position, _)| position);
        if self.ime_drawn_position.replace(ime_position) != ime_position {
            self.content_cache.clear();
            self.overlay_cache.clear();
        }

        let visual_lines: Rc<Vec<VisualLine>> = self.visual_lines();

        self.update_render_window();
        let (start, end) = self.cache_window.get();
        let start_idx = start.min(visual_lines.len());
        let end_idx = end.min(visual_lines.len());

        let gutter_width = self.gutter_width();
        let code_clip = Rectangle {
            x: gutter_width,
            y: 0.0,
            width: (bounds.width - gutter_width).max(0.0),
            height: bounds.height,
        };

        // Split rendering into two cached layers:
        // - content: expensive, mostly static text
        // - overlay: frequently changing highlights, gutter and carets
        //
        // This keeps selection dragging and cursor blinking smooth by avoiding
        // invalidation of the text layer on every overlay update.
        let visual_lines_for_content = visual_lines.clone();
        // A previous frame ran out of highlight budget: redraw the content
        // layer so this frame refills the budget and advances the parse.
        if self.highlight_catch_up_pending.replace(false) {
            self.content_cache.clear();
        }
        let content_geometry =
            self.content_cache.draw(renderer, bounds.size(), |frame| {
                // Bound sequential syntect catch-up work for this frame, in
                // lines and in time. This keeps a deep jump or a cache
                // truncation in a huge file from blocking the UI while parsing
                // every preceding line.
                self.highlight_lines_remaining.set(HIGHLIGHT_LINES_PER_FRAME);
                self.highlight_deadline
                    .set(Some(Instant::now() + HIGHLIGHT_TIME_PER_FRAME));

                // Shared with the sticky-scroll layer, which colors the same
                // lines outside the canvas.
                let (syntax_set, syntax_ref, syntax_theme) =
                    self.resolve_syntax();

                let ctx = RenderContext {
                    visual_lines: visual_lines_for_content.as_ref(),
                    bounds_width: bounds.width,
                    gutter_width,
                    line_height: self.line_height,
                    font_size: self.font_size,
                    full_char_width: self.full_char_width,
                    char_width: self.char_width,
                    font: self.font,
                    horizontal_scroll_offset: self
                        .horizontal_scroll_offset
                        .get(),
                };

                // Clip code text to the code area (right of gutter) so that
                // horizontal scrolling cannot cause text to bleed into the gutter.
                // Note: iced renders ALL text on top of ALL geometry, so a
                // fill_rectangle cannot mask text bleed — with_clip is required.
                frame.with_clip(code_clip, |f| {
                    // Scoped to this pass: the memo is keyed on line index
                    // alone, so it must not outlive a buffer that cannot
                    // change underneath it.
                    let mut color_literals =
                        color_preview::LineLiterals::default();

                    for (idx, visual_line) in visual_lines_for_content
                        .iter()
                        .enumerate()
                        .skip(start_idx)
                        .take(end_idx.saturating_sub(start_idx))
                    {
                        let y = idx as f32 * self.line_height;
                        self.draw_indent_guides(f, &ctx, visual_line, y);
                        self.draw_text_with_syntax_highlighting(
                            f,
                            &ctx,
                            visual_line,
                            y,
                            syntax_ref,
                            syntax_set,
                            syntax_theme,
                        );
                        self.draw_bracket_pair_colors(f, &ctx, visual_line, y);
                        self.draw_color_swatches(
                            f,
                            &ctx,
                            visual_line,
                            y,
                            &mut color_literals,
                        );
                        self.draw_fold_collapsed_marker(
                            f,
                            &ctx,
                            visual_line,
                            y,
                        );
                    }
                });

                // Highlighting outside a content render (sticky headers) is
                // not bound by this frame's clock.
                self.highlight_deadline.set(None);
            });

        let visual_lines_for_overlay = visual_lines;
        let overlay_geometry =
            self.overlay_cache.draw(renderer, bounds.size(), |frame| {
                // The overlay layer shares the same visual lines, but draws only
                // elements that change without modifying the buffer content.
                let ctx = RenderContext {
                    visual_lines: visual_lines_for_overlay.as_ref(),
                    bounds_width: bounds.width,
                    gutter_width,
                    line_height: self.line_height,
                    font_size: self.font_size,
                    full_char_width: self.full_char_width,
                    char_width: self.char_width,
                    font: self.font,
                    horizontal_scroll_offset: self
                        .horizontal_scroll_offset
                        .get(),
                };

                let margin = self.gutter_columns().fold_markers;
                for (idx, visual_line) in visual_lines_for_overlay
                    .iter()
                    .enumerate()
                    .skip(start_idx)
                    .take(end_idx.saturating_sub(start_idx))
                {
                    let y = idx as f32 * self.line_height;
                    if !margin.is_empty() {
                        self.draw_fold_chevron(
                            frame,
                            &ctx,
                            visual_line,
                            y,
                            margin.start.midpoint(margin.end),
                        );
                    }
                    self.draw_current_line_highlight(
                        frame,
                        &ctx,
                        visual_line,
                        y,
                    );
                }

                self.draw_search_highlights(frame, &ctx, start_idx, end_idx);
                self.draw_matching_bracket_highlight(frame, &ctx);
                self.draw_selection_highlight(frame, &ctx, start_idx..end_idx);
                self.draw_diagnostics(frame, &ctx, start_idx, end_idx);
                self.draw_jump_link_highlight(frame, &ctx, bounds, _cursor);
                frame.with_clip(code_clip, |frame| {
                    self.draw_cursor(frame, &ctx)
                });
            });

        vec![content_geometry, overlay_geometry]
    }

    /// Handles Canvas trait events, specifically keyboard input events and focus management for the code editor widget.
    ///
    /// # Arguments
    ///
    /// * `_state` - The mutable state of the canvas (unused in this implementation)
    /// * `event` - The input event to handle, such as keyboard presses
    /// * `bounds` - The rectangle bounds of the canvas widget
    /// * `cursor` - The current mouse cursor position and status
    ///
    /// # Returns
    ///
    /// An optional `Action<Message>` to perform, such as sending a message or redrawing the canvas
    fn update(
        &self,
        state: &mut Self::State,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<Action<Message>> {
        if let Event::Window(iced::window::Event::RedrawRequested(now)) = event
        {
            let fading = self.advance_fold_hover(*now);
            if self.has_focus()
                && self.selection_scroll_speed().abs() > f32::EPSILON
            {
                let previous = state.get_or_insert(*now);
                let elapsed = now.duration_since(*previous);
                let interval = std::time::Duration::from_millis(8);
                if elapsed >= interval {
                    *previous = *now;
                    return Some(Action::publish(
                        Message::SelectionAutoScroll(elapsed.as_secs_f32()),
                    ));
                }
                return Some(Action::request_redraw_at(*previous + interval));
            }
            *state = None;
            // Keep sequential highlight catch-up going: each content frame
            // parses a bounded slice, and nothing else asks for the next
            // frame while the user is idle.
            if fading || self.highlight_catch_up_pending.get() {
                return Some(Action::request_redraw());
            }
        }
        match event {
            Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
                self.modifiers.set(*modifiers);
                None
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                key,
                modified_key,
                modifiers,
                text,
                ..
            }) => {
                self.modifiers.set(*modifiers);
                self.handle_keyboard_event(
                    key,
                    modified_key,
                    modifiers,
                    text,
                    bounds,
                    &cursor,
                )
            }
            Event::Keyboard(keyboard::Event::KeyReleased {
                modifiers, ..
            }) => {
                self.modifiers.set(*modifiers);
                None
            }
            Event::Mouse(mouse_event) => {
                self.handle_mouse_event(mouse_event, bounds, &cursor)
            }
            Event::InputMethod(ime_event) => {
                self.handle_ime_event(ime_event, bounds, &cursor)
            }
            _ => None,
        }
    }

    /// Uses the text-selection cursor over the editable code area.
    ///
    /// The gutter keeps the default cursor, except for an interactive fold
    /// chevron. Checking the cursor against `bounds` is important because a
    /// canvas program's interaction can otherwise remain active out of bounds.
    fn mouse_interaction(
        &self,
        _state: &Self::State,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        let Some(position) = cursor.position_in(bounds) else {
            return mouse::Interaction::default();
        };

        if self.fold_header_at_point(position).is_some() {
            mouse::Interaction::Pointer
        } else if position.x >= self.gutter_width() {
            mouse::Interaction::Text
        } else {
            mouse::Interaction::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use iced::{Point, Size};

    use super::*;

    #[test]
    fn active_number_follows_caret_without_rebuilding_content()
    -> Result<(), &'static str> {
        use iced::advanced::{
            Renderer as _, graphics::geometry::Renderer as _,
            renderer::Headless,
        };
        use iced::widget::canvas::Program as _;
        let mut renderer =
            iced::futures::executor::block_on(iced::Renderer::new(
                iced::Font::DEFAULT,
                14.0.into(),
                Some("tiny-skia"),
            ))
            .ok_or("renderer unavailable")?;
        let mut editor = CodeEditor::new("a\nb", "txt");
        editor.set_line_numbers_enabled(true);
        editor.set_folding_enabled(false);
        editor.set_line_height(24.0);
        let bounds = Rectangle::with_size(Size::new(160.0, 48.0));
        for theme in [Theme::Dark, Theme::Light] {
            let style = crate::theme::from_iced_theme(&theme);
            editor.set_theme(style);
            let mut gutter = |line| {
                let _ = editor.set_cursor(line, 0);
                renderer.reset(bounds);
                for geometry in editor.draw(
                    &None,
                    &renderer,
                    &theme,
                    bounds,
                    mouse::Cursor::Unavailable,
                ) {
                    renderer.draw_geometry(geometry);
                }
                let pixels = renderer.screenshot(
                    Size::new(160, 48),
                    1.0,
                    style.gutter_background,
                );
                // Compare contrast in each row, excluding the code and caret.
                let width = editor.gutter_width() as usize;
                let contrast = |row: usize| {
                    pixels
                        .chunks(160 * 4)
                        .skip(row * 24)
                        .take(24)
                        .flat_map(|scan| scan[..width * 4].chunks(4))
                        .map(|pixel| pixel[0].abs_diff(pixels[0]))
                        .max()
                        .unwrap_or_default()
                };
                (contrast(0), contrast(1))
            };
            let first = gutter(0);
            let second = gutter(1);
            assert!(first.0 > second.0);
            assert!(second.1 > first.1);
        }
        Ok(())
    }

    #[test]
    fn fold_hover_reverses_smoothly_and_stops_requesting_frames() {
        use iced::time::{Duration, Instant};
        let editor = CodeEditor::new("fn a() {\n    body();\n}", "rs");
        let start = Instant::now();
        let tick = |ms| {
            let now = start + Duration::from_millis(ms);
            canvas::Program::<Message>::update(
                &editor,
                &mut None,
                &Event::Window(iced::window::Event::RedrawRequested(now)),
                Rectangle::with_size(Size::new(320.0, 160.0)),
                mouse::Cursor::Unavailable,
            )
            .is_some()
        };
        editor.fold_hover.borrow_mut().go_mut(true, start);
        assert!(tick(75));
        let halfway = editor.fold_opacity.get();
        assert!((0.45..0.55).contains(&halfway));
        editor
            .fold_hover
            .borrow_mut()
            .go_mut(false, start + Duration::from_millis(75));
        assert!(tick(76));
        assert!((editor.fold_opacity.get() - halfway).abs() < 0.01);
        assert!(tick(150));
        assert!(editor.fold_opacity.get() < halfway);
        assert!(!tick(240));
        assert!(editor.fold_opacity.get() < f32::EPSILON);
    }

    fn editor_mouse_interaction(
        editor: &CodeEditor,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        canvas::Program::<Message>::mouse_interaction(
            editor, &None, bounds, cursor,
        )
    }

    /// A JSON document comfortably longer than one frame's line budget.
    fn large_json_editor() -> (CodeEditor, usize) {
        let line_count = HIGHLIGHT_LINES_PER_FRAME * 2 + 500;
        let content = (0..line_count)
            .map(|i| format!("{{\"key{i}\": {i}}}"))
            .collect::<Vec<_>>()
            .join("\n");
        (CodeEditor::new(&content, "json"), line_count - 1)
    }

    /// Highlights `line` with one frame's worth of budget, as `draw` does:
    /// the pending flag is consumed at the start of the frame and the line
    /// budget refilled.
    fn highlight_one_frame(editor: &CodeEditor, line: usize) -> usize {
        editor.highlight_catch_up_pending.set(false);
        editor.highlight_lines_remaining.set(HIGHLIGHT_LINES_PER_FRAME);
        let (syntax_set, syntax, theme) = editor.resolve_syntax();
        let (Some(syntax), Some(theme)) = (syntax, theme) else {
            return 0;
        };
        editor.highlighted_line_cached(line, syntax, theme, syntax_set).len()
    }

    /// Feeds a `RedrawRequested` event to the canvas program.
    fn redraw_requested(editor: &CodeEditor) -> Option<Action<Message>> {
        let bounds = Rectangle::new(Point::ORIGIN, Size::new(800.0, 600.0));
        let event = Event::Window(iced::window::Event::RedrawRequested(
            iced::time::Instant::now(),
        ));
        canvas::Program::<Message>::update(
            editor,
            &mut None,
            &event,
            bounds,
            mouse::Cursor::Unavailable,
        )
    }

    #[test]
    fn test_unfinished_highlighting_schedules_another_frame() {
        let (editor, deep_line) = large_json_editor();

        // One frame cannot reach the deep line: it falls back to plain text.
        assert_eq!(highlight_one_frame(&editor, deep_line), 1);

        // Nothing else may redraw the editor (no typing, no scrolling), so
        // the canvas itself must ask for the next frame; otherwise the rest
        // of the document stays uncolored indefinitely.
        assert!(
            redraw_requested(&editor).is_some(),
            "a budget-limited frame must schedule the next one"
        );
    }

    #[test]
    fn test_highlight_catch_up_converges_then_goes_quiet() {
        let (editor, deep_line) = large_json_editor();

        let mut frames = 0;
        let mut spans = highlight_one_frame(&editor, deep_line);
        while redraw_requested(&editor).is_some() {
            spans = highlight_one_frame(&editor, deep_line);
            frames += 1;
            assert!(frames < 10_000, "catch-up must converge");
        }

        assert!(spans > 1, "the deep line must end up highlighted");
        assert!(
            redraw_requested(&editor).is_none(),
            "a fully highlighted editor must stop requesting frames"
        );
    }

    #[test]
    fn test_mouse_interaction_uses_text_cursor_in_editable_area() {
        let editor = CodeEditor::new("fn main() {}", "rs");
        let bounds = Rectangle::new(Point::ORIGIN, Size::new(800.0, 600.0));
        let cursor = mouse::Cursor::Available(Point::new(
            editor.gutter_width() + 10.0,
            10.0,
        ));

        assert_eq!(
            editor_mouse_interaction(&editor, bounds, cursor),
            mouse::Interaction::Text
        );
    }

    #[test]
    fn test_mouse_interaction_keeps_default_cursor_in_gutter_and_outside() {
        let editor = CodeEditor::new("fn main() {}", "rs");
        let bounds = Rectangle::new(Point::ORIGIN, Size::new(800.0, 600.0));

        assert_eq!(
            editor_mouse_interaction(
                &editor,
                bounds,
                mouse::Cursor::Available(Point::new(5.0, 10.0)),
            ),
            mouse::Interaction::default()
        );
        assert_eq!(
            editor_mouse_interaction(
                &editor,
                bounds,
                mouse::Cursor::Available(Point::new(900.0, 10.0)),
            ),
            mouse::Interaction::default()
        );
    }
}
