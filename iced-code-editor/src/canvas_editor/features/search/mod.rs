//! Text search functionality for the code editor.
//!
//! This module provides efficient text search capabilities including:
//! - Case-sensitive and case-insensitive search
//! - Multiple match detection
//! - Position tracking for highlighting

pub(crate) mod dialog;
mod icons;
mod pattern;
pub(crate) mod shortcuts;
mod update;

use crate::buffer::TextBuffer;
use crate::canvas_editor::{CodeEditor, Message};
use iced::widget::Id;
use std::borrow::Cow;
use std::thread;

/// Represents a search match position in the buffer.
///
/// Contains the line and column position of a match.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SearchMatch {
    /// Line index (0-based)
    pub line: usize,
    /// Column index (0-based, UTF-8 character offset)
    pub col: usize,
}

/// Which field in the search dialog currently has focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchFocusedField {
    /// Search input field has focus
    Search,
    /// Replace input field has focus
    Replace,
}

/// Search state management.
///
/// Tracks the current search query, options, and results.
#[derive(Debug, Clone)]
pub struct SearchState {
    /// Current search query
    pub query: String,
    /// Text to replace with
    pub replace_with: String,
    /// Case-sensitive search flag
    pub case_sensitive: bool,
    /// Match whole identifiers only.
    pub whole_word: bool,
    /// Interpret the query as a regular expression.
    pub use_regex: bool,
    /// Expand both inputs into multiline editors.
    pub multiline: bool,
    /// Multiline search input content.
    pub search_content: iced::widget::text_editor::Content,
    /// Multiline replacement input content.
    pub replace_content: iced::widget::text_editor::Content,
    /// Invalid regular expression message, if any.
    pub pattern_error: Option<String>,
    details: Vec<pattern::MatchDetail>,
    /// Whether the search dialog is visible
    pub is_open: bool,
    /// Whether replace mode is active (true) or just search (false)
    pub is_replace_mode: bool,
    /// List of all matches found
    pub matches: Vec<SearchMatch>,
    /// Index of the currently selected match
    pub current_match_index: Option<usize>,
    /// ID for the search text input (for focus management)
    pub search_input_id: Id,
    /// ID for the replace text input (for focus management)
    pub replace_input_id: Id,
    /// Which field currently has focus (for Tab navigation)
    pub focused_field: SearchFocusedField,
    /// Buffer line count represented by `matches`.
    buffer_line_count: usize,
}

impl Default for SearchState {
    fn default() -> Self {
        Self {
            query: String::new(),
            replace_with: String::new(),
            case_sensitive: false,
            whole_word: false,
            use_regex: false,
            multiline: false,
            search_content: iced::widget::text_editor::Content::new(),
            replace_content: iced::widget::text_editor::Content::new(),
            pattern_error: None,
            details: Vec::new(),
            is_open: false,
            is_replace_mode: false,
            matches: Vec::new(),
            current_match_index: None,
            search_input_id: Id::unique(),
            replace_input_id: Id::unique(),
            focused_field: SearchFocusedField::Search,
            buffer_line_count: 0,
        }
    }
}

impl SearchState {
    /// Creates a new search state.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Opens the search dialog in search-only mode.
    pub fn open_search(&mut self) {
        self.is_open = true;
        self.is_replace_mode = false;
        self.focused_field = SearchFocusedField::Search;
    }

    /// Opens the search dialog in search-and-replace mode.
    pub fn open_replace(&mut self) {
        self.is_open = true;
        self.is_replace_mode = true;
        self.focused_field = SearchFocusedField::Search;
    }

    /// Closes the search dialog.
    pub fn close(&mut self) {
        self.is_open = false;
    }

    /// Cycles focus to the next field (Tab).
    pub fn focus_next_field(&mut self) {
        if self.is_replace_mode {
            self.focused_field = match self.focused_field {
                SearchFocusedField::Search => SearchFocusedField::Replace,
                SearchFocusedField::Replace => SearchFocusedField::Search,
            };
        }
        // In search-only mode, do nothing
    }

    /// Cycles focus to the previous field (Shift+Tab).
    pub fn focus_previous_field(&mut self) {
        if self.is_replace_mode {
            self.focused_field = match self.focused_field {
                SearchFocusedField::Search => SearchFocusedField::Replace,
                SearchFocusedField::Replace => SearchFocusedField::Search,
            };
        }
        // In search-only mode, do nothing
    }

    /// Updates the search query and triggers a new search.
    pub fn set_query(&mut self, query: String, buffer: &TextBuffer) {
        if self.search_content.text() != query {
            self.search_content =
                iced::widget::text_editor::Content::with_text(&query);
        }
        self.query = query;
        self.update_matches(buffer);
    }

    /// Updates the replace text.
    pub fn set_replace_with(&mut self, replace_with: String) {
        if self.replace_content.text() != replace_with {
            self.replace_content =
                iced::widget::text_editor::Content::with_text(&replace_with);
        }
        if !self.use_regex {
            for detail in &mut self.details {
                detail.replacement.clone_from(&replace_with);
            }
        }
        self.replace_with = replace_with;
    }

