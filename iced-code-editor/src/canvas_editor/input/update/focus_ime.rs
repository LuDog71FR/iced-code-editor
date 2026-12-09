//! Canvas focus and IME preedit/commit message handlers.

use iced::Task;

use crate::canvas_editor::{CodeEditor, ImePreedit, Message};

impl CodeEditor {
    /// Returns the composition and its insertion point in the focused editor.
    pub(crate) fn active_ime_preedit(
        &self,
    ) -> Option<((usize, usize), &ImePreedit)> {
        let preedit = self.ime_preedit.as_ref()?;
        (self.has_focus() && self.vim_accepts_insert_input())
            .then(|| (self.cursors.primary_position(), preedit))
    }

    /// Removes the composition and releases any scroll space it occupied.
    pub(crate) fn clear_ime_preedit(&mut self) {
        if self.ime_preedit.take().is_some() {
            self.clamp_composition_scroll();
        }
    }

    fn clamp_composition_scroll(&mut self) {
        if !self.wrap_enabled && self.horizontal_scroll_offset > 0.0 {
            let max_offset = (self.max_content_width()
                - self.last_canvas_width.get())
            .max(0.0);
            self.horizontal_scroll_offset =
                self.horizontal_scroll_offset.min(max_offset);
        }
    }

    /// Handles canvas focus gained event.
    ///
    /// # Returns
    ///
    /// A `Task<Message>` (currently Task::none())
    pub(crate) fn handle_canvas_focus_gained_msg(&mut self) -> Task<Message> {
        self.has_canvas_focus = true;
        self.focus_locked = false; // Unlock focus when gained
        self.show_cursor = true;
        self.reset_cursor_blink();
        self.overlay_cache.clear();
        Task::none()
    }

    /// Handles canvas focus lost event.
    ///
    /// # Returns
    ///
    /// A `Task<Message>` (currently Task::none())
    pub(crate) fn handle_canvas_focus_lost_msg(&mut self) -> Task<Message> {
        self.has_canvas_focus = false;
        self.focus_locked = true; // Lock focus when lost to prevent focus stealing
        self.show_cursor = false;
        self.clear_ime_preedit();
        self.overlay_cache.clear();
        Task::none()
    }

    /// Handles IME opened event.
    ///
    /// Clears current preedit content to accept new input.
    ///
    /// # Returns
    ///
    /// A `Task<Message>` (currently Task::none())
    pub(crate) fn handle_ime_opened_msg(&mut self) -> Task<Message> {
        self.clear_ime_preedit();
        self.overlay_cache.clear();
        Task::none()
    }

    /// Handles IME preedit event.
    ///
    /// Updates the preedit text and selection while the user is composing.
    ///
    /// # Arguments
    ///
    /// * `content` - The preedit text content
    /// * `selection` - The selection range within the preedit text
    ///
    /// # Returns
    ///
    /// A task to keep the insertion point visible as the composition grows.
    pub(crate) fn handle_ime_preedit_msg(
        &mut self,
        content: &str,
        selection: &Option<std::ops::Range<usize>>,
    ) -> Task<Message> {
        if content.is_empty() {
            self.clear_ime_preedit();
        } else {
            self.ime_preedit = Some(ImePreedit {
                content: content.to_string(),
                // IME selections use UTF-8 byte offsets, including collapsed
                // carets. Validate both boundaries before drawing.
                selection: selection
                    .as_ref()
                    .filter(|range| content.get((*range).clone()).is_some())
                    .cloned(),
            });
            // A small document may have never emitted a scroll event. Use
            // the real canvas width when mapping a wrapped composition.
            self.viewport_width = self.last_canvas_width.get();
            self.clamp_composition_scroll();
        }

        self.content_cache.clear();
        self.reset_cursor_blink();
        self.overlay_cache.clear();
        if self.ime_preedit.is_some() {
            self.scroll_to_cursor()
        } else {
            Task::none()
        }
    }

