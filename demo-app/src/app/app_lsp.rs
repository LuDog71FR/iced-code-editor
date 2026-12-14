//! LSP (Language Server Protocol) integration for [`DemoApp`].
//!
//! Wires the editor to a language server: starting/stopping the process
//! client, forwarding buffer changes, debouncing and dispatching hover
//! requests, and applying completions and diagnostics to the UI.

use super::{DemoApp, EditorId, LspProgress, Template};
use crate::app::Message;
use iced::Point;
use iced::Task;
use iced::widget::Id;
use iced::widget::operation::scroll_to;
use iced::widget::scrollable;
use iced::{Event, keyboard, mouse};
use iced_code_editor::{
    ArrowDirection, Diagnostic, DiagnosticSeverity, LspDocument, LspEvent,
    LspLanguage, LspOverlayMessage, LspPosition, LspProcessClient,
    Message as EditorMessage, lsp_language_for_extension,
    lsp_language_for_path,
};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use url::Url;

/// Delay before a hover request is sent after the cursor stops.
const LSP_HOVER_REQUEST_DELAY: Duration = Duration::from_millis(400);

/// Delay before hiding the hover tooltip when the cursor leaves the window.
const LSP_HOVER_CURSOR_LEFT_DELAY: Duration = Duration::from_millis(400);

/// Delay before hiding the hover tooltip after the mouse exits the tooltip.
const LSP_HOVER_TOOLTIP_EXIT_DELAY: Duration = Duration::from_millis(300);

/// Delay before hiding the hover tooltip after the cursor leaves the editor.
const LSP_HOVER_EDITOR_EXIT_DELAY: Duration = Duration::from_millis(500);

/// How long the tooltip stays up after a copy made from its context menu,
/// so the copy confirmation can be read.
const LSP_HOVER_COPY_DELAY: Duration = Duration::from_secs(2);

/// How long a save waits for the formatting reply before writing the file
/// unformatted.
///
/// Formatting is fire-and-forget, so a server that is busy indexing — or that
/// never answers at all — must not be able to swallow the user's save. Real
/// replies come back in well under a second; this is generous headroom for a
/// loaded server while keeping the worst case short enough that the save still
/// feels like one.
const LSP_FORMAT_TIMEOUT: Duration = Duration::from_millis(2_000);

/// Maximum LSP events processed in one [`DemoApp::drain_lsp_events`] call.
///
/// Without a per-tick budget, a server that keeps the event queue full would
/// hold the UI thread in the drain loop for as long as it kept talking.
/// Whatever is left over is picked up on the next tick, which keeps the frame
/// time bounded.
const MAX_LSP_EVENTS_PER_TICK: usize = 256;

/// Returns the LSP language for a built-in template (all use Lua).
fn lsp_language_for_template(template: Template) -> Option<LspLanguage> {
    lsp_language_for_extension(match template {
        Template::Empty
        | Template::HelloWorld
        | Template::Fibonacci
        | Template::Factorial
        | Template::Decorations => "lua",
    })
}

/// Represents a pending hover request that is waiting to be processed
#[derive(Clone, Copy)]
pub(super) struct LspHoverPending {
    /// The editor where the hover request originated
    pub(super) editor_id: EditorId,
    /// The position in the document where the hover was requested
    pub(super) position: LspPosition,
    /// The exact position under the pointer, used to find the diagnostics
    /// there (`position` is the start of the word)
    pub(super) pointer_position: Option<LspPosition>,
    /// The screen coordinates where the hover tooltip should appear
    pub(super) point: Point,
    /// The time when this hover request should be executed (after delay)
    pub(super) ready_at: Instant,
}

/// A formatting request waiting for the server's reply.
pub(super) struct LspFormatPending {
    /// The editor whose document is being formatted.
    pub(super) editor_id: EditorId,
    /// Whether the document must be written to disk once the edits land.
    pub(super) save_after: bool,
    /// When the request stops being waited on — see [`LSP_FORMAT_TIMEOUT`].
    pub(super) expires_at: Instant,
}

/// Converts an EditorId to a string label for use in URIs
fn editor_id_label(editor_id: EditorId) -> String {
    format!("editor_{}", editor_id.0)
}

/// Creates a virtual URI for a template file that doesn't exist on disk
fn virtual_uri_for_template(editor_id: EditorId, template: Template) -> String {
    let mut name = template.name().to_lowercase();
    name = name.replace(' ', "_");
    if name.is_empty() {
        name = "untitled".to_string();
    }
    format!("untitled://{}/{}.lua", editor_id_label(editor_id), name)
}

/// Formats the diagnostics under the pointer as Markdown for the hover
/// tooltip, one paragraph per diagnostic with its severity in bold, followed
/// by its source in parentheses when the diagnostic names one
/// (`**Warning** (clippy): message`).
///
/// Returns `None` when there is nothing to show.
fn diagnostics_hover_markdown(diagnostics: &[&Diagnostic]) -> Option<String> {
    let paragraphs: Vec<String> = diagnostics
        .iter()
        .map(|diagnostic| {
            let label = match diagnostic.severity {
                DiagnosticSeverity::Error => "Error",
                DiagnosticSeverity::Warning => "Warning",
                DiagnosticSeverity::Information => "Info",
                DiagnosticSeverity::Hint => "Hint",
            };
            let heading = match diagnostic.source.as_deref().map(str::trim) {
                Some(source) if !source.is_empty() => {
                    format!("**{label}** ({source})")
                }
                _ => format!("**{label}**"),
            };
            let message = diagnostic.message.trim();
            if message.is_empty() {
                heading
            } else {
                format!("{heading}: {message}")
            }
        })
        .collect();
    (!paragraphs.is_empty()).then(|| paragraphs.join("\n\n"))
}

/// Joins the diagnostics Markdown and the server's hover text, diagnostics
/// first, separated by a horizontal rule. Either part may be missing.
fn combine_hover_text(diagnostics: Option<&str>, hover: &str) -> String {
    let hover = hover.trim();
    match diagnostics {
        Some(diagnostics) if hover.is_empty() => diagnostics.to_string(),
        Some(diagnostics) => format!("{diagnostics}\n\n---\n\n{hover}"),
        None => hover.to_string(),
    }
}

/// Files whose presence marks the root of a project, for every language the
/// demo starts a server for. The nearest one wins: in a Cargo workspace that is
/// the member crate, and `rust-analyzer` resolves the workspace from there.
const PROJECT_ROOT_MARKERS: [&str; 7] = [
    "Cargo.toml",
    "package.json",
    "tsconfig.json",
    "pyproject.toml",
    "setup.py",
    "go.mod",
    ".luarc.json",
];

/// Finds the project root of `dir`: the nearest ancestor (or `dir` itself)
/// holding a [`PROJECT_ROOT_MARKERS`] file, else the nearest one holding a
/// `.git` entry. Returns `None` when neither exists.
///
/// A server started at a file's own directory (`src/`) cannot find the
/// project manifest above it, which leaves it without the build information
/// its diagnostics need.
fn find_project_root(dir: &Path) -> Option<PathBuf> {
    let has_marker = |candidate: &Path| {
        PROJECT_ROOT_MARKERS.iter().any(|m| candidate.join(m).is_file())
    };
    dir.ancestors()
        .find(|candidate| has_marker(candidate))
        .or_else(|| {
            dir.ancestors().find(|candidate| candidate.join(".git").exists())
        })
        .map(Path::to_path_buf)
}

/// Converts a filesystem path to a `file://` URI.
///
/// Percent-encoding is delegated to [`Url`], so every character that is
/// reserved in a URI (space, `#`, `?`, `%`, non-ASCII) is encoded and survives
/// the round-trip through [`file_uri_to_path`].
///
/// [`Url::from_file_path`] requires an absolute path. A relative one falls
/// back to plain concatenation, which is what the language server received in
/// every case before.
fn path_to_file_uri(path: &Path) -> String {
    Url::from_file_path(path).map_or_else(
        |()| format!("file://{}", path.display()),
        |uri| uri.into(),
    )
}

/// Converts a `file://` URI back to a filesystem path.
///
/// Returns `None` when the URI does not use the `file` scheme or does not map
/// to a path on this platform. Percent-encoded sequences are decoded, which a
/// bare `strip_prefix("file://")` would leave in the path as literal `%20`.
fn file_uri_to_path(uri: &str) -> Option<PathBuf> {
    Url::parse(uri).ok()?.to_file_path().ok()
}