    /// Toggles case sensitivity and re-runs the search.
    pub fn toggle_case_sensitive(&mut self, buffer: &TextBuffer) {
        self.case_sensitive = !self.case_sensitive;
        self.update_matches(buffer);
    }

    /// Returns `true` when the query needs the pattern engine
    /// ([`pattern::find`]) rather than the plain per-line substring scan:
    /// whole-word or regex mode, or a query spanning several lines.
    pub(crate) fn uses_pattern_engine(&self) -> bool {
        self.whole_word || self.use_regex || self.query.contains('\n')
    }

    /// Updates the matches list based on current query and options.
    pub fn update_matches(&mut self, buffer: &TextBuffer) {
        self.pattern_error = None;
        if self.uses_pattern_engine() {
            match pattern::find(self, buffer, Some(MAX_MATCHES)) {
                Ok(details) => {
                    self.matches =
                        details.iter().map(|item| item.start).collect();
                    self.details = details;
                }
                Err(error) => {
                    self.matches.clear();
                    self.details.clear();
                    self.pattern_error = Some(error);
                }
            }
        } else {
            self.details.clear();
            self.matches = find_matches(
                buffer,
                &self.query,
                self.case_sensitive,
                Some(MAX_MATCHES),
            );
        }
        self.buffer_line_count = buffer.line_count();

        // Update current match index
        if self.matches.is_empty() {
            self.current_match_index = None;
        } else if self.current_match_index.is_none() {
            self.current_match_index = Some(0);
        } else if let Some(idx) = self.current_match_index {
            // Clamp to valid range
            if idx >= self.matches.len() {
                self.current_match_index =
                    Some(self.matches.len().saturating_sub(1));
            }
        }
    }

    /// Refreshes only the logical-line range affected by an editor operation.
    ///
    /// Search queries are matched independently within each line, so unchanged
    /// lines retain their results. Matches after inserted or removed lines only
    /// need their logical line number shifted.
    pub(crate) fn update_matches_after_edit(
        &mut self,
        buffer: &TextBuffer,
        start_line: usize,
        old_end_exclusive: usize,
    ) {
        if self.query.is_empty()
            || self.buffer_line_count == 0
            || self.uses_pattern_engine()
        {
            self.update_matches(buffer);
            return;
        }

        let old_line_count = self.buffer_line_count;
        let new_line_count = buffer.line_count();
        let start_line = start_line.min(old_line_count).min(new_line_count);
        let old_end_exclusive =
            old_end_exclusive.min(old_line_count).max(start_line);
        let new_end_exclusive = if new_line_count >= old_line_count {
            old_end_exclusive
                .saturating_add(new_line_count - old_line_count)
                .min(new_line_count)
        } else {
            old_end_exclusive
                .saturating_sub(old_line_count - new_line_count)
                .max(start_line)
                .min(new_line_count)
        };

        let replace_start =
            self.matches.partition_point(|item| item.line < start_line);
        let replace_end =
            self.matches.partition_point(|item| item.line < old_end_exclusive);
        let replacement = find_matches_in_range(
            buffer,
            &self.query,
            self.case_sensitive,
            start_line,
            new_end_exclusive,
            Some(MAX_MATCHES),
        );
        let replacement_len = replacement.len();

        self.matches.splice(replace_start..replace_end, replacement);
        let shifted_suffix_start = replace_start + replacement_len;
        for item in &mut self.matches[shifted_suffix_start..] {
            item.line = if new_line_count >= old_line_count {
                item.line.saturating_add(new_line_count - old_line_count)
            } else {
                item.line.saturating_sub(old_line_count - new_line_count)
            };
        }
        self.matches.truncate(MAX_MATCHES);
        self.buffer_line_count = new_line_count;

        // Clamp the current index, mirroring `update_matches`: the edit may
        // have shrunk the match list without emptying it, leaving a stale
        // index past the end that would make `current_match()` return `None`
        // despite matches still existing.
        if self.matches.is_empty() {
            self.current_match_index = None;
        } else if let Some(idx) = self.current_match_index
            && idx >= self.matches.len()
        {
            self.current_match_index = Some(self.matches.len() - 1);
        }
    }

    /// Moves to the next match (circular).
    pub fn next_match(&mut self) {
        if self.matches.is_empty() {
            return;
        }

        self.current_match_index = Some(match self.current_match_index {
            Some(idx) => {
                if idx + 1 >= self.matches.len() {
                    0 // Wrap to first
                } else {
                    idx + 1
                }
            }
            None => 0,
        });
    }

    /// Moves to the previous match (circular).
    pub fn previous_match(&mut self) {
        if self.matches.is_empty() {
            return;
        }

        self.current_match_index = Some(match self.current_match_index {
            Some(idx) => {
                if idx == 0 {
                    self.matches.len() - 1 // Wrap to last
                } else {
                    idx - 1
                }
            }
            None => self.matches.len() - 1,
        });
    }

