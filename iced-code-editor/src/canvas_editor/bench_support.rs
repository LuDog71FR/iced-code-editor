//! Hidden re-exports for the benchmark harness in `benches/`.
//!
//! This module is compiled only with the `bench` feature and is **not** part
//! of the public API. It exposes internal hot-path functions so the
//! `criterion` benchmarks (which run as a separate crate) can measure them.
pub use super::folding::compute_foldable_regions;
pub use super::render::highlighting::highlight_line_spans;
pub use super::render::wrapping::WrappingCalculator;
pub use super::search::find_matches;
pub use crate::buffer::TextBuffer;

/// Focuses `editor`, places its cursor at `line`/`column`, and warms the
/// visual-line cache, so the first measured iteration does no setup work.
fn prime_editor(editor: &mut super::CodeEditor, line: usize, column: usize) {
    editor.request_focus();
    editor.has_canvas_focus = true;
    editor.focus_locked = false;
    editor.cursors.primary_mut().position = (line, column);
    let _ = editor.visual_lines_cached(800.0);
}

/// Types one character then removes it, closing the undo group the pair
/// opened, and returns the resulting buffer revision.
fn insert_and_backspace(editor: &mut super::CodeEditor) -> u64 {
    let _ = editor.update(&super::Message::CharacterInput('x'));
    let _ = editor.update(&super::Message::Backspace);
    if editor.is_grouping {
        editor.history.end_group();
        editor.is_grouping = false;
    }
    editor.buffer_revision
}

/// Stateful harness for measuring the normal localized typing path.
pub struct IncrementalEditBenchmark {
    editor: super::CodeEditor,
}

impl IncrementalEditBenchmark {
    /// Creates an editor, primes its visual-line cache, and places the
    /// cursor at `line`/`column`.
    pub fn new(content: &str, line: usize, column: usize) -> Self {
        let mut editor =
            super::CodeEditor::new(content, "rs").with_wrap_column(Some(80));
        prime_editor(&mut editor, line, column);
        Self { editor }
    }

    /// Inserts and removes one character, leaving content size stable for
    /// repeated Criterion iterations.
    pub fn insert_and_backspace(&mut self) -> u64 {
        insert_and_backspace(&mut self.editor)
    }
}

struct NoopLspClient;

impl super::lsp::LspClient for NoopLspClient {}

/// Stateful harness for the incremental LSP synchronization path.
pub struct IncrementalLspEditBenchmark {
    editor: super::CodeEditor,
}

impl IncrementalLspEditBenchmark {
    /// Creates and primes a focused editor with a no-op LSP client.
    pub fn new(content: &str, line: usize, column: usize) -> Self {
        let mut editor =
            super::CodeEditor::new(content, "rs").with_wrap_column(Some(80));
        editor.attach_lsp(
            Box::new(NoopLspClient),
            super::lsp::LspDocument::new("file:///benchmark.rs", "rust"),
        );
        prime_editor(&mut editor, line, column);
        Self { editor }
    }

    /// Inserts and removes one character while sending incremental LSP
    /// changes for both edits.
    pub fn insert_and_backspace(&mut self) -> u64 {
        insert_and_backspace(&mut self.editor)
    }
}

/// Stateful harness for typing with wrapping disabled.
pub struct IncrementalNoWrapEditBenchmark {
    editor: super::CodeEditor,
}

impl IncrementalNoWrapEditBenchmark {
    /// Creates an editor and primes both layout and horizontal-width caches.
    pub fn new(content: &str, line: usize, column: usize) -> Self {
        let mut editor = super::CodeEditor::new(content, "rs");
        editor.set_wrap_enabled(false);
        prime_editor(&mut editor, line, column);
        let _ = editor.max_content_width();
        Self { editor }
    }

    /// Inserts and removes one character without triggering a whole-file
    /// maximum-width scan.
    pub fn insert_and_backspace(&mut self) -> u64 {
        insert_and_backspace(&mut self.editor)
    }
}

/// Stateful harness for typing while a large-file search is open.
pub struct IncrementalSearchEditBenchmark {
    editor: super::CodeEditor,
}

impl IncrementalSearchEditBenchmark {
    /// Creates an editor with populated search results and a warm layout.
    pub fn new(content: &str, query: &str, line: usize, column: usize) -> Self {
        let mut editor =
            super::CodeEditor::new(content, "rs").with_wrap_column(Some(80));
        editor.search_state.open_search();
        editor.search_state.set_query(query.to_owned(), &editor.buffer);
        prime_editor(&mut editor, line, column);
        Self { editor }
    }

    /// Inserts and removes one character while maintaining search matches.
    pub fn insert_and_backspace(&mut self) -> u64 {
        insert_and_backspace(&mut self.editor)
    }
}

/// Measures the incremental wrapping path without exposing internal visual
/// line types as public editor API.
pub fn calculate_visual_line_range_len(
    calculator: &WrappingCalculator,
    buffer: &TextBuffer,
    viewport_width: f32,
    gutter_width: f32,
    start_line: usize,
    end_line: usize,
) -> usize {
    calculator
        .calculate_visual_lines_range(
            buffer,
            viewport_width,
            gutter_width,
            &std::collections::HashSet::new(),
            start_line..end_line,
        )
        .len()
}

/// Inserts `text` at the start of `buffer` through `InsertTextCommand`, the
/// command a paste runs, and returns the executed command so a benchmark can
/// undo it.
pub fn paste_text(
    buffer: &mut TextBuffer,
    text: &str,
) -> super::editing::command::InsertTextCommand {
    use super::editing::command::Command;

    let mut command = super::editing::command::InsertTextCommand::new(
        0,
        0,
        text.to_owned(),
        (0, 0),
    );
    let mut cursor = (0, 0);
    command.execute(buffer, &mut cursor);
    command
}

/// Undoes a paste made with [`paste_text`], restoring `buffer`.
pub fn undo_paste(
    buffer: &mut TextBuffer,
    command: &mut super::editing::command::InsertTextCommand,
) {
    use super::editing::command::Command;

    let mut cursor = (0, 0);
    command.undo(buffer, &mut cursor);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_prime_editor_focuses_and_places_cursor() {
        let mut editor = super::super::CodeEditor::new("ab\ncd", "rs");
        prime_editor(&mut editor, 1, 1);
        assert!(editor.has_canvas_focus);
        assert!(!editor.focus_locked);
        assert_eq!(editor.cursors.primary().position, (1, 1));
    }

    #[test]
    fn test_insert_and_backspace_restores_content() {
        let mut editor = super::super::CodeEditor::new("ab", "rs");
        prime_editor(&mut editor, 0, 1);
        let before = editor.buffer_revision;
        let revision = insert_and_backspace(&mut editor);
        assert!(revision > before);
        assert_eq!(editor.content(), "ab");
        assert!(!editor.is_grouping);
    }
}
