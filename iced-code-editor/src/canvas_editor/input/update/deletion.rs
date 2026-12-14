//! Backspace, delete, and explicit-selection-delete message handlers.

use iced::Task;

use super::EditType;
use crate::canvas_editor::editing::command::{
    DeleteCharCommand, DeleteForwardCommand,
};
use crate::canvas_editor::editing::word;
use crate::canvas_editor::{CodeEditor, Message};

impl CodeEditor {
    /// Shared start of every deletion key (Backspace, Delete and their word
    /// variants).
    ///
    /// Returns `Some(task)` when the key press is fully handled here: the
    /// editor is not focused, or a selection existed and was deleted.
    /// Otherwise the typing undo group is closed (unless Vim insert mode
    /// keeps it open) and `None` lets the caller delete at each cursor.
    fn begin_deletion(&mut self) -> Option<Task<Message>> {
        if !self.has_focus() {
            return Some(Task::none());
        }
        // A deletion starts its own undo group, separate from typing.
        if !self.keep_vim_insert_group() {
            self.end_grouping_if_active();
        }
        if self.delete_selection_if_present() {
            return Some(self.scroll_to_cursor());
        }
        None
    }

    /// Handles Backspace key press.
    ///
    /// If there's a selection, deletes the selection. Otherwise, deletes the
    /// character before the cursor.
    ///
    /// # Returns
    ///
    /// A `Task<Message>` that scrolls to keep the cursor visible if selection was deleted
    pub(crate) fn handle_backspace(&mut self) -> Task<Message> {
        if let Some(task) = self.begin_deletion() {
            return task;
        }

        // A mouse click leaves a zero-length anchor in place so a following
        // drag can extend the selection (see `handle_enter`). Backspace must
        // clear it before moving the caret; otherwise the anchor is left
        // behind at the pre-edit position and a phantom one-character
        // selection appears next to the cursor, which the next Backspace or
        // Delete then eats instead of a single character.
        self.clear_selection();

        // Multi-cursor: process in descending document order
        let order = self.cursors.descending_order();

        for &idx in &order {
            let pos = self.cursors.as_slice()[idx].position;
            // Determine edit type for adjusting other cursors
            let edit_kind = if pos.1 > 0 {
                EditType::DeleteCharBack
            } else if pos.0 > 0 {
                let prev_line_len = self.buffer.line_len(pos.0 - 1);
                EditType::MergePrev { prev_line_len }
            } else {
                // At very start of document: nothing to delete
                continue;
            };
            let cmd = DeleteCharCommand::new(&self.buffer, pos.0, pos.1, pos);
            self.execute_at_cursor(idx, cmd, edit_kind);
        }

        self.finish_edit_operation();
        self.scroll_to_cursor()
    }

    /// Handles Delete key press.
    ///
    /// If there's a selection, deletes the selection. Otherwise, deletes the
    /// character after the cursor.
    ///
    /// # Returns
    ///
    /// A `Task<Message>` that scrolls to keep the cursor visible if selection was deleted
    pub(crate) fn handle_delete(&mut self) -> Task<Message> {
        if let Some(task) = self.begin_deletion() {
            return task;
        }

        // See the matching comment in `handle_backspace`: clear any
        // zero-length anchor left by a plain click before editing, so it
        // can't be mistaken for a real selection on a later edit.
        self.clear_selection();

        // Multi-cursor: process in descending document order
        let order = self.cursors.descending_order();

        for &idx in &order {
            let pos = self.cursors.as_slice()[idx].position;
            let line_len = self.buffer.line_len(pos.0);
            let edit_kind = if pos.1 < line_len {
                EditType::DeleteCharForward
            } else if pos.0 + 1 < self.buffer.line_count() {
                EditType::MergeNext { edit_line_len: line_len }
            } else {
                // At very end of document: nothing to delete
                continue;
            };
            let cmd =
                DeleteForwardCommand::new(&self.buffer, pos.0, pos.1, pos);
            self.execute_at_cursor(idx, cmd, edit_kind);
        }

        self.finish_edit_operation();
        Task::none()
    }