    /// Returns the current match position if available.
    #[must_use]
    pub fn current_match(&self) -> Option<SearchMatch> {
        self.current_match_index.and_then(|idx| self.matches.get(idx).copied())
    }

    /// Returns the number of matches found.
    #[must_use]
    pub fn match_count(&self) -> usize {
        self.matches.len()
    }

    /// Selects the search match identified by a manually positioned cursor or
    /// selection.
    ///
    /// An exact single-line selection takes precedence over the active cursor
    /// endpoint. A cursor on either boundary of a match counts as being on that
    /// match so a selection ending immediately after the query is recognised.
    /// Otherwise, the closest match on the cursor's logical line is selected.
    /// If that line has no matches, the current match remains unchanged.
    ///
    /// Returns `true` when the current match index changed.
    pub fn select_match_at_cursor(
        &mut self,
        cursor: (usize, usize),
        selection: Option<((usize, usize), (usize, usize))>,
    ) -> bool {
        if self.matches.is_empty() || self.query.is_empty() {
            return false;
        }

        let exact_selection_index = selection.and_then(|(start, end)| {
            self.matches_on_line(start.0).find(|&index| {
                let match_item = self.matches[index];
                (match_item.line, match_item.col) == start
                    && self.match_end(match_item) == end
            })
        });
        let containing_index = self.details.iter().position(|detail| {
            (detail.start.line, detail.start.col) <= cursor
                && cursor <= detail.end
        });
        let cursor_index =
            exact_selection_index.or(containing_index).or_else(|| {
                let line_matches = self.matches_on_line(cursor.0);
                line_matches
                    .clone()
                    .find(|&index| {
                        let match_item = self.matches[index];
                        (match_item.col..=self.match_end(match_item).1)
                            .contains(&cursor.1)
                    })
                    .or_else(|| {
                        line_matches.min_by_key(|&index| {
                            let match_item = self.matches[index];
                            let match_end = self.match_end(match_item).1;
                            if cursor.1 < match_item.col {
                                match_item.col - cursor.1
                            } else {
                                cursor.1.saturating_sub(match_end)
                            }
                        })
                    })
            });

        let Some(index) = cursor_index else {
            return false;
        };
        if self.current_match_index == Some(index) {
            return false;
        }

        self.current_match_index = Some(index);
        true
    }

    /// Returns the logical end of a match, including multiline patterns.
    pub(crate) fn match_end(&self, item: SearchMatch) -> (usize, usize) {
        self.details
            .binary_search_by_key(&(item.line, item.col), |detail| {
                (detail.start.line, detail.start.col)
            })
            .ok()
            .map(|index| self.details[index].end)
            .unwrap_or((item.line, item.col + self.query.chars().count()))
    }

    pub(crate) fn replacement(&self, item: SearchMatch) -> (usize, String) {
        self.details
            .binary_search_by_key(&(item.line, item.col), |detail| {
                (detail.start.line, detail.start.col)
            })
            .ok()
            .map(|index| {
                (
                    self.details[index].len,
                    self.details[index].replacement.clone(),
                )
            })
            .unwrap_or((self.query.chars().count(), self.replace_with.clone()))
    }

    /// Returns the indices of matches on one logical line.
    fn matches_on_line(&self, line: usize) -> std::ops::Range<usize> {
        let start = self.matches.partition_point(|item| item.line < line);
        let end = self.matches.partition_point(|item| item.line <= line);
        start..end
    }

    /// Selects the match closest to the given cursor position.
    ///
    /// This is useful after buffer modifications to maintain context.
    /// If no matches exist, sets current_match_index to None.
    pub fn select_match_near_cursor(&mut self, cursor: (usize, usize)) {
        if self.matches.is_empty() {
            self.current_match_index = None;
            return;
        }

        let (cursor_line, cursor_col) = cursor;
        let insertion = self.matches.partition_point(|item| {
            (item.line, item.col) < (cursor_line, cursor_col)
        });
        let mut left = insertion.checked_sub(1);
        let mut right = (insertion < self.matches.len()).then_some(insertion);
        let mut closest_index = insertion.min(self.matches.len() - 1);
        let mut closest_distance = usize::MAX;

        while left.is_some() || right.is_some() {
            let left_line_distance = left.map_or(usize::MAX, |index| {
                self.matches[index]
                    .line
                    .abs_diff(cursor_line)
                    .saturating_mul(1000)
            });
            let right_line_distance = right.map_or(usize::MAX, |index| {
                self.matches[index]
                    .line
                    .abs_diff(cursor_line)
                    .saturating_mul(1000)
            });

            if left_line_distance.min(right_line_distance) > closest_distance {
                break;
            }

            let index = match (left, right) {
                (Some(index), Some(_))
                    if left_line_distance <= right_line_distance =>
                {
                    left = index.checked_sub(1);
                    index
                }
                (_, Some(index)) => {
                    right =
                        (index + 1 < self.matches.len()).then_some(index + 1);
                    index
                }
                (Some(index), None) => {
                    left = index.checked_sub(1);
                    index
                }
                (None, None) => break,
            };
            let item = self.matches[index];
            let distance = item
                .line
                .abs_diff(cursor_line)
                .saturating_mul(1000)
                .saturating_add(item.col.abs_diff(cursor_col));
            if distance < closest_distance {
                closest_distance = distance;
                closest_index = index;
                if distance == 0 {
                    break;
                }
            }
        }

        self.current_match_index = Some(closest_index);
    }
}