impl DemoApp {
    /// Applies a completion item by inserting the text at the current cursor position
    /// and replacing the current word being typed
    pub(super) fn apply_completion(&mut self, completion_text: &str) {
        if completion_text.is_empty() {
            return;
        }
        if let Some(tab) = self.get_active_tab() {
            let content = tab.editor.content();
            let (line, col) = tab.editor.cursor_position();

            // Find the start of the current word
            let line_content = content.lines().nth(line).unwrap_or("");
            let word_start_col = Self::find_word_start(line_content, col);

            // Calculate how many characters to replace
            let chars_to_replace = col - word_start_col;

            // Select the current word being typed, then replace it with the
            // completion as a single `Paste`, which inserts the text
            // verbatim: unlike `CharacterInput`, it neither runs it through
            // auto-close (spurious `)`/`"` for labels containing `(`/quotes)
            // nor re-triggers LSP completion requests mid-insertion.
            //
            // Shift+Left selection is used instead of `Backspace` because
            // `Backspace` is ignored while the editor lacks canvas focus
            // (e.g. after a mouse click in the completion menu), which would
            // leave the typed prefix in place ahead of the completion.
            for _ in 0..chars_to_replace {
                let _ = tab.editor.update(&EditorMessage::ArrowKey(
                    ArrowDirection::Left,
                    true,
                ));
            }
            let _ = tab
                .editor
                .update(&EditorMessage::Paste(completion_text.to_string()));

            tab.is_dirty = tab.editor.is_modified();
            self.log(
                "INFO",
                &format!("Applied completion: {}", completion_text),
            );
        }
    }

    /// Returns the word currently being typed, ending at `cursor_col`.
    ///
    /// `cursor_col` is a character offset, as reported by
    /// `CodeEditor::cursor_position`. The word is rebuilt from `chars()`
    /// rather than sliced by byte index, so lines holding multi-byte
    /// characters (accents, CJK, emoji) are handled correctly.
    ///
    /// Returns an empty string when no word character precedes the cursor.
    ///
    /// # Behaviour
    ///
    /// `("foo.ba", 6)` yields `"ba"`, the dot stopping the scan; `("héllo", 5)`
    /// yields the whole word, the accent counting as one character rather than
    /// its two bytes.
    ///
    /// This method is `pub(super)`, so those two cases cannot be a doctest.
    /// They are asserted verbatim by `test_current_word_at_ascii` and
    /// `test_current_word_at_multibyte` below.
    pub(super) fn current_word_at(line: &str, cursor_col: usize) -> String {
        let word_start = Self::find_word_start(line, cursor_col);
        line.chars()
            .skip(word_start)
            .take(cursor_col.saturating_sub(word_start))
            .collect()
    }

    /// Finds the start column of the current word being typed
    pub(super) fn find_word_start(line: &str, cursor_col: usize) -> usize {
        let chars: Vec<char> = line.chars().collect();
        let mut word_start = cursor_col;

        // Move backwards to find the start of the word
        while word_start > 0 {
            let ch = chars.get(word_start - 1).copied().unwrap_or(' ');
            if !ch.is_alphanumeric() && ch != '_' {
                break;
            }
            word_start -= 1;
        }

        word_start
    }