    /// Handles IME commit event.
    ///
    /// Inserts the committed text at the cursor position.
    ///
    /// # Arguments
    ///
    /// * `text` - The committed text
    ///
    /// # Returns
    ///
    /// A `Task<Message>` that scrolls to cursor after insertion
    pub(crate) fn handle_ime_commit_msg(
        &mut self,
        text: &str,
    ) -> Task<Message> {
        if text.is_empty() || !self.vim_accepts_insert_input() {
            self.clear_ime_preedit();
            self.overlay_cache.clear();
            return Task::none();
        }

        let had_preedit = self.ime_preedit.take().is_some();
        self.ensure_grouping_started();

        self.paste_text(text);
        self.finish_edit_operation();
        if had_preedit {
            self.clamp_composition_scroll();
        }
        self.scroll_to_cursor()
    }

    /// Handles IME closed event.
    ///
    /// Clears preedit state to return to normal input mode.
    ///
    /// # Returns
    ///
    /// A `Task<Message>` (currently Task::none())
    pub(crate) fn handle_ime_closed_msg(&mut self) -> Task<Message> {
        self.clear_ime_preedit();
        self.overlay_cache.clear();
        Task::none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ime_preedit_moves_the_rendered_suffix_until_cancelled()
    -> Result<(), &'static str> {
        use iced::advanced::graphics::geometry::Renderer as _;
        use iced::advanced::renderer::{Headless, Renderer as _};
        use iced::{Color, Rectangle, Size, Theme};

        let mut renderer =
            iced::futures::executor::block_on(iced::Renderer::new(
                iced::Font::DEFAULT,
                iced::Pixels(13.0),
                Some("tiny-skia"),
            ))
            .ok_or("renderer unavailable")?;
        let source = "前后suffix";
        let mut editor = CodeEditor::new(source, "txt");
        editor.focus_for_test();
        editor.show_cursor = true;
        editor.cursors.set_single((0, 2));
        editor.set_range_styles(
            "suffix",
            vec![crate::RangeStyle {
                line: 0,
                start: 2,
                end: 8,
                color: Color::from_rgb(1.0, 0.0, 1.0),
            }],
        );
        let mut suffix_x = |editor: &CodeEditor| {
            let bounds = Rectangle::with_size(Size::new(250.0, 40.0));
            renderer.reset(bounds);
            for geometry in iced::widget::canvas::Program::draw(
                editor,
                &None,
                &renderer,
                &Theme::Dark,
                bounds,
                iced::mouse::Cursor::Unavailable,
            ) {
                renderer.draw_geometry(geometry);
            }
            renderer
                .screenshot(Size::new(500, 80), 2.0, Color::BLACK)
                .chunks_exact(4)
                .enumerate()
                .filter(|(_, rgba)| {
                    rgba[0] > 150 && rgba[1] < 40 && rgba[2] > 150
                })
                .map(|(i, _)| (i % 500) as f32 / 2.0)
                .reduce(f32::min)
                .ok_or("rendered suffix missing")
        };

        let original_x = suffix_x(&editor)?;
        for content in ["shang'xian", "上线", "上"] {
            let _ =
                editor.update(&Message::ImePreedit(content.to_owned(), None));
            let expected_x = original_x + editor.measure_text_width(content);
            assert!((suffix_x(&editor)? - expected_x).abs() <= 1.0);
            assert_eq!(editor.content(), source);
        }

        editor.cursor_visible = false;
        editor.overlay_cache.clear();
        assert!(
            (suffix_x(&editor)? - original_x - editor.measure_text_width("上"))
                .abs()
                <= 1.0
        );
        let _ = editor.update(&Message::ImePreedit(String::new(), None));
        assert!((suffix_x(&editor)? - original_x).abs() <= 1.0);
        assert_eq!(editor.content(), source);

        let _ = editor.update(&Message::ImePreedit("ni".to_owned(), None));
        assert!(suffix_x(&editor)? > original_x);
        editor.lose_focus();
        assert!((suffix_x(&editor)? - original_x).abs() <= 1.0);
        Ok(())
    }