/// Finds all matches of a query in the text buffer.
///
/// # Arguments
///
/// * `buffer` - The text buffer to search in
/// * `query` - The search string
/// * `case_sensitive` - Whether to perform case-sensitive search
/// * `limit` - Optional maximum number of matches to return
///
/// # Returns
///
/// A vector of all match positions found
#[must_use]
pub fn find_matches(
    buffer: &TextBuffer,
    query: &str,
    case_sensitive: bool,
    limit: Option<usize>,
) -> Vec<SearchMatch> {
    if query.is_empty() {
        return Vec::new();
    }

    let line_count = buffer.line_count();

    // Use parallel search for larger files
    // Threshold can be tuned, but PARALLEL_SEARCH_THRESHOLD lines is a reasonable start to offset thread creation overhead
    if line_count > PARALLEL_SEARCH_THRESHOLD {
        let num_threads =
            std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);

        if num_threads > 1 {
            let chunk_size = line_count.div_ceil(num_threads);

            return thread::scope(|s| {
                let mut handles = Vec::with_capacity(num_threads);

                for i in 0..num_threads {
                    let start = i * chunk_size;
                    let end = (start + chunk_size).min(line_count);

                    if start >= end {
                        break;
                    }

                    handles.push(s.spawn(move || {
                        find_matches_in_range(
                            buffer,
                            query,
                            case_sensitive,
                            start,
                            end,
                            limit,
                        )
                    }));
                }

                let mut matches = Vec::new();
                for handle in handles {
                    if let Ok(mut chunk_matches) = handle.join() {
                        matches.append(&mut chunk_matches);
                        if let Some(l) = limit
                            && matches.len() >= l
                        {
                            matches.truncate(l);
                            break;
                        }
                    }
                }
                matches
            });
        }
    }

    find_matches_in_range(buffer, query, case_sensitive, 0, line_count, limit)
}

/// Threshold for line count to trigger parallel search.
const PARALLEL_SEARCH_THRESHOLD: usize = 1000;

/// Maximum number of matches to return to prevent UI performance issues.
pub const MAX_MATCHES: usize = 10_000;

/// Returns the range of matches that fall within the specified logical line range (inclusive).
///
/// This function uses binary search to efficiently find the starting match
/// and iterates to find the end match, avoiding full iteration of the matches vector.
pub fn get_visible_match_range(
    matches: &[SearchMatch],
    min_logical_line: usize,
    max_logical_line: usize,
) -> std::ops::Range<usize> {
    if matches.is_empty() {
        return 0..0;
    }

    // Find the first match that is on or after min_logical_line
    let start_idx = matches.partition_point(|m| m.line < min_logical_line);

    // Find the end index (exclusive)
    // We start searching from start_idx since we know everything before is < min_logical_line
    let mut end_idx = start_idx;
    for match_item in matches.iter().skip(start_idx) {
        if match_item.line > max_logical_line {
            break;
        }
        end_idx += 1;
    }

    start_idx..end_idx
}

fn find_matches_in_range(
    buffer: &TextBuffer,
    query: &str,
    case_sensitive: bool,
    start_line: usize,
    end_line: usize,
    limit: Option<usize>,
) -> Vec<SearchMatch> {
    let mut matches = Vec::new();
    let search_query = if case_sensitive {
        Cow::Borrowed(query)
    } else {
        Cow::Owned(query.to_lowercase())
    };

    for line_idx in start_line..end_line {
        // Stop if we have enough matches
        if let Some(l) = limit
            && matches.len() >= l
        {
            break;
        }

        let line = buffer.line(line_idx);

        // Optimization: skip lines shorter than query
        if line.len() < query.len() {
            continue;
        }

        if case_sensitive {
            find_matches_case_sensitive(
                line,
                search_query.as_ref(),
                line_idx,
                &mut matches,
            );
        } else {
            find_matches_case_insensitive(
                line,
                search_query.as_ref(),
                line_idx,
                &mut matches,
            );
        }
    }

    matches
}

/// Appends every case-sensitive occurrence of `search_query` in `line` to `matches`.
///
/// The searched string is `line` itself, so byte offsets from `str::find`
/// always land on `line`'s own character boundaries and can be converted to
/// a character column directly.
fn find_matches_case_sensitive(
    line: &str,
    search_query: &str,
    line_idx: usize,
    matches: &mut Vec<SearchMatch>,
) {
    let mut start_pos = 0;
    while let Some(relative_pos) = line[start_pos..].find(search_query) {
        let absolute_pos = start_pos + relative_pos;
        let col = line[..absolute_pos].chars().count();
        matches.push(SearchMatch { line: line_idx, col });
        start_pos = absolute_pos + search_query.len();
    }
}