    /// Gets the LSP server key for the specified editor
    pub(super) fn lsp_server_for_editor(
        &self,
        editor_id: EditorId,
    ) -> Option<&'static str> {
        self.find_tab(editor_id)?.lsp_server_key
    }

    /// Sets the LSP server key for the specified editor
    pub(super) fn set_lsp_server_for_editor(
        &mut self,
        editor_id: EditorId,
        server: Option<&'static str>,
    ) {
        if let Some(tab) = self.get_tab(editor_id) {
            tab.lsp_server_key = server;
        }
    }

    /// Detaches the LSP client from the specified editor
    pub(super) fn detach_lsp_for_editor(&mut self, editor_id: EditorId) {
        if let Some(editor) = self.get_editor(editor_id) {
            editor.detach_lsp();
            // The server that published them no longer tracks this document.
            editor.set_diagnostics(Vec::new());
        }
        self.set_lsp_server_for_editor(editor_id, None);
    }

    /// Determines the root URI for LSP based on a path hint.
    ///
    /// The project root of the hint's directory (see [`find_project_root`])
    /// comes first. Without one, a directory inside the current working
    /// directory maps to it, and any other directory is used as is. Without a
    /// hint, the current working directory is the root.
    pub(super) fn lsp_root_uri_for_path(
        root_hint: Option<&Path>,
    ) -> Option<String> {
        let cwd = std::env::current_dir().ok();
        let root_dir = root_hint
            .and_then(|path| {
                if path.is_dir() {
                    Some(path.to_path_buf())
                } else {
                    path.parent().map(PathBuf::from)
                }
            })
            .map(|hint_dir| {
                if let Some(root) = find_project_root(&hint_dir) {
                    root
                } else if let Some(cwd) = &cwd
                    && hint_dir.starts_with(cwd)
                {
                    cwd.clone()
                } else {
                    hint_dir
                }
            })
            .or(cwd)?;
        Some(path_to_file_uri(&root_dir))
    }

    /// Synchronizes LSP for a file path, detecting the language automatically
    pub(super) fn sync_lsp_for_path(
        &mut self,
        editor_id: EditorId,
        path: &Path,
    ) -> bool {
        let Some(language) = lsp_language_for_path(path) else {
            self.detach_lsp_for_editor(editor_id);
            return false;
        };
        let uri = path_to_file_uri(path);
        self.sync_lsp_for_language(editor_id, language, uri, Some(path))
    }

    /// Synchronizes LSP for a template (untitled document)
    pub(super) fn sync_lsp_for_template(
        &mut self,
        editor_id: EditorId,
        template: Template,
    ) -> bool {
        let Some(language) = lsp_language_for_template(template) else {
            self.detach_lsp_for_editor(editor_id);
            return false;
        };
        let uri = virtual_uri_for_template(editor_id, template);
        self.sync_lsp_for_language(editor_id, language, uri, None)
    }

    /// Synchronizes LSP for the given editor, using its file path or syntax.
    ///
    /// - If the tab has a `file_path`, delegates to [`sync_lsp_for_path`].
    /// - If the tab is untitled, detects the language from the editor's syntax
    ///   and uses a virtual URI of the form `untitled://{id}/untitled.{syntax}`.
    ///
    /// Returns `true` if an LSP server was successfully attached.
    ///
    /// [`sync_lsp_for_path`]: Self::sync_lsp_for_path
    pub(super) fn sync_lsp_for_editor(&mut self, editor_id: EditorId) -> bool {
        let file_path =
            self.get_tab(editor_id).and_then(|tab| tab.file_path.clone());

        if let Some(path) = file_path {
            return self.sync_lsp_for_path(editor_id, &path);
        }

        let syntax = self.get_editor(editor_id).map(|e| e.syntax().to_string());

        let Some(syntax) = syntax else {
            return false;
        };

        let Some(language) = lsp_language_for_extension(&syntax) else {
            self.detach_lsp_for_editor(editor_id);
            return false;
        };

        let uri = format!(
            "untitled://{}/untitled.{}",
            editor_id_label(editor_id),
            syntax
        );
        self.sync_lsp_for_language(editor_id, language, uri, None)
    }

    /// Synchronizes LSP for a specific language
    /// Reuses existing LSP server if compatible, otherwise creates a new one
    pub(super) fn sync_lsp_for_language(
        &mut self,
        editor_id: EditorId,
        language: LspLanguage,
        uri: String,
        root_hint: Option<&Path>,
    ) -> bool {
        // If the correct LSP server is already attached, just open a new document
        if self.lsp_server_for_editor(editor_id) == Some(language.server_key) {
            if let Some(editor) = self.get_editor(editor_id) {
                // The previous document's diagnostics do not apply to the new
                // one; the server publishes its own after `didOpen`.
                editor.set_diagnostics(Vec::new());
                editor.lsp_open_document(LspDocument::new(
                    uri,
                    language.language_id,
                ));
                return true;
            }
            self.log("ERROR", "Editor not found for LSP document");
            self.set_lsp_server_for_editor(editor_id, None);
            return false;
        }

        // Check if we have an event sender for LSP communication
        let Some(sender) = self.lsp_event_sender.as_ref().cloned() else {
            self.detach_lsp_for_editor(editor_id);
            return false;
        };

        // Determine the root URI for the LSP server
        let Some(root_uri) = Self::lsp_root_uri_for_path(root_hint) else {
            self.log("ERROR", "LSP failed: root uri unavailable");
            self.detach_lsp_for_editor(editor_id);
            return false;
        };

        // Detach any existing LSP and create a new one
        self.detach_lsp_for_editor(editor_id);
        match LspProcessClient::new_with_server(
            &root_uri,
            sender,
            language.server_key,
        ) {
            Ok(client) => {
                let Some(editor) = self.get_editor(editor_id) else {
                    self.log("ERROR", "Editor not found for LSP attach");
                    self.set_lsp_server_for_editor(editor_id, None);
                    return false;
                };
                editor.attach_lsp(
                    Box::new(client),
                    LspDocument::new(uri, language.language_id),
                );
                self.set_lsp_server_for_editor(
                    editor_id,
                    Some(language.server_key),
                );
                true
            }
            Err(err) => {
                self.log("ERROR", &format!("LSP failed: {}", err));
                self.set_lsp_server_for_editor(editor_id, None);
                false
            }
        }
    }

    /// Handles mouse-triggered hover requests.
    ///
    /// Implements hover delay and interactive hover dismissal logic.
    pub(super) fn handle_lsp_hover_from_mouse(
        &mut self,
        editor_id: EditorId,
        point: Point,
    ) {
        // The canvas only sees the pointer again once it has left the
        // floating menu, including dismissal with Escape.
        self.lsp_overlay.set_hover_menu_hovered(false);
        if self.lsp_overlay.hover_interactive {
            if !self.lsp_overlay.hover_visible
                || self.lsp_overlay_editor != Some(editor_id)
            {
                self.lsp_overlay.hover_interactive = false;
                self.lsp_hover_hide_deadline = None;
                self.lsp_hover_pending = None;
            } else {
                return;
            }
        }

        // Find the text position at the mouse point
        let (anchor, pointer_position) =
            self.find_tab(editor_id).map_or((None, None), |tab| {
                (
                    tab.editor.lsp_hover_anchor_at_point(point),
                    tab.editor.lsp_position_at_point(point),
                )
            });

        let Some((position, anchor_point)) = anchor else {
            // No valid anchor point - schedule hide if hover is visible
            if self.lsp_overlay.hover_visible
                && self.lsp_overlay_editor == Some(editor_id)
            {
                return;
            }
            if self.lsp_overlay.hover_visible {
                self.schedule_hover_hide(LSP_HOVER_REQUEST_DELAY);
            }
            return;
        };

        // Skip if hovering over the same position
        if self.lsp_hover_anchor == Some((editor_id, position)) {
            return;
        }

        // Schedule a new hover request with a delay
        self.lsp_hover_anchor = Some((editor_id, position));
        self.lsp_overlay.hover_interactive = false;
        self.lsp_hover_pending = Some(LspHoverPending {
            editor_id,
            position,
            pointer_position,
            point: anchor_point,
            ready_at: Instant::now() + LSP_HOVER_REQUEST_DELAY,
        });
        self.lsp_hover_hide_deadline = None;
    }

    /// Processes hover-related timers (pending requests and hide deadlines).
    ///
    /// Should be called periodically to trigger delayed hover requests and auto-hide.
    pub(super) fn process_lsp_hover_timers(&mut self) {
        let now = Instant::now();

        // Clear hover if visible but no editor is associated
        if self.lsp_overlay.hover_visible && self.lsp_overlay_editor.is_none() {
            self.clear_lsp_hover();
        }

        // Process pending hover request if the delay has passed
        if let Some(pending) = self.lsp_hover_pending.take() {
            if now >= pending.ready_at {
                // Collect the diagnostics under the pointer, then send the
                // hover request to the LSP server
                let (diagnostics, request_sent) =
                    if let Some(tab) = self.get_tab(pending.editor_id) {
                        let diagnostics =
                            pending.pointer_position.and_then(|position| {
                                diagnostics_hover_markdown(
                                    &tab.editor.diagnostics_at(position),
                                )
                            });
                        tab.editor.lsp_flush_pending_changes();
                        let sent = tab
                            .editor
                            .lsp_request_hover_at_position(pending.position);
                        (diagnostics, sent)
                    } else {
                        (None, false)
                    };

                self.lsp_hover_diagnostics = diagnostics;
                if let Some(text) = &self.lsp_hover_diagnostics {
                    // Shown at once: the server's text joins it on reply.
                    self.lsp_overlay.set_hover_position(pending.point);
                    self.lsp_overlay.show_hover(text.clone());
                    self.lsp_overlay_editor = Some(pending.editor_id);
                } else if request_sent {
                    self.lsp_overlay.set_hover_position(pending.point);
                    self.lsp_overlay_editor = Some(pending.editor_id);
                } else {
                    self.lsp_hover_anchor = None;
                }
            } else {
                // Not ready yet, put it back
                self.lsp_hover_pending = Some(pending);
            }
        }

        // Check if we should auto-hide the hover tooltip
        if let Some(deadline) = self.lsp_hover_hide_deadline
            && now >= deadline
            && !self.lsp_overlay.hover_engaged()
        {
            self.clear_lsp_hover();
        }
    }

    /// Clears all hover-related state.
    pub(super) fn clear_lsp_hover(&mut self) {
        self.lsp_overlay.clear_hover();
        self.lsp_hover_anchor = None;
        self.lsp_hover_pending = None;
        self.lsp_hover_hide_deadline = None;
        self.lsp_hover_diagnostics = None;

        // Only clear overlay editor if completion is not visible
        if !self.lsp_overlay.completion_visible {
            self.lsp_overlay_editor = None;
        }
    }

    /// Navigates the completion list by `direction` steps and scrolls to the selection.
    ///
    /// Pass `-1` for up and `1` for down. Does nothing when the menu is hidden or empty.
    pub(super) fn navigate_completion(
        &mut self,
        direction: i32,
    ) -> Task<Message> {
        if self.lsp_overlay.completion_visible
            && !self.lsp_overlay.completion_items.is_empty()
        {
            self.lsp_overlay.navigate(direction);
            let scroll_y = self.lsp_overlay.scroll_offset_for_selected();
            return scroll_to(
                Id::new("completion_scrollable"),
                scrollable::AbsoluteOffset { x: 0.0, y: scroll_y },
            );
        }
        Task::none()
    }

    /// Clears `lsp_overlay_editor` when the hover tooltip is no longer visible.
    fn clear_overlay_editor_if_no_hover(&mut self) {
        if !self.lsp_overlay.hover_visible {
            self.lsp_overlay_editor = None;
        }
    }

    /// Hides the completion menu, releasing the overlay unless the hover
    /// tooltip still needs it.
    pub(super) fn dismiss_completions(&mut self) {
        self.lsp_overlay.clear_completions();
        self.clear_overlay_editor_if_no_hover();
    }

    /// Applies `completion`, if any, then closes the menu and keeps it
    /// closed until the user types a word character again.
    ///
    /// [`Self::lsp_applying_completion`] stays set while the text goes in, so
    /// the edit is not mistaken for typing that should re-filter the menu.
    fn accept_completion(&mut self, completion: Option<String>) {
        self.lsp_applying_completion = true;
        if let Some(item) = completion {
            self.apply_completion(&item);
        }
        self.lsp_applying_completion = false;
        self.lsp_overlay.completion_visible = false;
        self.lsp_overlay.completion_suppressed = true;
        self.clear_overlay_editor_if_no_hover();
    }

    /// Schedules the hover tooltip to hide once `delay` has passed, unless
    /// the pointer comes back first.
    fn schedule_hover_hide(&mut self, delay: Duration) {
        self.lsp_hover_hide_deadline = Some(Instant::now() + delay);
    }

    /// Keeps the hover tooltip up when the pointer re-enters the editor that
    /// owns it.
    pub(super) fn handle_editor_mouse_entered(&mut self, editor_id: EditorId) {
        if self.lsp_overlay_editor == Some(editor_id) {
            self.lsp_hover_hide_deadline = None;
        }
    }

    /// Schedules the hover tooltip to hide when the pointer leaves the editor
    /// that owns it, unless the user is interacting with the tooltip.
    pub(super) fn handle_editor_mouse_exited(&mut self, editor_id: EditorId) {
        if self.lsp_overlay_editor == Some(editor_id)
            && self.lsp_overlay.hover_visible
            && !self.lsp_overlay.hover_engaged()
        {
            self.schedule_hover_hide(LSP_HOVER_EDITOR_EXIT_DELAY);
        }
    }

    /// Reacts to the window-level events the overlay cares about.
    ///
    /// The pointer leaving the window schedules the tooltip to hide, and
    /// Escape closes the completion menu. Both arrive through the
    /// subscription rather than a widget, which never sees them.
    pub(super) fn handle_lsp_window_event(&mut self, event: &Event) {
        if matches!(event, Event::Mouse(mouse::Event::CursorLeft))
            && self.lsp_overlay.hover_visible
        {
            self.lsp_overlay.hover_interactive = false;
            self.lsp_overlay.set_hover_menu_hovered(false);
            self.schedule_hover_hide(LSP_HOVER_CURSOR_LEFT_DELAY);
        }

        if let Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Named(keyboard::key::Named::Escape),
            ..
        }) = event
            && self.lsp_overlay.completion_visible
        {
            self.dismiss_completions();
        }
    }

    /// Handles a message emitted by the hover tooltip or the completion menu.
    pub(super) fn handle_lsp_overlay(
        &mut self,
        message: LspOverlayMessage,
    ) -> Task<Message> {
        match message {
            LspOverlayMessage::HoverEntered => {
                self.lsp_overlay.hover_interactive = true;
                self.lsp_overlay.set_hover_menu_hovered(false);
                self.lsp_hover_hide_deadline = None;
                self.lsp_hover_pending = None;
            }
            LspOverlayMessage::HoverAction(action) => {
                self.lsp_overlay.hover_action(action);
            }
            LspOverlayMessage::HoverCopy => {
                // A menu can extend beyond the card. Ignore the old exit
                // deadline while showing the copy confirmation.
                if !self.lsp_overlay.hover_interactive {
                    self.schedule_hover_hide(LSP_HOVER_COPY_DELAY);
                }
                return self.lsp_overlay.copy_hover();
            }
            LspOverlayMessage::HoverCopyExpired(started) => {
                self.lsp_overlay.finish_hover_copy(started);
            }
            LspOverlayMessage::HoverMenuHovered(hovered) => {
                self.lsp_overlay.set_hover_menu_hovered(hovered);
            }
            LspOverlayMessage::HoverExited => {
                self.lsp_overlay.hover_interactive = false;
                self.schedule_hover_hide(LSP_HOVER_TOOLTIP_EXIT_DELAY);
            }
            LspOverlayMessage::CompletionClosed => {
                self.lsp_overlay.completion_visible = false;
                self.lsp_overlay.completion_suppressed = false;
                self.clear_overlay_editor_if_no_hover();
            }
            LspOverlayMessage::CompletionSelected(index) => {
                let completion =
                    self.lsp_overlay.completion_items.get(index).cloned();
                self.accept_completion(completion);
            }
            LspOverlayMessage::CompletionNavigateUp => {
                return self.navigate_completion(-1);
            }
            LspOverlayMessage::CompletionNavigateDown => {
                return self.navigate_completion(1);
            }
            LspOverlayMessage::CompletionConfirm => {
                if self.lsp_overlay.completion_visible {
                    let completion =
                        self.lsp_overlay.selected_item().map(str::to_owned);
                    self.accept_completion(completion);
                }
            }
        }
        Task::none()
    }

    /// Asks the language server to format the whole document.
    ///
    /// The reply is applied by [`Self::drain_lsp_events`], which also performs
    /// the deferred save when `save_after` is set. Only one formatting request
    /// is in flight at a time: a second one while the first is outstanding
    /// would leave two replies racing to rewrite the same buffer.
    ///
    /// # Arguments
    ///
    /// * `editor_id` - The editor whose document should be formatted
    /// * `save_after` - `true` to write the file once the edits are applied
    ///
    /// # Returns
    ///
    /// `true` if the request reached a language server; `false` when none is
    /// attached, the editor is gone, or a request is already pending
    pub(super) fn request_document_formatting(
        &mut self,
        editor_id: EditorId,
        save_after: bool,
    ) -> bool {
        if self.lsp_format_pending.is_some() {
            self.log("WARN", "Formatting already in progress");
            return false;
        }

        let Some(tab) = self.get_tab(editor_id) else {
            self.log("ERROR", "Editor tab not found for formatting");
            return false;
        };

        if !tab.editor.lsp_request_formatting() {
            self.log("INFO", "No language server attached: nothing to format");
            return false;
        }

        self.lsp_format_pending = Some(LspFormatPending {
            editor_id,
            save_after,
            expires_at: Instant::now() + LSP_FORMAT_TIMEOUT,
        });
        self.log("INFO", "Formatting document...");
        true
    }

    /// Gives up on a formatting reply that never came.
    ///
    /// A save waiting behind the request is carried out unformatted rather
    /// than being lost with it.
    ///
    /// # Returns
    ///
    /// The task writing the pending file, or `Task::none()` when nothing timed
    /// out or no save was waiting
    pub(super) fn process_lsp_format_timeout(&mut self) -> Task<Message> {
        let Some(pending) = self.lsp_format_pending.take() else {
            return Task::none();
        };
        if Instant::now() < pending.expires_at {
            self.lsp_format_pending = Some(pending);
            return Task::none();
        }

        self.log("WARN", "Formatting timed out");
        if pending.save_after {
            return Task::done(Message::WriteFile(pending.editor_id));
        }
        Task::none()
    }

    /// Applies a formatting reply to the editor that asked for it.
    ///
    /// Returns the task saving the document when the request came from a save.
    /// Edits are dropped when they answer a request this app is no longer
    /// waiting on (a timeout already fired, or the reply names another
    /// document): the buffer they were computed against is no longer the one
    /// on screen.
    fn apply_formatting_edits(
        &mut self,
        uri: &str,
        edits: &[iced_code_editor::LspTextChange],
    ) -> Task<Message> {
        let Some(pending) = self.lsp_format_pending.take() else {
            return Task::none();
        };

        let editor_id = pending.editor_id;
        let Some(tab) = self.get_tab(editor_id) else {
            self.log("ERROR", "Editor tab gone before formatting was applied");
            return Task::none();
        };

        if tab.editor.apply_lsp_text_edits(edits) {
            tab.is_dirty = tab.editor.is_modified();
            self.log("INFO", &format!("Formatted: {}", uri));
        } else {
            self.log("INFO", "Formatting left the document unchanged");
        }

        if pending.save_after {
            return Task::done(Message::WriteFile(editor_id));
        }
        Task::none()
    }

    /// Passes published diagnostics to every editor whose LSP document is
    /// `uri`.
    ///
    /// Diagnostics for a document no tab shows are ignored: the server keeps
    /// publishing for documents that were closed in the meantime.
    fn apply_lsp_diagnostics(
        &mut self,
        uri: &str,
        diagnostics: &[iced_code_editor::Diagnostic],
    ) {
        for tab in &mut self.tabs {
            if tab.editor.lsp_document_uri() == Some(uri) {
                tab.editor.set_diagnostics(diagnostics.to_vec());
            }
        }
    }

    /// Drains and processes pending LSP events from the event channel.
    ///
    /// Handles hover responses and completion items from the LSP server, up to
    /// [`MAX_LSP_EVENTS_PER_TICK`] per call. Anything still queued is picked up
    /// on the next tick: a server that keeps the queue full (rust-analyzer
    /// emits substantial output on a large workspace) would otherwise hold the
    /// UI thread here for as long as it kept talking.
    pub(super) fn drain_lsp_events(&mut self) -> Task<Message> {
        let Some(receiver) = self.lsp_events.take() else {
            return Task::none();
        };
        let mut tasks = Vec::new();
        // Collected rather than applied inside the loop: applying an edit
        // needs `&mut self`, which the borrow of the receiver rules out here.
        let mut formatting = Vec::new();
        let mut disconnected = false;

        for _ in 0..MAX_LSP_EVENTS_PER_TICK {
            match receiver.try_recv() {
                Ok(event) => match event {
                    // Handle hover response from LSP server
                    LspEvent::Hover { text } => {
                        let text = combine_hover_text(
                            self.lsp_hover_diagnostics.as_deref(),
                            &text,
                        );
                        if text.is_empty() {
                            self.clear_lsp_hover();
                        } else {
                            self.lsp_overlay.show_hover(text);
                            self.lsp_hover_hide_deadline = None;
                            if self.lsp_overlay_editor.is_none() {
                                self.lsp_overlay_editor =
                                    Some(self.active_tab_id);
                            }
                        }
                    }
                    // Handle completion response from LSP server
                    LspEvent::Completion { items } => {
                        // Record cursor position for menu placement
                        let position = self
                            .find_tab(self.active_tab_id)
                            .and_then(|tab| tab.editor.cursor_screen_position())
                            .unwrap_or(iced::Point::new(4.0, 4.0));

                        self.lsp_overlay.set_completion_items(items, position);

                        if self.lsp_overlay_editor.is_none()
                            && self.lsp_overlay.completion_visible
                        {
                            self.lsp_overlay_editor = Some(self.active_tab_id);
                        }
                    }
                    // Handle definition response from LSP server
                    LspEvent::Definition { uri, range } => {
                        if let Some(path) = file_uri_to_path(&uri) {
                            tasks.push(Task::done(Message::JumpToFile(
                                path,
                                range.start.line as usize,
                                range.start.character as usize,
                            )));
                        }
                    }
                    // Handle formatting edits from LSP server
                    LspEvent::Formatting { uri, edits } => {
                        formatting.push((uri, edits));
                    }
                    // Underline the diagnostics in the editor showing `uri`
                    LspEvent::Diagnostics { uri, diagnostics } => {
                        self.apply_lsp_diagnostics(&uri, &diagnostics);
                    }
                    // Handle progress notification from LSP server
                    LspEvent::Progress {
                        token,
                        server_key,
                        title,
                        message,
                        percentage,
                        done,
                    } => {
                        if done {
                            if let Some(map) =
                                self.lsp_progress.get_mut(&server_key)
                            {
                                map.remove(&token);
                                if map.is_empty() {
                                    self.lsp_progress.remove(&server_key);
                                }
                            }
                        } else {
                            self.lsp_progress
                                .entry(server_key)
                                .or_default()
                                .insert(
                                    token,
                                    LspProgress { title, message, percentage },
                                );
                        }
                    }
                    LspEvent::Log { server_key, message } => {
                        self.log(
                            "LSP",
                            &format!("[{}] {}", server_key, message),
                        );
                    }
                },
                // No more events available right now
                Err(mpsc::TryRecvError::Empty) => break,
                // LSP process has disconnected
                Err(mpsc::TryRecvError::Disconnected) => {
                    disconnected = true;
                    break;
                }
            }
        }

        // Keep the receiver unless the server is gone — including when the
        // per-tick budget ran out with events still queued, which is the case
        // the loop exits without taking either branch above.
        if !disconnected {
            self.lsp_events = Some(receiver);
        }

        for (uri, edits) in formatting {
            tasks.push(self.apply_formatting_edits(&uri, &edits));
        }
        Task::batch(tasks)
    }
}

