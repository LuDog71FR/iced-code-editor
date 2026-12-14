//! Cursor-blink tick and vertical/horizontal scroll message handlers.

use iced::Task;
#[cfg(not(target_arch = "wasm32"))]
use std::time::Instant;
#[cfg(target_arch = "wasm32")]
use web_time::Instant;

use crate::canvas_editor::{CURSOR_BLINK_INTERVAL, CodeEditor, Message};

impl CodeEditor {
    /// Handles cursor blink tick event.
    ///
    /// Updates cursor visibility for blinking animation.
    ///
    /// # Returns
    ///
    /// A `Task<Message>` (currently Task::none())
    pub(crate) fn handle_tick_msg(&mut self) -> Task<Message> {
        // Handle cursor blinking only if editor has focus
        if self.has_focus()
            && self.last_blink.elapsed() >= CURSOR_BLINK_INTERVAL
        {
            self.cursor_visible = !self.cursor_visible;
            self.last_blink = Instant::now();
            self.overlay_cache.clear();
        }

        // Hide cursor if editor doesn't have focus
        if !self.has_focus() {
            self.show_cursor = false;
        }

        Task::none()
    }

    /// Handles viewport scrolled event.
    ///
    /// Manages the virtual scrolling cache window to optimize rendering
    /// for large files. Only clears the cache when scrolling crosses the
    /// cached window boundary or when viewport dimensions change.
    ///
    /// # Arguments
    ///
    /// * `viewport` - The viewport information after scrolling
    ///
    /// # Returns
    ///
    /// A `Task<Message>` (currently Task::none())
    pub(crate) fn handle_scrolled_msg(
        &mut self,
        viewport: iced::widget::scrollable::Viewport,
    ) -> Task<Message> {
        self.update_drag_viewport(
            viewport.absolute_offset().y,
            viewport.bounds().height,
            viewport.content_bounds().width,
        );
        Task::none()
    }

    /// Shares viewport/cache bookkeeping between wheel and drag scrolling.
    pub(crate) fn update_drag_viewport(
        &mut self,
        new_scroll: f32,
        new_height: f32,
        new_width: f32,
    ) {
        self.viewport_scroll = new_scroll;
        self.viewport_height.set(new_height);
        self.viewport_width.set(new_width);
        self.update_render_window();
        self.extend_drag_selection();
    }

    /// Layout can resize or clamp the viewport without sending a scroll event.
    /// Keep the same overscan margin for layout, wheel and drag scrolling.
    pub(crate) fn update_render_window(&self) {
        let visible =
            (self.viewport_height() / self.line_height).ceil() as usize + 2;
        let first =
            (self.viewport_scroll() / self.line_height).floor() as usize;
        let last = first + visible;
        let (start, end) = self.cache_window.get();
        let margin =
            visible * crate::canvas_editor::CACHE_WINDOW_MARGIN_MULTIPLIER;
        if (start > 0 && first < start.saturating_add(visible / 2))
            || last > end.saturating_sub(visible / 2)
            || end - start > visible + 2 * margin
        {
            self.cache_window
                .set((first.saturating_sub(margin), last + margin));
            self.content_cache.clear();
            self.overlay_cache.clear();
        }
    }

    /// Handles horizontal scrollbar scrolled event (only active when wrap is disabled).
    ///
    /// Updates `horizontal_scroll_offset` and clears render caches when the offset
    /// changes by more than 0.1 pixels to avoid unnecessary redraws.
    ///
    /// # Arguments
    ///
    /// * `viewport` - The viewport information after scrolling
    ///
    /// # Returns
    ///
    /// A `Task<Message>` (currently `Task::none()`)
    pub(crate) fn handle_horizontal_scrolled_msg(
        &mut self,
        viewport: iced::widget::scrollable::Viewport,
    ) -> Task<Message> {
        let new_x = viewport.absolute_offset().x;
        if (self.horizontal_scroll_offset.get() - new_x).abs() > 0.1 {
            self.horizontal_scroll_offset.set(new_x);
            self.content_cache.clear();
            self.overlay_cache.clear();
        }
        Task::none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_horizontal_scroll_initial_state() {
        let editor = CodeEditor::new("short line", "rs");
        assert!(
            (editor.horizontal_scroll_offset.get() - 0.0).abs() < f32::EPSILON,
            "Initial horizontal scroll offset should be 0"
        );
    }

    #[test]
    fn test_set_wrap_enabled_resets_horizontal_offset() {
        let mut editor = CodeEditor::new("long line", "rs");
        editor.wrap_enabled = false;
        // Simulate a non-zero horizontal scroll
        editor.horizontal_scroll_offset.set(100.0);

        // Re-enabling wrap should reset horizontal offset
        editor.set_wrap_enabled(true);
        assert!(
            (editor.horizontal_scroll_offset.get() - 0.0).abs() < f32::EPSILON,
            "Horizontal scroll offset should be reset when wrap is re-enabled"
        );
    }

    #[test]
    fn scroll_reuses_the_cache_until_the_viewport_leaves_its_margin() {
        let mut editor = CodeEditor::new(&"line\n".repeat(1000), "py");
        let line = editor.line_height();
        let height = 10.0 * line;
        editor.update_drag_viewport(0.0, height, 800.0);
        let initial = editor.cache_window.get();
        assert_eq!(initial, (0, 36));
        editor.update_drag_viewport(3.0 * line, height, 800.0);
        assert_eq!(editor.cache_window.get(), initial);
        editor.update_drag_viewport(48.0 * line, height, 800.0);
        assert_eq!(editor.cache_window.get(), (24, 84));
        editor.update_drag_viewport(0.0, height, 800.0);
        assert_eq!(editor.cache_window.get(), initial);
    }
}