/// Appends every case-insensitive occurrence of `search_query` (already
/// lowercased) in `line` to `matches`.
///
/// `to_lowercase()` can change both the byte *and* character length of a
/// character (e.g. 'İ' U+0130 becomes "i" + a combining dot above, one
/// character turning into two), so a byte offset found in the lowercased
/// line cannot be converted to a column by re-slicing the original line —
/// that silently drifts once such a character precedes the match. Instead,
/// `boundaries` records, for every original character, the byte offset at
/// which its lowercased form starts in the lowercased line, so a match's
/// byte offset maps back to the original character it belongs to.
fn find_matches_case_insensitive(
    line: &str,
    search_query: &str,
    line_idx: usize,
    matches: &mut Vec<SearchMatch>,
) {
    // ASCII text lowercases one byte to one byte, so byte offset == char
    // offset == column and no boundary table is needed. This is the common
    // case, so skip the per-line `Vec` allocation below for it.
    if line.is_ascii() {
        let search_line = line.to_ascii_lowercase();
        let mut start_pos = 0;
        while let Some(relative_pos) =
            search_line[start_pos..].find(search_query)
        {
            let absolute_pos = start_pos + relative_pos;
            matches.push(SearchMatch { line: line_idx, col: absolute_pos });
            start_pos = absolute_pos + search_query.len();
        }
        return;
    }

    let mut search_line = String::with_capacity(line.len());
    let mut boundaries: Vec<(usize, usize)> =
        Vec::with_capacity(line.len() + 1);
    for (char_idx, ch) in line.chars().enumerate() {
        boundaries.push((search_line.len(), char_idx));
        for lower_ch in ch.to_lowercase() {
            search_line.push(lower_ch);
        }
    }
    boundaries.push((search_line.len(), line.chars().count()));

    let mut start_pos = 0;
    while let Some(relative_pos) = search_line[start_pos..].find(search_query) {
        let absolute_pos = start_pos + relative_pos;
        let col = match boundaries
            .binary_search_by_key(&absolute_pos, |&(byte, _)| byte)
        {
            Ok(idx) => boundaries[idx].1,
            Err(idx) => boundaries[idx.saturating_sub(1)].1,
        };
        matches.push(SearchMatch { line: line_idx, col });
        start_pos = absolute_pos + search_query.len();
    }
}

impl CodeEditor {
    /// Refreshes search matches after buffer modification.
    ///
    /// Should be called after any operation that modifies the buffer.
    /// If search is active, recalculates only the affected logical lines and
    /// selects the match closest to the current cursor position.
    pub(crate) fn refresh_search_matches_if_needed(&mut self) {
        if self.search_matches_visible() && !self.search_state.query.is_empty()
        {
            let start_line = self.pre_edit_line.saturating_sub(1);
            let old_end_exclusive = self.pre_edit_last_line.saturating_add(2);
            self.search_state.update_matches_after_edit(
                &self.buffer,
                start_line,
                old_end_exclusive,
            );

            // Select match closest to cursor to maintain context
            self.search_state
                .select_match_near_cursor(self.cursors.primary_position());
        }
    }

    pub(crate) fn search_matches_visible(&self) -> bool {
        self.search_state.is_open
            || (self.vim_enabled && self.vim_state.last_search().is_some())
    }

    /// Returns whether the search dialog is currently open.
    ///
    /// Both [`Self::open_search_dialog`] and
    /// [`Self::open_search_replace_dialog`] open it; only
    /// [`Self::close_search_dialog`] closes it. A host driving the dialog from
    /// its own toolbar needs this to keep that button's pressed state in sync
    /// with the dialog the user may also have opened by keyboard.
    ///
    /// # Returns
    ///
    /// `true` while the dialog is shown, `false` otherwise
    ///
    /// # Example
    ///
    /// ```
    /// use iced_code_editor::CodeEditor;
    ///
    /// let mut editor = CodeEditor::new("fn main() {}", "rs");
    /// assert!(!editor.is_search_open());
    ///
    /// let _task = editor.open_search_dialog();
    /// assert!(editor.is_search_open());
    /// ```
    #[must_use]
    pub fn is_search_open(&self) -> bool {
        self.search_state.is_open
    }

    /// Opens the search dialog programmatically.
    ///
    /// This is useful when wiring your own UI button instead of relying on
    /// keyboard shortcuts.
    ///
    /// # Returns
    ///
    /// A `Task<Message>` that focuses the search input.
    ///
    /// # Example
    ///
    /// ```
    /// use iced_code_editor::CodeEditor;
    ///
    /// let mut editor = CodeEditor::new("fn main() {}", "rs");
    ///
    /// // Returned to the host's `update`, the task focuses the query field.
    /// let _task = editor.open_search_dialog();
    ///
    /// assert!(editor.is_search_open());
    /// ```
    pub fn open_search_dialog(&mut self) -> iced::Task<Message> {
        self.update(&Message::OpenSearch)
    }