    #[test]
    fn test_ime_preedit_releases_horizontal_scroll_space_on_close() {
        let mut editor = CodeEditor::new("abc", "txt").with_wrap_enabled(false);
        editor.focus_for_test();
        let original_width = editor.max_content_width();
        let canvas_width = original_width + editor.char_width;
        editor.last_canvas_width.set(canvas_width);

        let _ = editor.update(&Message::ImePreedit("拼音".to_owned(), None));
        let composing_width = editor.max_content_width();
        assert!(editor.should_show_horizontal_scrollbar(composing_width));
        editor.horizontal_scroll_offset = composing_width - canvas_width;

        let _ = editor.update(&Message::ImeClosed);
        assert!(
            (editor.max_content_width() - original_width).abs() < f32::EPSILON
        );
        assert!(editor.horizontal_scroll_offset.abs() < f32::EPSILON);
    }

    #[test]
    fn test_ime_preedit_rewraps_and_commit_replaces_the_temporary_space() {
        use crate::canvas_editor::render::wrapping::WrappingCalculator;

        let mut editor =
            CodeEditor::new("abcde\nnext", "txt").with_wrap_column(Some(6));
        editor.focus_for_test();
        editor.cursors.set_single((0, 2));
        assert_eq!(editor.visual_lines_cached(800.0).len(), 2);

        let _ = editor.update(&Message::ImePreedit("拼音".to_owned(), None));
        let rows = editor.visual_lines_cached(800.0);
        assert_eq!(WrappingCalculator::logical_to_visual(&rows, 0, 2), Some(1));
        assert_eq!(WrappingCalculator::logical_to_visual(&rows, 1, 0), Some(3));
        assert_eq!(editor.content(), "abcde\nnext");

        let _ = editor.update(&Message::ImeCommit("拼".to_owned()));
        let rows = editor.visual_lines_cached(800.0);
        assert_eq!(WrappingCalculator::logical_to_visual(&rows, 1, 0), Some(2));
        assert_eq!(editor.content(), "ab拼cde\nnext");
        let _ = editor.update(&Message::Undo);
        assert_eq!(editor.content(), "abcde\nnext");
        assert_eq!(editor.visual_lines_cached(800.0).len(), 2);
    }