    /// Handles `Ctrl+Backspace`/`Ctrl+Delete` (`Alt` on macOS).
    ///
    /// With a selection, deletes the selection, like Backspace and Delete.
    /// Otherwise each cursor deletes up to the word boundary before it
    /// (`forward == false`) or after it (`forward == true`), see
    /// [`word`]. At a line boundary that joins the two lines.
    pub(crate) fn handle_delete_word(
        &mut self,
        forward: bool,
    ) -> Task<Message> {
        if let Some(task) = self.begin_deletion() {
            return task;
        }

        // Turn each word into a selection, then reuse the selection delete,
        // which already handles several cursors and the undo history.
        for cursor in self.cursors.as_mut_slice() {
            let start = cursor.position;
            cursor.position = if forward {
                word::word_right(&self.buffer, start)
            } else {
                word::word_left(&self.buffer, start)
            };
            cursor.anchor = (cursor.position != start).then_some(start);
        }
        self.cursors.sort_and_merge();

        if self.delete_selection_if_present() {
            self.scroll_to_cursor()
        } else {
            Task::none()
        }
    }

    /// Handles explicit selection deletion (Shift+Delete).
    ///
    /// Deletes the selected text if a selection exists.
    ///
    /// # Returns
    ///
    /// A `Task<Message>` that scrolls to keep the cursor visible
    pub(crate) fn handle_delete_selection(&mut self) -> Task<Message> {
        // End grouping on delete selection
        self.end_grouping_if_active();

        if self.delete_selection_if_present() {
            self.scroll_to_cursor()
        } else {
            Task::none()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_begin_deletion_ignores_unfocused_editor() {
        let mut editor = CodeEditor::new("hello", "py");
        editor.cursors.primary_mut().anchor = Some((0, 0));
        editor.cursors.primary_mut().position = (0, 5);

        assert!(editor.begin_deletion().is_some());
        assert_eq!(editor.buffer.line(0), "hello");
    }

    #[test]
    fn test_begin_deletion_deletes_selection_or_defers() {
        let mut editor = CodeEditor::new("hello", "py");
        editor.request_focus();
        editor.has_canvas_focus = true;
        editor.focus_locked = false;
        editor.cursors.primary_mut().anchor = Some((0, 0));
        editor.cursors.primary_mut().position = (0, 2);

        assert!(editor.begin_deletion().is_some());
        assert_eq!(editor.buffer.line(0), "llo");

        // Without a selection the caller does the deletion.
        assert!(editor.begin_deletion().is_none());
        assert_eq!(editor.buffer.line(0), "llo");
    }

    #[test]
    fn test_delete_selection_message() {
        let mut editor = CodeEditor::new("hello world", "py");
        editor.cursors.primary_mut().position = (0, 0);
        editor.cursors.primary_mut().anchor = Some((0, 0));
        editor.cursors.primary_mut().position = (0, 5);

        let _ = editor.update(&Message::DeleteSelection);
        assert_eq!(editor.buffer.line(0), " world");
        assert_eq!(editor.cursors.primary_position(), (0, 0));
        assert!(editor.cursors.primary().anchor.is_none());
        assert!(!editor.cursors.primary().has_selection());
    }

    #[test]
    fn test_delete_selection_multiline() {
        let mut editor = CodeEditor::new("line1\nline2\nline3", "py");
        editor.cursors.primary_mut().position = (0, 2);
        editor.cursors.primary_mut().anchor = Some((0, 2));
        editor.cursors.primary_mut().position = (2, 2);

        let _ = editor.update(&Message::DeleteSelection);
        assert_eq!(editor.buffer.line(0), "line3");
        assert_eq!(editor.cursors.primary_position(), (0, 2));
        assert!(editor.cursors.primary().anchor.is_none());
    }

    #[test]
    fn test_delete_selection_no_selection() {
        let mut editor = CodeEditor::new("hello world", "py");
        editor.cursors.primary_mut().position = (0, 5);

        let _ = editor.update(&Message::DeleteSelection);
        // Should do nothing if there's no selection
        assert_eq!(editor.buffer.line(0), "hello world");
        assert_eq!(editor.cursors.primary_position(), (0, 5));
    }

    #[test]
    fn test_delete_key_with_selection() {
        let mut editor = CodeEditor::new("hello world", "py");
        editor.focus_for_test();
        editor.cursors.primary_mut().anchor = Some((0, 0));
        editor.cursors.primary_mut().position = (0, 5);
        editor.cursors.primary_mut().position = (0, 5);

        let _ = editor.update(&Message::Delete);

        assert_eq!(editor.buffer.line(0), " world");
        assert_eq!(editor.cursors.primary_position(), (0, 0));
        assert!(editor.cursors.primary().anchor.is_none());
        assert!(!editor.cursors.primary().has_selection());
    }

    #[test]
    fn test_delete_key_without_selection() {
        let mut editor = CodeEditor::new("hello", "py");
        editor.focus_for_test();
        editor.cursors.primary_mut().position = (0, 0);

        let _ = editor.update(&Message::Delete);

        // Should delete the 'h'
        assert_eq!(editor.buffer.line(0), "ello");
        assert_eq!(editor.cursors.primary_position(), (0, 0));
    }

    #[test]
    fn test_backspace_with_selection() {
        let mut editor = CodeEditor::new("hello world", "py");
        editor.focus_for_test();
        editor.cursors.primary_mut().anchor = Some((0, 6));
        editor.cursors.primary_mut().position = (0, 11);
        editor.cursors.primary_mut().position = (0, 11);

        let _ = editor.update(&Message::Backspace);

        assert_eq!(editor.buffer.line(0), "hello ");
        assert_eq!(editor.cursors.primary_position(), (0, 6));
        assert!(editor.cursors.primary().anchor.is_none());
        assert!(!editor.cursors.primary().has_selection());
    }

    #[test]
    fn test_backspace_without_selection() {
        let mut editor = CodeEditor::new("hello", "py");
        editor.focus_for_test();
        editor.cursors.primary_mut().position = (0, 5);

        let _ = editor.update(&Message::Backspace);

        // Should delete the 'o'
        assert_eq!(editor.buffer.line(0), "hell");
        assert_eq!(editor.cursors.primary_position(), (0, 4));
    }

    #[test]
    fn test_delete_multiline_selection() {
        let mut editor = CodeEditor::new("line1\nline2\nline3", "py");
        editor.focus_for_test();
        editor.cursors.primary_mut().anchor = Some((0, 2));
        editor.cursors.primary_mut().position = (2, 2);
        editor.cursors.primary_mut().position = (2, 2);

        let _ = editor.update(&Message::Delete);

        assert_eq!(editor.buffer.line(0), "line3");
        assert_eq!(editor.cursors.primary_position(), (0, 2));
        assert!(editor.cursors.primary().anchor.is_none());
    }

    #[test]
    fn test_delete_word_back_and_forward() {
        let mut editor = CodeEditor::new("let foo_bar = 1;", "rs");
        editor.focus_for_test();
        editor.cursors.primary_mut().position = (0, 11);

        let _ = editor.update(&Message::DeleteWordBack);
        assert_eq!(editor.buffer.line(0), "let  = 1;");
        assert_eq!(editor.cursors.primary_position(), (0, 4));

        let _ = editor.update(&Message::DeleteWordForward);
        assert_eq!(editor.buffer.line(0), "let  1;");
        assert_eq!(editor.cursors.primary_position(), (0, 4));
        assert!(!editor.cursors.primary().has_selection());
    }

    #[test]
    fn test_delete_word_joins_lines_at_a_boundary() {
        let mut editor = CodeEditor::new("ab\ncd", "rs");
        editor.focus_for_test();
        editor.cursors.primary_mut().position = (1, 0);

        let _ = editor.update(&Message::DeleteWordBack);
        assert_eq!(editor.buffer.line(0), "abcd");
        assert_eq!(editor.cursors.primary_position(), (0, 2));

        let _ = editor.update(&Message::End(false));
        let _ = editor.update(&Message::DeleteWordForward);
        assert_eq!(editor.buffer.line(0), "abcd");

        let _ = editor.update(&Message::CtrlHome);
        let _ = editor.update(&Message::DeleteWordBack);
        assert_eq!(editor.buffer.line(0), "abcd");
    }

    #[test]
    fn test_delete_word_with_selection_deletes_only_the_selection() {
        let mut editor = CodeEditor::new("hello world", "rs");
        editor.focus_for_test();
        editor.cursors.primary_mut().anchor = Some((0, 1));
        editor.cursors.primary_mut().position = (0, 3);

        let _ = editor.update(&Message::DeleteWordBack);
        assert_eq!(editor.buffer.line(0), "hlo world");
        assert_eq!(editor.cursors.primary_position(), (0, 1));
    }

    #[test]
    fn test_delete_word_is_undone_in_one_step() {
        let mut editor = CodeEditor::new("alpha beta", "rs");
        editor.focus_for_test();
        editor.cursors.primary_mut().position = (0, 10);

        let _ = editor.update(&Message::DeleteWordBack);
        assert_eq!(editor.buffer.line(0), "alpha ");

        let _ = editor.update(&Message::Undo);
        assert_eq!(editor.buffer.line(0), "alpha beta");
    }

    #[test]
    fn test_delete_word_needs_focus() {
        let mut editor = CodeEditor::new("alpha beta", "rs");
        editor.cursors.primary_mut().position = (0, 10);

        let _ = editor.update(&Message::DeleteWordBack);
        assert_eq!(editor.buffer.line(0), "alpha beta");
    }
}