    /// Opens the search-and-replace dialog programmatically.
    ///
    /// This is useful when wiring your own UI button instead of relying on
    /// keyboard shortcuts.
    ///
    /// # Returns
    ///
    /// A `Task<Message>` that focuses the search input.
    ///
    /// # Example
    ///
    /// ```
    /// use iced_code_editor::CodeEditor;
    ///
    /// let mut editor = CodeEditor::new("fn main() {}", "rs");
    ///
    /// // Same dialog as `open_search_dialog`, with the replace row shown.
    /// let _task = editor.open_search_replace_dialog();
    ///
    /// assert!(editor.is_search_open());
    /// ```
    pub fn open_search_replace_dialog(&mut self) -> iced::Task<Message> {
        self.update(&Message::OpenSearchReplace)
    }

    /// Closes the search dialog programmatically.
    ///
    /// # Returns
    ///
    /// A `Task<Message>` for any follow-up UI work.
    ///
    /// # Example
    ///
    /// ```
    /// use iced_code_editor::CodeEditor;
    ///
    /// let mut editor = CodeEditor::new("fn main() {}", "rs");
    /// let _task = editor.open_search_dialog();
    ///
    /// let _task = editor.close_search_dialog();
    ///
    /// assert!(!editor.is_search_open());
    /// ```
    pub fn close_search_dialog(&mut self) -> iced::Task<Message> {
        self.update(&Message::CloseSearch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_uses_pattern_engine_for_word_regex_or_multiline_queries() {
        let mut state = SearchState::new();
        state.query = "foo".to_owned();
        assert!(!state.uses_pattern_engine());

        state.whole_word = true;
        assert!(state.uses_pattern_engine());
        state.whole_word = false;

        state.use_regex = true;
        assert!(state.uses_pattern_engine());
        state.use_regex = false;

        state.query = "foo\nbar".to_owned();
        assert!(state.uses_pattern_engine());
    }

    #[test]
    fn test_find_matches_case_sensitive() {
        let buffer = TextBuffer::new("Hello World\nhello world");
        let matches = find_matches(&buffer, "hello", true, None);

        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].line, 1);
        assert_eq!(matches[0].col, 0);
    }

    #[test]
    fn test_find_matches_case_insensitive() {
        let buffer = TextBuffer::new("Hello World\nhello world");
        let matches = find_matches(&buffer, "hello", false, None);

        assert_eq!(matches.len(), 2);
        assert_eq!(matches[0].line, 0);
        assert_eq!(matches[0].col, 0);
        assert_eq!(matches[1].line, 1);
        assert_eq!(matches[1].col, 0);
    }