#[cfg(test)]
mod tests {
    // A handful of tests below carry an `#[allow(clippy::unwrap_used)]` on
    // `mpsc::Sender::send(..).unwrap()`. The channel is created and drained
    // within the same test, so a failed send means the test setup itself is
    // broken — a panic is the right failure report there, matching the
    // existing per-test allows in `history.rs`/`command.rs`.
    use super::*;
    use std::path::{Path, PathBuf};

    /// A fresh, empty directory under the system temp dir, unique to `name`.
    #[allow(clippy::unwrap_used)]
    fn scratch_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir()
            .join(format!("demo-app-root-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    #[allow(clippy::unwrap_used)]
    fn test_find_project_root_picks_the_nearest_manifest() {
        let workspace = scratch_dir("manifest");
        let src = workspace.join("member/src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(workspace.join("Cargo.toml"), "").unwrap();
        std::fs::write(workspace.join("member/Cargo.toml"), "").unwrap();

        assert_eq!(find_project_root(&src), Some(workspace.join("member")));

        let _ = std::fs::remove_dir_all(&workspace);
    }

    #[test]
    #[allow(clippy::unwrap_used)]
    fn test_find_project_root_falls_back_to_the_git_directory() {
        let repo = scratch_dir("git");
        let nested = repo.join("a/b");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::create_dir_all(repo.join(".git")).unwrap();

        assert_eq!(find_project_root(&nested), Some(repo.clone()));

        let _ = std::fs::remove_dir_all(&repo);
    }

    #[test]
    #[allow(clippy::unwrap_used)]
    fn test_lsp_root_uri_for_path_uses_the_project_root_of_a_file() {
        let project = scratch_dir("uri");
        let file = project.join("src/main.rs");
        std::fs::create_dir_all(project.join("src")).unwrap();
        std::fs::write(project.join("Cargo.toml"), "").unwrap();
        std::fs::write(&file, "fn main() {}").unwrap();

        assert_eq!(
            DemoApp::lsp_root_uri_for_path(Some(&file)),
            Some(path_to_file_uri(&project))
        );

        let _ = std::fs::remove_dir_all(&project);
    }

    #[test]
    fn test_file_uri_round_trip() {
        // `#` and `?` are legal in POSIX file names but reserved in a URI.
        for path in
            ["/tmp/simple.rs", "/tmp/mon dossier/héllo.rs", "/tmp/a#b?c/d.rs"]
        {
            let original = PathBuf::from(path);
            let uri = path_to_file_uri(&original);
            assert_eq!(
                file_uri_to_path(&uri),
                Some(original),
                "round-trip failed for {uri}"
            );
        }
    }

    #[test]
    fn test_file_uri_percent_encodes_reserved_characters() {
        let uri = path_to_file_uri(Path::new("/tmp/mon dossier/a.rs"));
        assert!(uri.contains("%20"), "space must be encoded, got {uri}");
    }

    #[test]
    fn test_file_uri_unchanged_for_plain_ascii_path() {
        // The common case must keep producing exactly what it did before.
        assert_eq!(
            path_to_file_uri(Path::new("/home/user/demo.lua")),
            "file:///home/user/demo.lua"
        );
    }

    #[test]
    fn test_file_uri_to_path_rejects_other_schemes() {
        // Template buffers use `untitled://`; they have no filesystem path.
        assert_eq!(file_uri_to_path("untitled://editor_0/untitled.lua"), None);
        assert_eq!(file_uri_to_path("not a uri"), None);
    }

    #[test]
    fn test_current_word_at_ascii() {
        assert_eq!(DemoApp::current_word_at("foo.ba", 6), "ba");
        assert_eq!(DemoApp::current_word_at("let value", 9), "value");
        assert_eq!(DemoApp::current_word_at("snake_case", 10), "snake_case");
    }

    #[test]
    fn test_current_word_at_multibyte() {
        // Regression: character offsets must never be used as byte offsets.
        // These two sliced mid-character and panicked before the fix.
        assert_eq!(DemoApp::current_word_at("aé", 2), "aé");
        assert_eq!(DemoApp::current_word_at("汉字", 2), "汉字");

        // These landed on char boundaries but returned a truncated word.
        assert_eq!(DemoApp::current_word_at("héllo", 5), "héllo");
        assert_eq!(DemoApp::current_word_at("héllo wor", 9), "wor");
        assert_eq!(DemoApp::current_word_at("汉字 ab", 5), "ab");
    }

    #[test]
    fn test_current_word_at_without_word() {
        assert_eq!(DemoApp::current_word_at("foo ", 4), "");
        assert_eq!(DemoApp::current_word_at("", 0), "");
        assert_eq!(DemoApp::current_word_at("a.", 2), "");
    }

    // ---- apply_completion ----

    #[test]
    fn test_apply_completion_replaces_the_word_being_typed() {
        // `reset` + `set_cursor` rather than `CharacterInput`: character
        // input is gated on the editor holding the process-global canvas
        // focus, which is unrelated to what this test checks and flaky
        // under `cargo test`'s parallel execution (another test's editor
        // can steal focus between statements).
        let (mut app, _) = DemoApp::new();
        if let Some(tab) = app.get_active_tab() {
            let _ = tab.editor.reset("fo");
            let _ = tab.editor.set_cursor(0, 2);
        }

        app.apply_completion("foobar");

        // `.map()` instead of `if let` for the assertion: a missing tab must
        // fail the comparison against `Some(...)` rather than silently skip it.
        let content = app.get_active_tab().map(|tab| tab.editor.content());
        assert_eq!(content.as_deref(), Some("foobar"));
    }

    #[test]
    fn test_apply_completion_does_not_trigger_auto_close() {
        // Regression: inserting a completion label containing '(' through
        // the character-input pipeline used to trigger auto-close, leaving
        // a spurious extra ')'. Applying it as a single paste must not.
        let (mut app, _) = DemoApp::new();
        if let Some(tab) = app.get_active_tab() {
            let _ = tab.editor.reset("f");
            let _ = tab.editor.set_cursor(0, 1);
        }

        app.apply_completion("foo()");

        let content = app.get_active_tab().map(|tab| tab.editor.content());
        assert_eq!(content.as_deref(), Some("foo()"));
    }

    #[test]
    fn test_apply_completion_leaves_cursor_after_inserted_text() {
        let (mut app, _) = DemoApp::new();
        if let Some(tab) = app.get_active_tab() {
            let _ = tab.editor.reset("");
        }

        app.apply_completion("value");

        let cursor =
            app.get_active_tab().map(|tab| tab.editor.cursor_position());
        assert_eq!(cursor, Some((0, 5)));
    }

    #[test]
    fn test_apply_completion_undoes_in_one_step_not_per_character() {
        // Regression: inserting the completion character by character made
        // each character its own undo command, so removing a 6-character
        // completion took 6 undos. As a single `Paste`, one undo must remove
        // the whole inserted completion text in one step.
        let (mut app, _) = DemoApp::new();
        if let Some(tab) = app.get_active_tab() {
            let _ = tab.editor.reset("x.f");
            let _ = tab.editor.set_cursor(0, 3);
        }

        app.apply_completion("foobar");

        let after_completion =
            app.get_active_tab().map(|tab| tab.editor.content());
        assert_eq!(after_completion.as_deref(), Some("x.foobar"));

        if let Some(tab) = app.get_active_tab() {
            let _ = tab.editor.update(&EditorMessage::Undo);
        }
        let after_undo = app.get_active_tab().map(|tab| tab.editor.content());
        assert_eq!(after_undo.as_deref(), Some("x."));
    }

    #[test]
    fn test_apply_completion_ignores_empty_text() {
        let (mut app, _) = DemoApp::new();
        if let Some(tab) = app.get_active_tab() {
            let _ = tab.editor.reset("word");
        }

        app.apply_completion("");

        let content = app.get_active_tab().map(|tab| tab.editor.content());
        assert_eq!(content.as_deref(), Some("word"));
    }

    // ---- drain_lsp_events ----

    #[test]
    #[allow(clippy::unwrap_used)]
    fn test_drain_lsp_events_shows_hover_text() {
        let (mut app, _) = DemoApp::new();
        let (tx, rx) = mpsc::channel();
        app.lsp_events = Some(rx);
        tx.send(LspEvent::Hover { text: "docs".to_string() }).unwrap();

        let _ = app.drain_lsp_events();

        assert!(app.lsp_overlay.hover_visible);
        assert_eq!(app.lsp_overlay_editor, Some(app.active_tab_id));
    }

    #[test]
    #[allow(clippy::unwrap_used)]
    fn test_drain_lsp_events_empty_hover_clears_overlay() {
        let (mut app, _) = DemoApp::new();
        app.lsp_overlay.show_hover("stale".to_string());
        app.lsp_hover_anchor =
            Some((app.active_tab_id, LspPosition { line: 0, character: 0 }));
        let (tx, rx) = mpsc::channel();
        app.lsp_events = Some(rx);
        tx.send(LspEvent::Hover { text: String::new() }).unwrap();

        let _ = app.drain_lsp_events();

        assert!(!app.lsp_overlay.hover_visible);
        assert!(app.lsp_hover_anchor.is_none());
    }

    /// An LSP client that ignores every call, to give an editor a document.
    struct NullLspClient;

    impl iced_code_editor::LspClient for NullLspClient {}

    /// A one-character error diagnostic at the start of line 0.
    fn error_at_start() -> Diagnostic {
        Diagnostic::new(
            iced_code_editor::LspRange {
                start: LspPosition { line: 0, character: 0 },
                end: LspPosition { line: 0, character: 1 },
            },
            DiagnosticSeverity::Error,
            "expected item",
        )
    }

    #[test]
    fn test_diagnostics_hover_markdown_labels_each_severity() {
        let warning = Diagnostic::new(
            error_at_start().range,
            DiagnosticSeverity::Warning,
            "  unused  ",
        );
        let hint = Diagnostic::new(
            error_at_start().range,
            DiagnosticSeverity::Hint,
            "",
        );
        let error = error_at_start();

        assert_eq!(
            diagnostics_hover_markdown(&[&error, &warning, &hint]).as_deref(),
            Some("**Error**: expected item\n\n**Warning**: unused\n\n**Hint**")
        );
        assert_eq!(diagnostics_hover_markdown(&[]), None);
    }

    #[test]
    fn test_diagnostics_hover_markdown_shows_the_source() {
        let clippy = Diagnostic::new(
            error_at_start().range,
            DiagnosticSeverity::Warning,
            "redundant clone",
        )
        .with_source("clippy");
        let blank_source = error_at_start().with_source("  ");
        let no_message = Diagnostic::new(
            error_at_start().range,
            DiagnosticSeverity::Hint,
            "",
        )
        .with_source("rustc");

        assert_eq!(
            diagnostics_hover_markdown(&[&clippy, &blank_source, &no_message])
                .as_deref(),
            Some(
                "**Warning** (clippy): redundant clone\n\n\
                 **Error**: expected item\n\n\
                 **Hint** (rustc)"
            )
        );
    }

    #[test]
    fn test_combine_hover_text_puts_diagnostics_first() {
        assert_eq!(
            combine_hover_text(Some("**Error**: x"), "fn main()"),
            "**Error**: x\n\n---\n\nfn main()"
        );
        assert_eq!(
            combine_hover_text(Some("**Error**: x"), "  "),
            "**Error**: x"
        );
        assert_eq!(combine_hover_text(None, " docs "), "docs");
        assert_eq!(combine_hover_text(None, ""), "");
    }

    #[test]
    #[allow(clippy::unwrap_used)]
    fn test_process_lsp_hover_timers_shows_diagnostics_without_a_server() {
        let (mut app, _) = DemoApp::new();
        let editor_id = app.active_tab_id;
        let position = LspPosition { line: 0, character: 0 };
        let tab = app.tabs.iter_mut().find(|tab| tab.id == editor_id).unwrap();
        tab.editor.set_diagnostics(vec![error_at_start()]);
        app.lsp_hover_anchor = Some((editor_id, position));
        app.lsp_hover_pending = Some(LspHoverPending {
            editor_id,
            position,
            pointer_position: Some(position),
            point: Point::new(10.0, 10.0),
            ready_at: Instant::now() - Duration::from_millis(1),
        });

        app.process_lsp_hover_timers();

        assert!(app.lsp_overlay.hover_visible);
        assert_eq!(
            app.lsp_overlay.hover_text.as_deref(),
            Some("**Error**: expected item")
        );
        assert_eq!(app.lsp_overlay_editor, Some(editor_id));
        // The anchor stays, so hovering the same word does not re-trigger.
        assert!(app.lsp_hover_anchor.is_some());
    }

    #[test]
    #[allow(clippy::unwrap_used)]
    fn test_drain_lsp_events_hover_joins_pending_diagnostics() {
        let (mut app, _) = DemoApp::new();
        app.lsp_hover_diagnostics =
            Some("**Error**: expected item".to_string());
        let (tx, rx) = mpsc::channel();
        app.lsp_events = Some(rx);
        tx.send(LspEvent::Hover { text: String::new() }).unwrap();
        tx.send(LspEvent::Hover { text: "fn main()".to_string() }).unwrap();

        let _ = app.drain_lsp_events();

        assert!(app.lsp_overlay.hover_visible);
        assert_eq!(
            app.lsp_overlay.hover_text.as_deref(),
            Some("**Error**: expected item\n\n---\n\nfn main()")
        );
    }

    #[test]
    fn test_clear_lsp_hover_forgets_diagnostics() {
        let (mut app, _) = DemoApp::new();
        app.lsp_hover_diagnostics = Some("**Error**: x".to_string());

        app.clear_lsp_hover();

        assert!(app.lsp_hover_diagnostics.is_none());
    }

    #[test]
    #[allow(clippy::unwrap_used)]
    fn test_drain_lsp_events_diagnostics_reach_the_matching_editor() {
        let (mut app, _) = DemoApp::new();
        let active = app.active_tab_id;
        let tab = app.tabs.iter_mut().find(|tab| tab.id == active).unwrap();
        tab.editor.attach_lsp(
            Box::new(NullLspClient),
            LspDocument::new("file:///tmp/main.rs", "rust"),
        );
        let (tx, rx) = mpsc::channel();
        app.lsp_events = Some(rx);
        tx.send(LspEvent::Diagnostics {
            uri: "file:///tmp/other.rs".to_string(),
            diagnostics: vec![error_at_start()],
        })
        .unwrap();
        tx.send(LspEvent::Diagnostics {
            uri: "file:///tmp/main.rs".to_string(),
            diagnostics: vec![error_at_start()],
        })
        .unwrap();

        let _ = app.drain_lsp_events();

        let tab = app.tabs.iter().find(|tab| tab.id == active).unwrap();
        assert_eq!(tab.editor.diagnostics(), &[error_at_start()]);
    }

    #[test]
    #[allow(clippy::unwrap_used)]
    fn test_detach_lsp_for_editor_clears_diagnostics() {
        let (mut app, _) = DemoApp::new();
        let active = app.active_tab_id;
        let tab = app.tabs.iter_mut().find(|tab| tab.id == active).unwrap();
        tab.editor.set_diagnostics(vec![error_at_start()]);

        app.detach_lsp_for_editor(active);

        let tab = app.tabs.iter().find(|tab| tab.id == active).unwrap();
        assert!(tab.editor.diagnostics().is_empty());
    }

    #[test]
    #[allow(clippy::unwrap_used)]
    fn test_drain_lsp_events_completion_shows_overlay() {
        let (mut app, _) = DemoApp::new();
        let (tx, rx) = mpsc::channel();
        app.lsp_events = Some(rx);
        tx.send(LspEvent::Completion {
            items: vec!["foo".into(), "bar".into()],
        })
        .unwrap();

        let _ = app.drain_lsp_events();

        assert!(app.lsp_overlay.completion_visible);
        assert_eq!(app.lsp_overlay_editor, Some(app.active_tab_id));
    }

    #[test]
    #[allow(clippy::unwrap_used)]
    fn test_drain_lsp_events_progress_done_removes_entry() {
        let (mut app, _) = DemoApp::new();
        app.lsp_progress
            .entry("rust-analyzer".to_string())
            .or_default()
            .insert(
                "token-1".to_string(),
                LspProgress {
                    title: "Indexing".to_string(),
                    message: None,
                    percentage: Some(50),
                },
            );
        let (tx, rx) = mpsc::channel();
        app.lsp_events = Some(rx);
        tx.send(LspEvent::Progress {
            token: "token-1".to_string(),
            server_key: "rust-analyzer".to_string(),
            title: "Indexing".to_string(),
            message: None,
            percentage: None,
            done: true,
        })
        .unwrap();

        let _ = app.drain_lsp_events();

        assert!(!app.lsp_progress.contains_key("rust-analyzer"));
    }

    #[test]
    #[allow(clippy::unwrap_used)]
    fn test_drain_lsp_events_log_appends_message() {
        let (mut app, _) = DemoApp::new();
        let (tx, rx) = mpsc::channel();
        app.lsp_events = Some(rx);
        tx.send(LspEvent::Log {
            server_key: "gopls".to_string(),
            message: "started".to_string(),
        })
        .unwrap();

        let _ = app.drain_lsp_events();

        assert_eq!(
            app.log_messages.last().map(String::as_str),
            Some("[LSP] [gopls] started")
        );
    }

    #[test]
    fn test_drain_lsp_events_disconnected_sender_clears_receiver() {
        let (mut app, _) = DemoApp::new();
        let (tx, rx) = mpsc::channel::<LspEvent>();
        app.lsp_events = Some(rx);
        drop(tx);

        let _ = app.drain_lsp_events();

        assert!(app.lsp_events.is_none());
    }

    #[test]
    #[allow(clippy::unwrap_used)]
    fn test_drain_lsp_events_stops_at_the_per_tick_budget() {
        let (mut app, _) = DemoApp::new();
        let (tx, rx) = mpsc::channel();
        app.lsp_events = Some(rx);

        let queued = MAX_LSP_EVENTS_PER_TICK + 20;
        for index in 0..queued {
            tx.send(LspEvent::Log {
                server_key: "gopls".to_string(),
                message: index.to_string(),
            })
            .unwrap();
        }
        let logs_before = app.log_messages.len();

        let _ = app.drain_lsp_events();

        // One tick handles at most the budget, so a flooding server cannot
        // hold the UI thread here until the whole backlog is drained.
        assert_eq!(
            app.log_messages.len() - logs_before,
            MAX_LSP_EVENTS_PER_TICK
        );

        // The receiver must survive a budget-limited exit, or the remaining
        // events — and every later one — would be lost with it.
        assert!(app.lsp_events.is_some());

        // The leftovers arrive on the following ticks, in order.
        let _ = app.drain_lsp_events();
        assert_eq!(app.log_messages.len() - logs_before, queued);
        assert_eq!(
            app.log_messages.last().map(String::as_str),
            Some(format!("[LSP] [gopls] {}", queued - 1).as_str())
        );
    }

    // ---- process_lsp_hover_timers ----

    #[test]
    fn test_process_lsp_hover_timers_clears_pending_when_ready() {
        let (mut app, _) = DemoApp::new();
        let editor_id = app.active_tab_id;
        let position = LspPosition { line: 0, character: 0 };
        app.lsp_hover_anchor = Some((editor_id, position));
        app.lsp_hover_pending = Some(LspHoverPending {
            editor_id,
            position,
            pointer_position: None,
            point: Point::new(10.0, 10.0),
            ready_at: Instant::now() - Duration::from_millis(1),
        });

        app.process_lsp_hover_timers();

        assert!(app.lsp_hover_pending.is_none());
        // A fresh DemoApp has no LSP client attached, so the request cannot
        // be sent and the stale anchor is cleared instead of showing the
        // tooltip.
        assert!(app.lsp_hover_anchor.is_none());
    }

    #[test]
    fn test_process_lsp_hover_timers_keeps_pending_before_ready() {
        let (mut app, _) = DemoApp::new();
        let editor_id = app.active_tab_id;
        let position = LspPosition { line: 0, character: 0 };
        app.lsp_hover_pending = Some(LspHoverPending {
            editor_id,
            position,
            pointer_position: None,
            point: Point::new(10.0, 10.0),
            ready_at: Instant::now() + Duration::from_secs(60),
        });

        app.process_lsp_hover_timers();

        assert!(app.lsp_hover_pending.is_some());
    }

    #[test]
    fn test_process_lsp_hover_timers_hides_overlay_after_deadline() {
        let (mut app, _) = DemoApp::new();
        app.lsp_overlay.show_hover("docs".to_string());
        app.lsp_overlay_editor = Some(app.active_tab_id);
        app.lsp_hover_anchor =
            Some((app.active_tab_id, LspPosition { line: 0, character: 0 }));
        app.lsp_hover_hide_deadline =
            Some(Instant::now() - Duration::from_millis(1));

        app.process_lsp_hover_timers();

        assert!(!app.lsp_overlay.hover_visible);
        assert!(app.lsp_hover_anchor.is_none());
        assert!(app.lsp_hover_hide_deadline.is_none());
    }

    #[test]
    fn test_process_lsp_hover_timers_keeps_overlay_while_interactive() {
        let (mut app, _) = DemoApp::new();
        app.lsp_overlay.show_hover("docs".to_string());
        app.lsp_overlay.hover_interactive = true;
        app.lsp_overlay_editor = Some(app.active_tab_id);
        app.lsp_hover_hide_deadline =
            Some(Instant::now() - Duration::from_millis(1));

        app.process_lsp_hover_timers();

        assert!(app.lsp_overlay.hover_visible);
    }

    // ---- Escape closes the completion popup ----
    //
    // This shortcut is routed through `DemoApp::subscription`, not through a
    // widget, so the headless simulator in `ui_tests.rs` cannot reach it: the
    // messages it produces come from the widget tree alone. Driving `update`
    // with the event the subscription would have forwarded is what covers it.

    /// Builds the `Message` the subscription emits for a key press.
    fn key_pressed(key: iced::keyboard::Key) -> Message {
        Message::WindowEvent(iced::Event::Keyboard(
            iced::keyboard::Event::KeyPressed {
                key: key.clone(),
                modified_key: key,
                physical_key: iced::keyboard::key::Physical::Unidentified(
                    iced::keyboard::key::NativeCode::Unidentified,
                ),
                location: iced::keyboard::Location::Standard,
                modifiers: iced::keyboard::Modifiers::default(),
                text: None,
                repeat: false,
            },
        ))
    }

    /// Puts a completion popup on screen, the way an LSP response would.
    fn show_completions(app: &mut DemoApp) {
        app.lsp_overlay.set_completions(vec!["foo".to_string()], Point::ORIGIN);
        app.lsp_overlay_editor = Some(app.active_tab_id);
        assert!(app.lsp_overlay.completion_visible);
    }

    #[test]
    fn test_escape_closes_the_completion_popup() {
        let (mut app, _) = DemoApp::new();
        show_completions(&mut app);

        let _ = app.update(key_pressed(iced::keyboard::Key::Named(
            iced::keyboard::key::Named::Escape,
        )));

        assert!(!app.lsp_overlay.completion_visible);
        // No hover is showing, so the overlay is handed back entirely.
        assert!(app.lsp_overlay_editor.is_none());
    }

    #[test]
    fn test_escape_keeps_the_overlay_editor_while_hover_is_visible() {
        let (mut app, _) = DemoApp::new();
        show_completions(&mut app);
        app.lsp_overlay.show_hover("docs".to_string());

        let _ = app.update(key_pressed(iced::keyboard::Key::Named(
            iced::keyboard::key::Named::Escape,
        )));

        assert!(!app.lsp_overlay.completion_visible);
        // Escape dismisses the completions only; the tooltip still needs the
        // overlay to stay attached to this editor.
        assert!(app.lsp_overlay.hover_visible);
        assert_eq!(app.lsp_overlay_editor, Some(app.active_tab_id));
    }

    #[test]
    fn test_other_keys_leave_the_completion_popup_open() {
        let (mut app, _) = DemoApp::new();
        show_completions(&mut app);

        for key in [
            iced::keyboard::Key::Named(iced::keyboard::key::Named::Enter),
            iced::keyboard::Key::Named(iced::keyboard::key::Named::ArrowDown),
            iced::keyboard::Key::Character("a".into()),
        ] {
            let _ = app.update(key_pressed(key.clone()));
            assert!(
                app.lsp_overlay.completion_visible,
                "{key:?} must not dismiss the completions"
            );
        }
    }

    #[test]
    fn test_escape_is_a_no_op_without_a_completion_popup() {
        let (mut app, _) = DemoApp::new();
        app.lsp_overlay.show_hover("docs".to_string());
        app.lsp_overlay_editor = Some(app.active_tab_id);

        let _ = app.update(key_pressed(iced::keyboard::Key::Named(
            iced::keyboard::key::Named::Escape,
        )));

        // The Escape branch is gated on `completion_visible`, so a visible
        // tooltip must survive it untouched.
        assert!(app.lsp_overlay.hover_visible);
        assert_eq!(app.lsp_overlay_editor, Some(app.active_tab_id));
    }

    // ---- overlay helpers ----

    #[test]
    fn test_dismiss_completions_releases_the_overlay_without_a_hover() {
        let (mut app, _) = DemoApp::new();
        show_completions(&mut app);

        app.dismiss_completions();

        assert!(!app.lsp_overlay.completion_visible);
        assert!(app.lsp_overlay_editor.is_none());
    }

    #[test]
    fn test_accept_completion_inserts_and_suppresses_the_menu() {
        let (mut app, _) = DemoApp::new();
        if let Some(tab) = app.get_active_tab() {
            let _ = tab.editor.reset("fo");
            let _ = tab.editor.set_cursor(0, 2);
        }
        show_completions(&mut app);

        app.accept_completion(Some("foo".to_string()));

        let content = app.get_active_tab().map(|tab| tab.editor.content());
        assert_eq!(content.as_deref(), Some("foo"));
        assert!(!app.lsp_applying_completion);
        assert!(!app.lsp_overlay.completion_visible);
        assert!(app.lsp_overlay.completion_suppressed);
        assert!(app.lsp_overlay_editor.is_none());
    }

    #[test]
    fn test_schedule_hover_hide_sets_a_future_deadline() {
        let (mut app, _) = DemoApp::new();

        app.schedule_hover_hide(Duration::from_secs(60));

        assert!(
            app.lsp_hover_hide_deadline
                .is_some_and(|deadline| deadline > Instant::now())
        );
    }

    #[test]
    fn test_editor_mouse_exit_and_entry_drive_the_hide_deadline() {
        let (mut app, _) = DemoApp::new();
        let editor_id = app.active_tab_id;
        app.lsp_overlay.show_hover("docs".to_string());
        app.lsp_overlay_editor = Some(editor_id);

        app.handle_editor_mouse_exited(EditorId(editor_id.0 + 1));
        assert!(
            app.lsp_hover_hide_deadline.is_none(),
            "another editor does not own the tooltip"
        );

        app.handle_editor_mouse_exited(editor_id);
        assert!(app.lsp_hover_hide_deadline.is_some());

        app.handle_editor_mouse_entered(editor_id);
        assert!(app.lsp_hover_hide_deadline.is_none());
    }

    #[test]
    fn test_cursor_leaving_the_window_schedules_the_hover_hide() {
        let (mut app, _) = DemoApp::new();
        app.lsp_overlay.show_hover("docs".to_string());
        app.lsp_overlay.hover_interactive = true;

        app.handle_lsp_window_event(&Event::Mouse(mouse::Event::CursorLeft));

        assert!(!app.lsp_overlay.hover_interactive);
        assert!(app.lsp_hover_hide_deadline.is_some());
    }

    #[test]
    fn test_handle_lsp_overlay_hover_enter_and_exit() {
        let (mut app, _) = DemoApp::new();
        app.lsp_overlay.show_hover("docs".to_string());
        app.schedule_hover_hide(Duration::from_secs(60));

        let _ = app.handle_lsp_overlay(LspOverlayMessage::HoverEntered);
        assert!(app.lsp_overlay.hover_interactive);
        assert!(app.lsp_hover_hide_deadline.is_none());

        let _ = app.handle_lsp_overlay(LspOverlayMessage::HoverExited);
        assert!(!app.lsp_overlay.hover_interactive);
        assert!(app.lsp_hover_hide_deadline.is_some());
    }

    #[test]
    fn test_handle_lsp_overlay_selected_applies_the_clicked_item() {
        let (mut app, _) = DemoApp::new();
        if let Some(tab) = app.get_active_tab() {
            let _ = tab.editor.reset("");
        }
        show_completions(&mut app);

        let _ =
            app.handle_lsp_overlay(LspOverlayMessage::CompletionSelected(0));

        let content = app.get_active_tab().map(|tab| tab.editor.content());
        assert_eq!(content.as_deref(), Some("foo"));
        assert!(!app.lsp_overlay.completion_visible);
    }

    #[test]
    fn test_handle_lsp_overlay_closed_does_not_suppress_the_menu() {
        let (mut app, _) = DemoApp::new();
        show_completions(&mut app);

        let _ = app.handle_lsp_overlay(LspOverlayMessage::CompletionClosed);

        assert!(!app.lsp_overlay.completion_visible);
        assert!(!app.lsp_overlay.completion_suppressed);
        assert!(app.lsp_overlay_editor.is_none());
    }

    // ---- document formatting ----

    /// Builds a single-line edit replacing `start..end` on line 0.
    fn text_edit(
        start: u32,
        end: u32,
        text: &str,
    ) -> iced_code_editor::LspTextChange {
        iced_code_editor::LspTextChange {
            range: iced_code_editor::LspRange {
                start: LspPosition { line: 0, character: start },
                end: LspPosition { line: 0, character: end },
            },
            text: text.to_string(),
        }
    }

    /// A formatting request for `editor_id` that has not expired yet.
    fn fresh_pending(
        editor_id: EditorId,
        save_after: bool,
    ) -> LspFormatPending {
        LspFormatPending {
            editor_id,
            save_after,
            expires_at: Instant::now() + LSP_FORMAT_TIMEOUT,
        }
    }

    #[test]
    fn test_request_document_formatting_reports_failure_without_a_server() {
        let (mut app, _) = DemoApp::new();
        let editor_id = app.active_tab_id;

        assert!(!app.request_document_formatting(editor_id, false));
        assert!(app.lsp_format_pending.is_none());
    }

    #[test]
    fn test_request_document_formatting_refuses_a_second_request() {
        // Two replies racing to rewrite the same buffer: the second one would
        // be computed against text the first has already replaced.
        let (mut app, _) = DemoApp::new();
        let editor_id = app.active_tab_id;
        app.lsp_format_pending = Some(fresh_pending(editor_id, true));

        assert!(!app.request_document_formatting(editor_id, false));
        // The pending save must survive the refusal.
        assert!(
            app.lsp_format_pending
                .as_ref()
                .is_some_and(|pending| pending.save_after)
        );
    }

    #[test]
    fn test_process_lsp_format_timeout_waits_for_a_fresh_request() {
        let (mut app, _) = DemoApp::new();
        let editor_id = app.active_tab_id;
        app.lsp_format_pending = Some(fresh_pending(editor_id, true));

        let _ = app.process_lsp_format_timeout();

        assert!(app.lsp_format_pending.is_some());
    }

    #[test]
    fn test_process_lsp_format_timeout_gives_up_on_a_stale_request() {
        let (mut app, _) = DemoApp::new();
        let editor_id = app.active_tab_id;
        app.lsp_format_pending = Some(LspFormatPending {
            editor_id,
            save_after: true,
            expires_at: Instant::now() - Duration::from_millis(1),
        });

        let _ = app.process_lsp_format_timeout();

        assert!(app.lsp_format_pending.is_none());
        assert_eq!(
            app.log_messages.last().map(String::as_str),
            Some("[WARN] Formatting timed out")
        );
    }

    #[test]
    fn test_apply_formatting_edits_rewrites_the_editor_that_asked() {
        let (mut app, _) = DemoApp::new();
        let editor_id = app.active_tab_id;
        let _ =
            app.update(Message::TemplateSelected(editor_id, Template::Empty));
        let _ = app.update(Message::EditorEvent(
            editor_id,
            EditorMessage::Paste("x  =  1".to_string()),
        ));
        app.lsp_format_pending = Some(fresh_pending(editor_id, false));

        let _ = app.apply_formatting_edits(
            "file:///tmp/demo.lua",
            &[text_edit(0, 7, "x = 1")],
        );

        assert_eq!(
            app.get_tab(editor_id).map(|tab| tab.editor.content()),
            Some("x = 1".to_string())
        );
        assert!(app.lsp_format_pending.is_none());
    }

    #[test]
    fn test_apply_formatting_edits_drops_a_reply_nobody_is_waiting_for() {
        // The timeout already fired: the buffer these edits were computed
        // against is not necessarily the one on screen any more.
        let (mut app, _) = DemoApp::new();
        let editor_id = app.active_tab_id;
        let before = app.get_tab(editor_id).map(|tab| tab.editor.content());

        let _ = app.apply_formatting_edits(
            "file:///tmp/demo.lua",
            &[text_edit(0, 2, "!!")],
        );

        assert_eq!(
            app.get_tab(editor_id).map(|tab| tab.editor.content()),
            before
        );
    }
}