    #[test]
    fn test_ime_preedit_renders_unicode_at_hidpi() -> Result<(), &'static str> {
        use iced::advanced::graphics::geometry::Renderer as _;
        use iced::advanced::renderer::{Headless, Renderer as _};
        use iced::widget::canvas::Program;
        let mut renderer =
            iced::futures::executor::block_on(iced::Renderer::new(
                iced::Font::DEFAULT,
                iced::Pixels(13.0),
                Some("tiny-skia"),
            ))
            .ok_or("renderer unavailable")?;
        let mut editor = CodeEditor::new("", "txt");
        editor.focus_for_test();
        for content in ["ni", "中文", "nǐ", "你好", "😀", "\u{200a}"] {
            let _ =
                editor.handle_ime_preedit_msg(content, &Some(0..content.len()));
            renderer.reset(iced::Rectangle::with_size(iced::Size::new(
                500.0, 300.0,
            )));
            for geometry in editor.draw(
                &None,
                &renderer,
                &iced::Theme::Dark,
                iced::Rectangle::with_size(iced::Size::new(500.0, 300.0)),
                iced::mouse::Cursor::Unavailable,
            ) {
                renderer.draw_geometry(geometry);
            }
            let pixels = renderer.screenshot(
                iced::Size::new(500, 300),
                2.0,
                iced::Color::BLACK,
            );
            assert!(!pixels.is_empty());
        }
        Ok(())
    }

    #[test]
    fn test_canvas_focus_lost() {
        let mut editor = CodeEditor::new("test", "rs");
        editor.has_canvas_focus = true;

        let _ = editor.update(&Message::CanvasFocusLost);

        assert!(!editor.has_canvas_focus);
        assert!(!editor.show_cursor);
        assert!(editor.focus_locked, "Focus should be locked when lost");
    }

    #[test]
    fn test_canvas_focus_gained_resets_lock() {
        let mut editor = CodeEditor::new("test", "rs");
        editor.has_canvas_focus = false;
        editor.focus_locked = true;

        let _ = editor.update(&Message::CanvasFocusGained);

        assert!(editor.has_canvas_focus);
        assert!(
            !editor.focus_locked,
            "Focus lock should be reset when focus is gained"
        );
    }

    #[test]
    fn test_focus_lock_state() {
        let mut editor = CodeEditor::new("test", "rs");

        // Initially, focus should not be locked
        assert!(!editor.focus_locked);

        // When focus is lost, it should be locked
        let _ = editor.update(&Message::CanvasFocusLost);
        assert!(editor.focus_locked, "Focus should be locked when lost");

        // When focus is regained, it should be unlocked
        editor.request_focus();
        let _ = editor.update(&Message::CanvasFocusGained);
        assert!(!editor.focus_locked, "Focus should be unlocked when regained");

        // Can manually reset focus lock
        editor.focus_locked = true;
        editor.reset_focus_lock();
        assert!(!editor.focus_locked, "Focus lock should be resetable");
    }

    #[test]
    fn test_reset_focus_lock() {
        let mut editor = CodeEditor::new("test", "rs");
        editor.focus_locked = true;

        editor.reset_focus_lock();

        assert!(!editor.focus_locked);
    }

    #[test]
    #[allow(clippy::unwrap_used)]
    fn test_ime_preedit_and_commit_chinese() {
        let mut editor = CodeEditor::new("", "py");
        // Simulate IME opened
        let _ = editor.update(&Message::ImeOpened);
        assert!(editor.ime_preedit.is_none());

        // Preedit with Chinese content and a selection range
        let content = "安全与合规".to_string();
        let selection = Some(0..3); // range aligned to UTF-8 character boundary
        let _ = editor
            .update(&Message::ImePreedit(content.clone(), selection.clone()));

        assert!(editor.ime_preedit.is_some());
        assert_eq!(
            editor.ime_preedit.as_ref().unwrap().content.clone(),
            content
        );
        assert_eq!(
            editor.ime_preedit.as_ref().unwrap().selection.clone(),
            selection
        );

        // Commit should insert the text and clear preedit
        let _ = editor.update(&Message::ImeCommit("安全与合规".to_string()));
        assert!(editor.ime_preedit.is_none());
        assert_eq!(editor.buffer.line(0), "安全与合规");
        assert_eq!(
            editor.cursors.primary_position(),
            (0, "安全与合规".chars().count())
        );
    }

    #[test]
    fn test_canvas_focus_gained() {
        let mut editor = CodeEditor::new("hello world", "py");
        assert!(!editor.has_canvas_focus);
        assert!(!editor.show_cursor);

        let _ = editor.update(&Message::CanvasFocusGained);

        assert!(editor.has_canvas_focus);
        assert!(editor.show_cursor);
    }

    #[test]
    #[allow(clippy::unwrap_used)]
    fn test_ime_preedit_rejects_invalid_byte_ranges() {
        let mut editor = CodeEditor::new("", "txt");
        for selection in [
            1..1,
            0..4,
            0..100,
            std::ops::Range { start: 6, end: 3 },
            usize::MAX..usize::MAX,
        ] {
            let _ = editor.handle_ime_preedit_msg("中文", &Some(selection));
            let preedit = editor.ime_preedit.as_ref().unwrap();
            assert_eq!(preedit.content, "中文");
            assert_eq!(preedit.selection, None);
        }

        // Invalid selection metadata must not discard the committed text.
        let _ = editor.handle_ime_commit_msg("中文");
        assert_eq!(editor.content(), "中文");
        assert!(editor.ime_preedit.is_none());
    }

    #[test]
    #[allow(clippy::unwrap_used)]
    fn test_ime_preedit_preserves_valid_unicode_ranges() {
        let mut editor = CodeEditor::new("", "txt");
        for selection in [None, Some(0..0), Some(0..3), Some(3..7), Some(8..8)]
        {
            let _ = editor.handle_ime_preedit_msg("中😀a", &selection);
            assert_eq!(
                editor.ime_preedit.as_ref().unwrap().selection,
                selection
            );
        }
        let _ = editor.handle_ime_preedit_msg("", &Some(0..100));
        assert!(editor.ime_preedit.is_none());
    }
}