    #[test]
    fn test_find_matches_case_insensitive_unicode_length_changing() {
        // 'İ' (U+0130) lowercases to "i" + a combining dot above (U+0307):
        // one character becomes two. Searching for "tanbul" still matches
        // (the combining mark only affects the leading "İ"/"i"), which lets
        // us check that the reported column is computed against the
        // *original* line ("İstanbul": İ=0, s=1, t=2) rather than drifting
        // by the length the lowercased prefix gained.
        let buffer = TextBuffer::new("İstanbul");
        let matches = find_matches(&buffer, "tanbul", false, None);

        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].line, 0);
        assert_eq!(matches[0].col, 2);
    }

    #[test]
    fn test_find_matches_case_insensitive_unicode_match_starts_after_expansion()
    {
        // The character whose lowercase form changes length ('İ') sits right
        // before the match itself, so the reported column must point at the
        // first lowercased character of the match, not the lowercased 'İ'.
        let buffer = TextBuffer::new("İSTANBUL");
        let matches = find_matches(&buffer, "istanbul", false, None);

        // "İstanbul".to_lowercase() is "i\u{307}stanbul" (combining dot),
        // which does not literally contain "istanbul" — so there is no match.
        // This documents that behavior rather than assuming a match exists.
        assert!(matches.is_empty());
    }

    #[test]
    fn test_find_matches_case_insensitive_unicode_byte_shrinking() {
        // 'ẞ' (U+1E9E, capital sharp S) lowercases to 'ß' — same character
        // count, but fewer bytes (3 -> 2). This exercises the opposite
        // direction of length change from the 'İ' case above.
        let buffer = TextBuffer::new("StraẞE");
        let matches = find_matches(&buffer, "e", false, None);

        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].col, 5);
    }

    #[test]
    fn test_find_matches_multiple_occurrences() {
        let buffer = TextBuffer::new("foo bar foo baz foo");
        let matches = find_matches(&buffer, "foo", false, None);

        assert_eq!(matches.len(), 3);
        assert_eq!(matches[0].col, 0);
        assert_eq!(matches[1].col, 8);
        assert_eq!(matches[2].col, 16);
    }

    #[test]
    fn test_find_matches_multiline() {
        let buffer = TextBuffer::new("line1\nfoo\nline3\nfoo");
        let matches = find_matches(&buffer, "foo", false, None);

        assert_eq!(matches.len(), 2);
        assert_eq!(matches[0].line, 1);
        assert_eq!(matches[1].line, 3);
    }

    #[test]
    fn test_find_matches_empty_query() {
        let buffer = TextBuffer::new("Hello World");
        let matches = find_matches(&buffer, "", false, None);

        assert_eq!(matches.len(), 0);
    }

    #[test]
    fn test_find_matches_no_results() {
        let buffer = TextBuffer::new("Hello World");
        let matches = find_matches(&buffer, "xyz", false, None);

        assert_eq!(matches.len(), 0);
    }

    #[test]
    fn test_search_state_navigation() {
        let buffer = TextBuffer::new("foo bar foo baz foo");
        let mut state = SearchState::new();
        state.set_query("foo".to_string(), &buffer);

        assert_eq!(state.match_count(), 3);
        assert_eq!(state.current_match_index, Some(0));

        state.next_match();
        assert_eq!(state.current_match_index, Some(1));

        state.next_match();
        assert_eq!(state.current_match_index, Some(2));

        // Test wrap-around
        state.next_match();
        assert_eq!(state.current_match_index, Some(0));

        // Test previous
        state.previous_match();
        assert_eq!(state.current_match_index, Some(2));
    }

    #[test]
    fn test_select_match_near_cursor_uses_sorted_candidates() {
        let buffer = TextBuffer::new("foo\nnone\nfoo bar foo\nnone\nfoo");
        let mut state = SearchState::new();
        state.set_query("foo".to_string(), &buffer);

        state.select_match_near_cursor((2, 7));
        assert_eq!(state.current_match_index, Some(2));
        assert_eq!(
            state.current_match(),
            Some(SearchMatch { line: 2, col: 8 })
        );

        state.select_match_near_cursor((4, 0));
        assert_eq!(
            state.current_match(),
            Some(SearchMatch { line: 4, col: 0 })
        );
    }

    #[test]
    fn test_search_state_toggle_case() {
        let buffer = TextBuffer::new("Hello hello");
        let mut state = SearchState::new();
        state.set_query("hello".to_string(), &buffer);

        assert_eq!(state.match_count(), 2);

        state.toggle_case_sensitive(&buffer);
        assert_eq!(state.match_count(), 1);

        state.toggle_case_sensitive(&buffer);
        assert_eq!(state.match_count(), 2);
    }

    #[test]
    fn test_incremental_match_update_replaces_only_affected_lines() {
        let mut buffer = TextBuffer::new("foo\nfoo\nfoo");
        let mut state = SearchState::new();
        state.set_query("foo".to_string(), &buffer);

        buffer.insert_char(1, 1, 'x');
        state.update_matches_after_edit(&buffer, 1, 2);

        assert_eq!(
            state.matches,
            vec![
                SearchMatch { line: 0, col: 0 },
                SearchMatch { line: 2, col: 0 },
            ]
        );
    }

    #[test]
    fn test_incremental_match_update_shifts_suffix_after_newline() {
        let mut buffer = TextBuffer::new("foo\nbar\nfoo");
        let mut state = SearchState::new();
        state.set_query("foo".to_string(), &buffer);

        buffer.insert_newline(0, 0);
        state.update_matches_after_edit(&buffer, 0, 2);

        assert_eq!(
            state.matches,
            vec![
                SearchMatch { line: 1, col: 0 },
                SearchMatch { line: 3, col: 0 },
            ]
        );
    }

    #[test]
    fn test_incremental_match_update_clamps_index_when_list_shrinks() {
        // Regression: `current_match_index` was only reset when the match
        // list became fully empty. When an edit shrinks it without emptying
        // it, a stale index past the end made `current_match()` return
        // `None` even though matches still exist.
        let mut buffer = TextBuffer::new("foo\nfoo\nfoo");
        let mut state = SearchState::new();
        state.set_query("foo".to_string(), &buffer);
        assert_eq!(state.matches.len(), 3);
        state.current_match_index = Some(2);

        // Line 2's "foo" is edited away; only two matches remain.
        buffer.replace_range(2, 0, 3, "bar");
        state.update_matches_after_edit(&buffer, 2, 3);

        assert_eq!(state.matches.len(), 2);
        assert_eq!(state.current_match_index, Some(1));
        assert_eq!(
            state.current_match(),
            Some(SearchMatch { line: 1, col: 0 })
        );
    }

    #[test]
    fn test_find_matches_large_buffer_parallel() {
        // Create a buffer with PARALLEL_SEARCH_THRESHOLD * 2 lines (triggers parallel path)
        let mut content = String::new();
        let num_lines = PARALLEL_SEARCH_THRESHOLD * 2;
        for i in 0..num_lines {
            content.push_str(&format!("line {} foo\n", i));
        }
        let buffer = TextBuffer::new(&content);

        let matches = find_matches(&buffer, "foo", false, None);

        assert_eq!(matches.len(), num_lines);
        assert_eq!(matches[0].line, 0);
        assert_eq!(matches[num_lines - 1].line, num_lines - 1);

        // Verify order is preserved (important!)
        for (i, m) in matches.iter().enumerate() {
            assert_eq!(m.line, i);
        }
    }

    #[test]
    fn test_find_matches_limit() {
        // Create a buffer with more than MAX_MATCHES (10,000) matches
        // We'll put 11,000 "foo"s, one per line
        let mut content = String::new();
        for _ in 0..11_000 {
            content.push_str("foo\n");
        }
        let buffer = TextBuffer::new(&content);

        let matches = find_matches(&buffer, "foo", false, Some(MAX_MATCHES));

        // Should be capped at MAX_MATCHES
        assert_eq!(matches.len(), MAX_MATCHES);
    }

    #[test]
    fn test_get_visible_match_range() {
        let matches = vec![
            SearchMatch { line: 1, col: 0 },
            SearchMatch { line: 2, col: 0 },
            SearchMatch { line: 5, col: 0 },
            SearchMatch { line: 5, col: 5 },
            SearchMatch { line: 10, col: 0 },
        ];

        // All visible
        assert_eq!(get_visible_match_range(&matches, 0, 15), 0..5);

        // None visible (before)
        assert_eq!(get_visible_match_range(&matches, 0, 0), 0..0);

        // None visible (after)
        assert_eq!(get_visible_match_range(&matches, 11, 20), 5..5);

        // None visible (middle gap)
        assert_eq!(get_visible_match_range(&matches, 3, 4), 2..2);

        // Partial visible (start)
        assert_eq!(get_visible_match_range(&matches, 2, 10), 1..5);

        // Partial visible (end)
        assert_eq!(get_visible_match_range(&matches, 0, 4), 0..2);

        // Partial visible (middle)
        assert_eq!(get_visible_match_range(&matches, 2, 5), 1..4);

        // Exact match line
        assert_eq!(get_visible_match_range(&matches, 5, 5), 2..4);
    }

    #[test]
    fn test_get_visible_match_range_empty() {
        let matches = vec![];
        assert_eq!(get_visible_match_range(&matches, 0, 100), 0..0);
    }

    #[test]
    fn test_is_search_open_tracks_both_ways_of_opening_the_dialog() {
        let mut editor = CodeEditor::new("fn main() {}", "rs");
        assert!(!editor.is_search_open());

        let _task = editor.open_search_dialog();
        assert!(editor.is_search_open());

        let _task = editor.close_search_dialog();
        assert!(!editor.is_search_open());

        // The replace dialog is the same dialog with one more row, so the
        // predicate must report it as open too.
        let _task = editor.open_search_replace_dialog();
        assert!(editor.is_search_open());
    }
}

#[cfg(test)]
mod advanced_state_tests {
    use super::*;

    #[test]
    fn clearing_or_disabling_regex_discards_errors_and_stale_match_ranges() {
        let buffer = TextBuffer::new("aaa [");
        let mut state = SearchState::new();
        state.use_regex = true;
        state.set_query("a+".into(), &buffer);
        assert_eq!(state.match_end(state.matches[0]), (0, 3));
        state.set_query("[".into(), &buffer);
        assert!(state.pattern_error.is_some());
        assert!(state.matches.is_empty());
        assert_eq!(state.current_match_index, None);
        state.use_regex = false;
        state.update_matches(&buffer);
        assert!(state.pattern_error.is_none());
        assert_eq!(state.match_end(state.matches[0]), (0, 5));
        state.set_query(String::new(), &buffer);
        assert!(state.matches.is_empty());
        assert!(state.search_content.text().is_empty());
    }

    #[test]
    fn multiline_selection_tracks_actual_range_and_cursor_inside_later_line() {
        let buffer = TextBuffer::new("xa\nb ya\nb");
        let mut state = SearchState::new();
        state.set_query("a\nb".into(), &buffer);
        assert_eq!(state.match_end(state.matches[0]), (1, 1));
        assert!(state.select_match_at_cursor((2, 1), Some(((1, 3), (2, 1)))));
        assert_eq!(state.current_match_index, Some(1));
        assert!(state.select_match_at_cursor((1, 0), None));
        assert_eq!(state.current_match_index, Some(0));
    }

    #[test]
    fn advanced_matches_refresh_after_edits_that_shift_lines_or_cross_boundaries()
     {
        let mut buffer = TextBuffer::new("a\nb a\nb");
        let mut state = SearchState::new();
        state.set_query("a\nb".into(), &buffer);
        buffer.insert_newline(0, 0);
        state.update_matches_after_edit(&buffer, 0, 1);
        assert_eq!(
            state.matches,
            [SearchMatch { line: 1, col: 0 }, SearchMatch { line: 2, col: 2 }]
        );
        assert_eq!(state.match_end(state.matches[1]), (3, 1));
        buffer.delete_forward(1, 1);
        state.update_matches_after_edit(&buffer, 1, 3);
        assert_eq!(state.matches, [SearchMatch { line: 1, col: 3 }]);
        assert_eq!(state.match_end(state.matches[0]), (2, 1));
    }
}
