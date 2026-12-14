//! LSP overlay UI components for displaying hover tooltips and completion menus.
//!
//! Provides [`LspOverlayState`] for storing overlay display state and
//! [`view_lsp_overlay`] for rendering it on top of a [`CodeEditor`].

use super::hover;
use crate::CodeEditor;
use crate::canvas_editor::features::actions::COPY_SHORTCUT;
use iced::theme::palette::mix;
use iced::time::{Duration, Instant};
use iced::widget::{
    Id, Space, button, column, container, mouse_area, row, scrollable, stack,
    text,
};
use iced::widget::{rich_text, span, text_editor};
use iced::{Border, Color, Element, Length, Point, Shadow, Theme};
use iced_font_awesome::{fa_icon, fa_icon_solid};

/// Maximum number of completion items shown at once in the menu.
const MAX_COMPLETION_ITEMS: usize = 8;
/// Height in pixels of each completion item row.
const COMPLETION_ITEM_HEIGHT: f32 = 20.0;

/// A completion label with display-only information supplied by the language server.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LspCompletion {
    /// Text used for filtering and insertion.
    pub label: String,
    /// Numeric LSP CompletionItemKind, when supplied.
    pub kind: Option<u8>,
    /// Signature or type displayed beside the label.
    pub detail: Option<String>,
}

impl From<&str> for LspCompletion {
    fn from(label: &str) -> Self {
        Self { label: label.to_owned(), ..Self::default() }
    }
}

/// State for the LSP overlay display (hover tooltips and completion menus).
///
/// This struct aggregates all display-related LSP state. Instantiate once in
/// your application and pass it to [`view_lsp_overlay`] for rendering.
///
/// # Example
///
/// ```
/// use iced_code_editor::LspOverlayState;
///
/// let mut state = LspOverlayState::new();
/// assert!(!state.hover_visible);
/// assert!(!state.completion_visible);
/// ```
pub struct LspOverlayState {
    hover: hover::Hover,
    metadata: Vec<LspCompletion>,
    filtered_indices: Vec<usize>,
    /// The hover text received from the LSP server.
    pub hover_text: Option<String>,
    /// Parsed markdown items derived from `hover_text`.
    pub hover_items: Vec<iced::widget::markdown::Item>,
    /// Whether the hover tooltip is currently visible.
    pub hover_visible: bool,
    /// Screen position where the hover tooltip should be rendered.
    pub hover_position: Option<Point>,
    /// Whether the mouse cursor is currently over the hover tooltip.
    pub hover_interactive: bool,
    /// All completion items received from the LSP server.
    pub all_completions: Vec<String>,
    /// Current filter string applied to completion items.
    pub completion_filter: String,
    /// Filtered completion items to display.
    pub completion_items: Vec<String>,
    /// Whether the completion menu is currently visible.
    pub completion_visible: bool,
    /// Index of the currently selected completion item.
    pub completion_selected: usize,
    /// Whether completion has been suppressed after applying an item.
    pub completion_suppressed: bool,
    /// Screen position of the completion menu anchor.
    pub completion_position: Option<Point>,
}

impl LspOverlayState {
    /// Creates a new [`LspOverlayState`] with all fields at their default values.
    ///
    /// # Example
    ///
    /// ```
    /// use iced_code_editor::LspOverlayState;
    ///
    /// let state = LspOverlayState::new();
    /// assert!(!state.hover_visible);
    /// assert!(!state.completion_visible);
    /// ```
    pub fn new() -> Self {
        Self {
            hover: hover::Hover::default(),
            metadata: Vec::new(),
            filtered_indices: Vec::new(),
            hover_text: None,
            hover_items: Vec::new(),
            hover_visible: false,
            hover_position: None,
            hover_interactive: false,
            all_completions: Vec::new(),
            completion_filter: String::new(),
            completion_items: Vec::new(),
            completion_visible: false,
            completion_selected: 0,
            completion_suppressed: false,
            completion_position: None,
        }
    }

    /// Sets the screen position where the hover tooltip should appear.
    ///
    /// Call this when dispatching a hover request to the LSP server.
    ///
    /// # Example
    ///
    /// ```
    /// use iced::Point;
    /// use iced_code_editor::LspOverlayState;
    ///
    /// let mut state = LspOverlayState::new();
    /// state.set_hover_position(Point::new(100.0, 200.0));
    /// assert_eq!(state.hover_position, Some(Point::new(100.0, 200.0)));
    /// ```
    pub fn set_hover_position(&mut self, point: Point) {
        self.hover_position = Some(point);
    }

    /// Displays a hover tooltip with the given text.
    ///
    /// Parses the text as markdown and marks the tooltip as visible.
    ///
    /// # Example
    ///
    /// ```
    /// use iced_code_editor::LspOverlayState;
    ///
    /// let mut state = LspOverlayState::new();
    /// state.show_hover("**bold** text".to_string());
    /// assert!(state.hover_visible);
    /// assert!(state.hover_text.is_some());
    /// ```
    pub fn show_hover(&mut self, text: String) {
        self.hover_items = iced::widget::markdown::parse(&text).collect();
        self.hover = hover::Hover::new(&self.hover_items, &text);
        self.hover_text = Some(text);
        self.hover_visible = true;
    }

    /// Applies selection and scrolling while keeping documentation read-only.
    pub fn hover_action(&mut self, action: text_editor::Action) {
        if !action.is_edit() {
            self.hover.menu_hovered = false;
            self.hover.content.perform(action);
        }
    }

    /// Returns the selection, or the whole displayed tooltip if nothing is selected.
    pub fn hover_copy_text(&self) -> String {
        self.hover
            .content
            .selection()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| self.hover.plain.clone())
    }

    /// Copies the selected text or the full tooltip and starts the checkmark timer.
    pub fn copy_hover<M>(&mut self) -> iced::Task<M> {
        self.hover.menu_hovered = false;
        let text = self.hover_copy_text();
        if text.is_empty() {
            return iced::Task::none();
        }
        self.hover.copied_at = Some(Instant::now());
        iced::clipboard::write(text)
    }

    /// Clears feedback only for the copy that started this timer.
    pub fn finish_hover_copy(&mut self, started: Instant) {
        if self.hover.copied_at == Some(started) {
            self.hover.copied_at = None;
        }
    }

    /// Tracks the pointer over the floating copy menu independently of the card.
    pub fn set_hover_menu_hovered(&mut self, hovered: bool) {
        self.hover.menu_hovered = hovered;
    }

    /// Whether the pointer is over either the tooltip or its copy menu.
    pub fn hover_engaged(&self) -> bool {
        self.hover_interactive || self.hover.menu_hovered
    }

    /// Clears all hover-related state.
    ///
    /// Resets hover text, items, visibility, position, and interaction flags.
    ///
    /// # Example
    ///
    /// ```
    /// use iced_code_editor::LspOverlayState;
    ///
    /// let mut state = LspOverlayState::new();
    /// state.show_hover("some text".to_string());
    /// state.clear_hover();
    /// assert!(!state.hover_visible);
    /// assert!(state.hover_text.is_none());
    /// ```
    pub fn clear_hover(&mut self) {
        self.hover = hover::Hover::default();
        self.hover_text = None;
        self.hover_items.clear();
        self.hover_visible = false;
        self.hover_position = None;
        self.hover_interactive = false;
    }

    /// Sets the completion items and their display position.
    ///
    /// Resets the selection to index 0 and applies the current filter.
    ///
    /// # Example
    ///
    /// ```
    /// use iced::Point;
    /// use iced_code_editor::LspOverlayState;
    ///
    /// let mut state = LspOverlayState::new();
    /// state.set_completions(
    ///     vec!["foo".to_string(), "bar".to_string()],
    ///     Point::ORIGIN,
    /// );
    /// assert_eq!(state.completion_items.len(), 2);
    /// ```
    pub fn set_completions(&mut self, items: Vec<String>, position: Point) {
        self.metadata.clear();
        self.all_completions = items;
        self.completion_selected = 0;
        self.completion_position = Some(position);
        self.filter_completions();
    }

    /// Shows completions with server-provided icons and details.
    pub fn set_completion_items(
        &mut self,
        items: Vec<LspCompletion>,
        position: Point,
    ) {
        self.set_completions(
            items.iter().map(|i| i.label.clone()).collect(),
            position,
        );
        self.metadata = items;
    }

    /// Clears all completion-related state.
    ///
    /// # Example
    ///
    /// ```
    /// use iced::Point;
    /// use iced_code_editor::LspOverlayState;
    ///
    /// let mut state = LspOverlayState::new();
    /// state.set_completions(vec!["foo".to_string()], Point::ORIGIN);
    /// state.clear_completions();
    /// assert!(!state.completion_visible);
    /// assert!(state.all_completions.is_empty());
    /// ```
    pub fn clear_completions(&mut self) {
        self.metadata.clear();
        self.filtered_indices.clear();
        self.all_completions.clear();
        self.completion_items.clear();
        self.completion_filter.clear();
        self.completion_visible = false;
        self.completion_suppressed = false;
    }

    /// Filters `all_completions` into `completion_items` using `completion_filter`.
    ///
    /// Updates `completion_visible` and clamps `completion_selected` if needed.
    ///
    /// # Example
    ///
    /// ```
    /// use iced::Point;
    /// use iced_code_editor::LspOverlayState;
    ///
    /// let mut state = LspOverlayState::new();
    /// state.set_completions(
    ///     vec!["foo".to_string(), "bar".to_string()],
    ///     Point::ORIGIN,
    /// );
    /// state.completion_filter = "fo".to_string();
    /// state.filter_completions();
    /// assert_eq!(state.completion_items, vec!["foo".to_string()]);
    /// ```
    pub fn filter_completions(&mut self) {
        let filter = self.completion_filter.to_lowercase();
        self.filtered_indices = self
            .all_completions
            .iter()
            .enumerate()
            .filter(|(_, item)| {
                filter.is_empty() || item.to_lowercase().contains(&filter)
            })
            .map(|(i, _)| i)
            .collect();
        self.completion_items = self
            .filtered_indices
            .iter()
            .map(|&i| self.all_completions[i].clone())
            .collect();
        self.completion_visible = !self.completion_items.is_empty();
        if self.completion_selected >= self.completion_items.len() {
            self.completion_selected =
                self.completion_items.len().saturating_sub(1);
        }
    }

    /// Navigates through the completion list by `delta` steps, wrapping at boundaries.
    ///
    /// # Example
    ///
    /// ```
    /// use iced::Point;
    /// use iced_code_editor::LspOverlayState;
    ///
    /// let mut state = LspOverlayState::new();
    /// state.set_completions(
    ///     vec!["a".to_string(), "b".to_string(), "c".to_string()],
    ///     Point::ORIGIN,
    /// );
    /// state.navigate(1);
    /// assert_eq!(state.completion_selected, 1);
    /// state.navigate(-1);
    /// assert_eq!(state.completion_selected, 0);
    /// ```
    pub fn navigate(&mut self, delta: i32) {
        if self.completion_items.is_empty() {
            return;
        }
        let len = self.completion_items.len();
        let current = self.completion_selected as i32;
        self.completion_selected =
            ((current + delta).rem_euclid(len as i32)) as usize;
    }

    /// Returns the currently selected completion item, if any.
    ///
    /// # Example
    ///
    /// ```
    /// use iced::Point;
    /// use iced_code_editor::LspOverlayState;
    ///
    /// let mut state = LspOverlayState::new();
    /// state.set_completions(vec!["foo".to_string()], Point::ORIGIN);
    /// assert_eq!(state.selected_item(), Some("foo"));
    /// ```
    pub fn selected_item(&self) -> Option<&str> {
        self.completion_items.get(self.completion_selected).map(String::as_str)
    }

    /// Returns the vertical scroll offset in pixels to keep the selected
    /// completion item visible when navigating with the keyboard.
    ///
    /// Pass the returned value to `scrollable::AbsoluteOffset::y`.
    ///
    /// # Example
    ///
    /// ```
    /// use iced::Point;
    /// use iced_code_editor::LspOverlayState;
    ///
    /// let mut state = LspOverlayState::new();
    /// state.set_completions(
    ///     vec!["a".to_string(), "b".to_string(), "c".to_string()],
    ///     Point::ORIGIN,
    /// );
    /// state.navigate(2);
    /// assert_eq!(state.scroll_offset_for_selected(), 40.0);
    /// ```
    pub fn scroll_offset_for_selected(&self) -> f32 {
        self.completion_selected as f32 * COMPLETION_ITEM_HEIGHT
    }
}

impl Default for LspOverlayState {
    fn default() -> Self {
        Self::new()
    }
}

/// Messages produced by LSP overlay UI interactions.
///
/// Use these in your application's `update` function to handle hover
/// and completion interactions, driving [`LspOverlayState`] with the matching
/// method ([`LspOverlayState::navigate`], [`LspOverlayState::clear_completions`],
/// and friends). The keyboard variants let a host route Up/Down/Enter to the
/// completion menu while it is open, instead of to the editor.
///
/// # Examples
///
/// ```
/// use iced::Point;
/// use iced_code_editor::{LspOverlayMessage, LspOverlayState};
///
/// let mut state = LspOverlayState::new();
/// state.set_completions(
///     vec!["main".to_string(), "map".to_string()],
///     Point::ORIGIN,
/// );
///
/// // Route the keyboard variants to the overlay while the menu is open.
/// let selected = match LspOverlayMessage::CompletionNavigateDown {
///     LspOverlayMessage::CompletionNavigateDown => {
///         state.navigate(1);
///         state.selected_item()
///     }
///     LspOverlayMessage::CompletionNavigateUp => {
///         state.navigate(-1);
///         state.selected_item()
///     }
///     _ => None,
/// };
/// assert_eq!(selected, Some("map"));
///
/// // Dismissing clears the menu.
/// state.clear_completions();
/// assert!(!state.completion_visible);
/// ```
#[derive(Debug, Clone)]
pub enum LspOverlayMessage {
    /// The mouse cursor entered the hover tooltip area.
    HoverEntered,
    /// Forward to [LspOverlayState::hover_action] for selection and scrolling.
    HoverAction(text_editor::Action),
    /// Copy via [LspOverlayState::copy_hover].
    HoverCopy,
    /// End the checkmark via [LspOverlayState::finish_hover_copy].
    HoverCopyExpired(Instant),
    /// Pointer entered or left the hover selection menu.
    HoverMenuHovered(bool),
    /// The mouse cursor exited the hover tooltip area.
    HoverExited,
    /// A completion item at the given index was clicked.
    CompletionSelected(usize),
    /// The completion menu was dismissed by clicking outside it.
    CompletionClosed,
    /// Navigate up in the completion list (e.g., keyboard Up arrow).
    CompletionNavigateUp,
    /// Navigate down in the completion list (e.g., keyboard Down arrow).
    CompletionNavigateDown,
    /// Confirm the currently highlighted completion item (e.g., Enter key).
    CompletionConfirm,
}

/// Measures the maximum pixel width of any line in the given text.
///
/// A hover tooltip is as wide as its widest line, so the whole text is
/// measured line by line rather than as one string — measuring it whole would
/// return the sum of every line's width. Measurement goes through the editor's
/// own metrics, so a CJK line is measured at its real double width.
///
/// # Arguments
///
/// * `editor` - The editor whose font metrics measure the text
/// * `text` - The hover text, possibly spanning several lines
///
/// # Returns
///
/// The width in pixels of the widest line, or `0.0` when `text` is empty
fn measure_hover_width(editor: &CodeEditor, text: &str) -> f32 {
    text.lines().map(|line| editor.measure_text_width(line)).fold(0.0, f32::max)
}

/// Renders LSP overlay elements (hover tooltip and completion menu) on top of a [`CodeEditor`].
///
/// Returns an [`Element`] containing the overlays positioned relative to the editor viewport.
/// The function maps [`LspOverlayMessage`] values to the application message type `M` via `f`.
///
/// # Arguments
///
/// * `state` — current overlay display state
/// * `editor` — the editor this overlay is associated with (used for viewport measurements)
/// * `theme` — the active Iced theme for styling
/// * `font_size` — font size in points for hover and completion text
/// * `line_height` — line height in pixels, used for vertical positioning
/// * `f` — mapping function from [`LspOverlayMessage`] to the app's message type
///
/// # Example
///
/// ```no_run
/// use iced_code_editor::{
///     CodeEditor, LspOverlayMessage, LspOverlayState, view_lsp_overlay,
/// };
///
/// struct App {
///     editor: CodeEditor,
///     overlay: LspOverlayState,
/// }
///
/// #[derive(Clone)]
/// enum Message {
///     Overlay(LspOverlayMessage),
/// }
///
/// fn view(app: &App) -> iced::Element<'_, Message> {
///     view_lsp_overlay(
///         &app.overlay,
///         &app.editor,
///         &iced::Theme::Dark,
///         14.0,
///         20.0,
///         Message::Overlay,
///     )
/// }
/// ```
pub fn view_lsp_overlay<'a, M: Clone + 'a>(
    state: &'a LspOverlayState,
    editor: &'a CodeEditor,
    theme: &'a Theme,
    font_size: f32,
    line_height: f32,
    f: impl Fn(LspOverlayMessage) -> M + 'a,
) -> Element<'a, M> {
    // The editor's dialogs are drawn inside its own stack, which the host
    // composes below this overlay. Step aside while one is open, otherwise the
    // hover card paints over the command palette and the completion layer's
    // full-size click catcher swallows the clicks meant for its rows.
    if editor.is_dialog_open() {
        return empty_overlay();
    }

    let layer = if state.completion_visible
        && !state.completion_items.is_empty()
        && !state.completion_suppressed
    {
        completion_layer(state, editor, theme, font_size, line_height, f)
    } else if state.hover_visible && !state.hover.plain.is_empty() {
        hover_layer(state, editor, font_size, line_height, f)
    } else {
        return empty_overlay();
    };
    stack![Space::new().width(Length::Fill).height(Length::Fill), layer].into()
}

fn panel(theme: &Theme) -> container::Style {
    let p = theme.palette();
    container::Style {
        background: Some(
            mix(
                p.background,
                p.text,
                if theme.extended_palette().is_dark { 0.024 } else { 0.012 },
            )
            .into(),
        ),
        text_color: Some(p.text),
        border: Border {
            color: p.text.scale_alpha(0.16),
            width: 1.,
            radius: 6.into(),
        },
        shadow: Shadow {
            color: Color::BLACK.scale_alpha(
                if theme.extended_palette().is_dark { 0.32 } else { 0.16 },
            ),
            offset: iced::Vector::new(0., 3.),
            blur_radius: 12.,
        },
        ..Default::default()
    }
}

// Bottom-align above the anchor so shrink-wrapped content stays next to it.
fn positioned<'a, M: 'a>(
    content: Element<'a, M>,
    x: f32,
    y: f32,
    above: bool,
) -> Element<'a, M> {
    let aligned = if above {
        container(content).align_bottom(y)
    } else {
        container(column![Space::new().height(y), content])
    };
    row![Space::new().width(x), aligned].into()
}

fn hover_layer<'a, M: Clone + 'a>(
    state: &'a LspOverlayState,
    editor: &CodeEditor,
    font_size: f32,
    line_height: f32,
    f: impl Fn(LspOverlayMessage) -> M + 'a,
) -> Element<'a, M> {
    let anchor = state.hover_position.unwrap_or(Point::ORIGIN);
    let width = (measure_hover_width(editor, &state.hover.plain) + 54.)
        .clamp(112., 560.)
        .min((editor.viewport_width() - 8.).max(1.));
    let x = anchor.x.clamp(0., (editor.viewport_width() - width - 4.).max(0.));
    let top = (anchor.y - editor.viewport_scroll())
        .clamp(0., editor.viewport_height());
    let bottom = top + line_height;
    let below = (editor.viewport_height() - bottom).max(0.);
    let above = top >= below || top >= line_height * 12. + 14.;
    let available = if above { top } else { below };
    let height = (available - 14.).max(1.).min(line_height * 12.);
    let enter = f(LspOverlayMessage::HoverEntered);
    let exit = f(LspOverlayMessage::HoverExited);
    let copy_message = f(LspOverlayMessage::HoverCopy);
    let icon: Element<'_, M> = if let Some(started) = state.hover.copied_at {
        let expired = f(LspOverlayMessage::HoverCopyExpired(started));
        iced::widget::sensor(fa_icon_solid("check").size(13_f32))
            .key(started)
            .delay(Duration::from_secs(2))
            .on_show(move |_| expired.clone())
            .into()
    } else {
        fa_icon("copy").size(13_f32).into()
    };
    let copied = state.hover.copied_at.is_some();
    let copy = button(container(icon).center(22))
        .padding(0)
        .on_press(copy_message.clone())
        .style(move |theme: &Theme, status| {
            let ink = if copied {
                theme.palette().success
            } else {
                theme.palette().text
            };
            let alpha = match status {
                button::Status::Hovered => 0.10,
                button::Status::Pressed => 0.18,
                _ => 0.,
            };
            button::Style {
                text_color: ink.scale_alpha(if copied || alpha > 0. {
                    1.
                } else {
                    0.72
                }),
                background: Some(ink.scale_alpha(alpha).into()),
                border: iced::border::rounded(4),
                ..Default::default()
            }
        });
    let menu_enter = f(LspOverlayMessage::HoverMenuHovered(true));
    let menu_exit = f(LspOverlayMessage::HoverMenuHovered(false));
    let body = text_editor(&state.hover.content)
        .size(font_size)
        .line_height(text::LineHeight::Absolute(line_height.into()))
        .wrapping(text::Wrapping::WordOrGlyph)
        .height(Length::Shrink)
        .max_height(height)
        .padding(0)
        .on_action(move |action| f(LspOverlayMessage::HoverAction(action)))
        .key_binding(|key| {
            use text_editor::Binding;
            // Consume editing shortcuts while the tooltip has focus so
            // typing or pasting cannot change the buffer underneath it.
            Binding::from_key_press(key).map(|binding| match binding {
                Binding::Copy
                | Binding::Select(_)
                | Binding::SelectAll
                | Binding::Move(_)
                | Binding::Unfocus => binding,
                _ => Binding::Sequence(Vec::new()),
            })
        })
        .highlight_with::<hover::Highlights>(
            state.hover.lines.clone(),
            hover::format,
        )
        .style(|theme, status| text_editor::Style {
            background: Color::TRANSPARENT.into(),
            border: Border::default(),
            value: theme.palette().text,
            selection: theme.palette().primary.scale_alpha(0.38),
            ..text_editor::default(theme, status)
        });
    // Keep the text editor at a stable widget-tree position. Wrapping it
    // after selection starts would lose both keyboard focus and drag state.
    let mut body = stack![body];
    if state.hover.content.selection().is_some_and(|s| !s.is_empty()) {
        let translations = editor.translations;
        let menu = iced_aw::ContextMenu::new(
            Space::new().width(Length::Fill).height(Length::Fill),
            move || {
                let item = button(
                    row![
                        fa_icon("copy").size(12_f32),
                        text(translations.context_menu_copy()).size(13),
                        Space::new().width(Length::Fill),
                        text(COPY_SHORTCUT).size(12),
                    ]
                    .spacing(8)
                    .align_y(iced::Alignment::Center),
                )
                .width(Length::Fill)
                .padding([5, 8])
                .on_press(copy_message.clone())
                .style(|theme: &Theme, status| {
                    let ink = theme.palette().text;
                    button::Style {
                        text_color: ink,
                        background: (status != button::Status::Active)
                            .then(|| ink.scale_alpha(0.12).into()),
                        border: iced::border::rounded(3),
                        ..Default::default()
                    }
                });
                mouse_area(container(item).padding(3).width(146).style(panel))
                    .on_enter(menu_enter.clone())
                    .on_exit(menu_exit.clone())
                    .into()
            },
        )
        .style(|_, _| iced_aw::style::context_menu::Style {
            background: Color::TRANSPARENT.into(),
        });
        body = body.push(menu);
    }
    let card = container(row![body, copy].spacing(8))
        .width(width)
        .padding(iced::Padding { left: 10., right: 6., top: 7., bottom: 7. })
        .style(panel);
    let card =
        iced::widget::opaque(mouse_area(card).on_enter(enter).on_exit(exit));
    positioned(card, x, if above { top } else { bottom }, above)
}

pub(super) fn accent(theme: &Theme) -> Color {
    let p = theme.palette();
    if theme.extended_palette().is_dark {
        mix(p.primary, p.text, 0.27)
    } else {
        iced::theme::palette::darken(p.primary, 0.12)
    }
}

fn completion_icon(kind: Option<u8>, theme: &Theme) -> (&'static str, Color) {
    let p = theme.palette();
    match kind {
        Some(2..=4) => ("cube", mix(accent(theme), p.danger, 0.38)),
        Some(5 | 6 | 10) => ("square-minus", accent(theme)),
        Some(7..=9 | 13 | 22) => ("cubes", p.warning),
        Some(14 | 15) => ("code", p.success),
        Some(17) => ("file", p.primary),
        Some(19) => ("folder", p.warning),
        Some(12 | 20 | 21) => ("diamond", p.success),
        _ => ("font", p.text.scale_alpha(0.6)),
    }
}

fn completion_layer<'a, M: Clone + 'a>(
    state: &'a LspOverlayState,
    editor: &CodeEditor,
    theme: &Theme,
    font_size: f32,
    line_height: f32,
    f: impl Fn(LspOverlayMessage) -> M,
) -> Element<'a, M> {
    let anchor = state.completion_position.unwrap_or(Point::ORIGIN);
    let width = (font_size * 30.)
        .clamp(280., 480.)
        .min((editor.viewport_width() - 8.).max(1.));
    let top = (anchor.y - editor.viewport_scroll())
        .clamp(0., editor.viewport_height());
    let bottom = top + line_height;
    let below = (editor.viewport_height() - bottom).max(0.);
    let desired = state.completion_items.len().min(MAX_COMPLETION_ITEMS) as f32
        * COMPLETION_ITEM_HEIGHT;
    let above = below < desired + 6. && top > below;
    let height = desired.min(((if above { top } else { below }) - 6.).max(1.));
    let x = anchor.x.clamp(0., (editor.viewport_width() - width - 4.).max(0.));
    let p = theme.palette();
    let query = state.completion_filter.to_ascii_lowercase();
    let rows =
        state.completion_items.iter().enumerate().map(|(index, label)| {
            let item = state
                .filtered_indices
                .get(index)
                .and_then(|i| state.metadata.get(*i));
            let selected = index == state.completion_selected;
            let (icon, color) =
                completion_icon(item.and_then(|i| i.kind), theme);
            let mut spans: Vec<text::Span<'_, ()>> = Vec::new();
            if !query.is_empty()
                && let Some(start) = label.to_ascii_lowercase().find(&query)
            {
                let end = start + query.len();
                spans.push(span(&label[..start]));
                spans.push(span(&label[start..end]).color(accent(theme)));
                spans.push(span(&label[end..]));
            } else {
                spans.push(span(label.as_str()));
            }
            if let Some(detail) = item
                .and_then(|i| i.detail.as_deref())
                .and_then(|d| d.lines().next())
                && detail != label
            {
                spans.push(
                    span(format!("  {detail}")).color(p.text.scale_alpha(0.62)),
                );
            }
            let label = rich_text(spans)
                .font(iced::Font::MONOSPACE)
                .size(font_size.clamp(11., 15.))
                .wrapping(text::Wrapping::None)
                .height(COMPLETION_ITEM_HEIGHT)
                .align_y(iced::Alignment::Center);
            button(
                row![
                    container(fa_icon_solid(icon).size(12_f32).color(color))
                        .center(18),
                    label
                ]
                .spacing(5)
                .align_y(iced::Alignment::Center),
            )
            .clip(true)
            .padding([0, 5])
            .width(Length::Fill)
            .height(COMPLETION_ITEM_HEIGHT)
            .on_press(f(LspOverlayMessage::CompletionSelected(index)))
            .style(move |theme: &Theme, status| {
                let p = theme.palette();
                let alpha = match status {
                    button::Status::Pressed => 0.19,
                    _ if selected => 0.13,
                    button::Status::Hovered => 0.07,
                    _ => 0.,
                };
                button::Style {
                    background: Some(p.text.scale_alpha(alpha).into()),
                    text_color: p.text,
                    border: Border {
                        width: if selected { 1. } else { 0. },
                        color: p.primary.scale_alpha(0.65),
                        radius: 4.into(),
                    },
                    ..Default::default()
                }
            })
            .into()
        });
    let list = scrollable(column(rows))
        .height(height)
        .direction(scrollable::Direction::Vertical(
            scrollable::Scrollbar::new().width(5).scroller_width(5),
        ))
        .id(Id::new("completion_scrollable"))
        .style(|theme, status| scrollable::Style {
            vertical_rail: crate::canvas_editor::render::view::scrollable_rail(
                Color::TRANSPARENT,
                theme.palette().text.scale_alpha(0.32),
                3.,
            ),
            ..scrollable::default(theme, status)
        });
    let menu = container(list).width(width).padding(3).style(panel);
    let outside = button(Space::new().width(Length::Fill).height(Length::Fill))
        .width(Length::Fill)
        .height(Length::Fill)
        .on_press(f(LspOverlayMessage::CompletionClosed))
        .style(|_, _| button::Style::default());
    stack![
        outside,
        positioned(menu.into(), x, if above { top } else { bottom }, above)
    ]
    .into()
}

/// Returns a zero-size placeholder element.
fn empty_overlay<'a, M: 'a>() -> Element<'a, M> {
    container(Space::new().width(Length::Shrink).height(Length::Shrink)).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::Point;

    /// Asserts two widths are equal within the layout epsilon, since
    /// `float_cmp` is denied crate-wide.
    fn assert_same_width(measured: f32, expected: f32) {
        assert_eq!(
            crate::canvas_editor::compare_floats(measured, expected),
            std::cmp::Ordering::Equal,
            "expected {expected}, measured {measured}"
        );
    }

    #[test]
    fn test_hover_width_is_the_widest_line_not_the_first_or_the_last() {
        // The tooltip has to fit its widest line. Measuring the text as one
        // string would sum every line instead, and taking the first or last
        // line would clip the others -- the middle line is the widest here so
        // all three mistakes are distinguishable.
        let editor = CodeEditor::new("", "rs");
        let text = "fn a()\nfn a_much_longer_signature()\nfn b()";

        assert_same_width(
            measure_hover_width(&editor, text),
            editor.measure_text_width("fn a_much_longer_signature()"),
        );
    }

    #[test]
    fn test_hover_width_of_a_single_line_is_that_line() {
        let editor = CodeEditor::new("", "rs");

        assert_same_width(
            measure_hover_width(&editor, "fn main()"),
            editor.measure_text_width("fn main()"),
        );
    }

    #[test]
    fn test_hover_width_of_empty_text_is_zero() {
        // `"".lines()` yields nothing, so the fold returns its seed. Pinned
        // because a tooltip sized from a `NEG_INFINITY` seed would not render.
        let editor = CodeEditor::new("", "rs");

        assert_same_width(measure_hover_width(&editor, ""), 0.0);
    }

    #[test]
    fn test_lsp_overlay_state_new() {
        let state = LspOverlayState::new();
        assert!(!state.hover_visible);
        assert!(!state.completion_visible);
        assert!(state.hover_text.is_none());
        assert!(state.completion_items.is_empty());
    }

    #[test]
    fn test_show_hover() {
        let mut state = LspOverlayState::new();
        state.show_hover("hello".to_string());
        assert!(state.hover_visible);
        assert_eq!(state.hover_text, Some("hello".to_string()));
    }

    #[test]
    fn test_clear_hover() {
        let mut state = LspOverlayState::new();
        state.show_hover("hello".to_string());
        state.hover_interactive = true;
        state.hover_position = Some(Point::ORIGIN);
        state.clear_hover();
        assert!(!state.hover_visible);
        assert!(state.hover_text.is_none());
        assert!(!state.hover_interactive);
        assert!(state.hover_position.is_none());
    }

    #[test]
    fn test_set_hover_position() {
        let mut state = LspOverlayState::new();
        state.set_hover_position(Point::new(10.0, 20.0));
        assert_eq!(state.hover_position, Some(Point::new(10.0, 20.0)));
    }

    #[test]
    fn test_set_completions() {
        let mut state = LspOverlayState::new();
        state.set_completions(
            vec!["foo".to_string(), "bar".to_string()],
            Point::ORIGIN,
        );
        assert_eq!(state.completion_items.len(), 2);
        assert!(state.completion_visible);
        assert_eq!(state.completion_selected, 0);
    }

    #[test]
    fn test_clear_completions() {
        let mut state = LspOverlayState::new();
        state.set_completions(vec!["foo".to_string()], Point::ORIGIN);
        state.clear_completions();
        assert!(!state.completion_visible);
        assert!(state.all_completions.is_empty());
        assert!(state.completion_items.is_empty());
    }

    #[test]
    fn test_filter_completions() {
        let mut state = LspOverlayState::new();
        state.set_completions(
            vec!["foo".to_string(), "bar".to_string(), "baz".to_string()],
            Point::ORIGIN,
        );
        state.completion_filter = "ba".to_string();
        state.filter_completions();
        assert_eq!(state.completion_items.len(), 2);
        assert!(state.completion_items.contains(&"bar".to_string()));
        assert!(state.completion_items.contains(&"baz".to_string()));
    }

    #[test]
    fn test_navigate() {
        let mut state = LspOverlayState::new();
        state.set_completions(
            vec!["a".to_string(), "b".to_string(), "c".to_string()],
            Point::ORIGIN,
        );
        state.navigate(1);
        assert_eq!(state.completion_selected, 1);
        state.navigate(-1);
        assert_eq!(state.completion_selected, 0);
        // Wrap around going up
        state.navigate(-1);
        assert_eq!(state.completion_selected, 2);
        // Wrap around going down
        state.navigate(1);
        assert_eq!(state.completion_selected, 0);
    }

    #[test]
    // The asserted offsets are `0.0` and exact multiples of
    // `COMPLETION_ITEM_HEIGHT` produced by a single multiplication, never by
    // accumulation, so they are bit-for-bit reproducible. An epsilon
    // comparison here would hide that exactness rather than protect anything.
    #[allow(clippy::float_cmp)]
    fn test_scroll_offset_for_selected() {
        let mut state = LspOverlayState::new();
        assert_eq!(state.scroll_offset_for_selected(), 0.0);
        state.set_completions(
            vec!["a".to_string(), "b".to_string(), "c".to_string()],
            Point::ORIGIN,
        );
        assert_eq!(state.scroll_offset_for_selected(), 0.0);
        state.navigate(1);
        assert_eq!(state.scroll_offset_for_selected(), COMPLETION_ITEM_HEIGHT);
        state.navigate(1);
        assert_eq!(
            state.scroll_offset_for_selected(),
            2.0 * COMPLETION_ITEM_HEIGHT
        );
    }

    #[test]
    fn test_selected_item() {
        let mut state = LspOverlayState::new();
        assert_eq!(state.selected_item(), None);
        state.set_completions(
            vec!["first".to_string(), "second".to_string()],
            Point::ORIGIN,
        );
        assert_eq!(state.selected_item(), Some("first"));
        state.navigate(1);
        assert_eq!(state.selected_item(), Some("second"));
    }

    #[test]
    fn hover_uses_display_text_and_rejects_edits() {
        let mut state = LspOverlayState::new();
        state.show_hover(
            "```lua\nfunction print(...any)\n```\n\n---\n\n输出到 `stdout`。"
                .into(),
        );
        let expected = "function print(...any)\n\n输出到 stdout。";
        assert_eq!(state.hover_copy_text(), expected);
        state.hover_action(text_editor::Action::SelectAll);
        state
            .hover_action(text_editor::Action::Edit(text_editor::Edit::Delete));
        assert_eq!(state.hover.content.selection().as_deref(), Some(expected));
        state.show_hover("下一条".into());
        assert_eq!(state.hover_copy_text(), "下一条");
        state.clear_hover();
        assert_eq!(state.hover_copy_text(), "");
    }

    #[test]
    fn copy_feedback_is_scoped_to_the_current_hover() {
        let mut state = LspOverlayState::new();
        state.show_hover("first".into());
        let _ = state.copy_hover::<()>();
        assert!(state.hover.copied_at.is_some());
        state.show_hover("second".into());
        assert!(state.hover.copied_at.is_none());
        let _ = state.copy_hover::<()>();
        state.finish_hover_copy(Instant::now() - Duration::from_secs(1));
        assert!(state.hover.copied_at.is_some());
        state.clear_hover();
        assert!(state.hover.copied_at.is_none());
    }

    #[test]
    fn hover_drag_shortcut_menu_and_repeated_button_feedback()
    -> Result<(), &'static str> {
        use iced::advanced::{clipboard, renderer::Headless};
        use iced::{Event, keyboard, mouse};
        use iced_runtime::user_interface::{Cache, UserInterface};

        #[derive(Default)]
        struct Clipboard(String);
        impl clipboard::Clipboard for Clipboard {
            fn read(&self, _: clipboard::Kind) -> Option<String> {
                None
            }
            fn write(&mut self, _: clipboard::Kind, text: String) {
                self.0 = text;
            }
        }
        let mut clipboard = Clipboard::default();
        let mut renderer =
            iced::futures::executor::block_on(iced::Renderer::new(
                iced::Font::DEFAULT,
                14.0.into(),
                Some("tiny-skia"),
            ))
            .ok_or("renderer unavailable")?;
        let editor = CodeEditor::new("", "lua").with_viewport_height(320.);
        let mut state = LspOverlayState::new();
        state.set_hover_position(Point::ORIGIN);
        state.show_hover("```lua\nprint(value)\n```\n\n中文文档".into());
        let mut cache = Cache::new();
        let button = Point::new(
            measure_hover_width(&editor, &state.hover.plain) + 37.,
            36.,
        );
        let mut copies = Vec::new();
        let menu = Point::new(48., 49.);
        let now = Instant::now();
        let redraw = |ms| {
            Event::Window(iced::window::Event::RedrawRequested(
                now + Duration::from_millis(ms),
            ))
        };
        let start = Point::new(11., 36.);
        let end = Point::new(11., 56.);
        let copy = keyboard::Event::KeyPressed {
            key: keyboard::Key::Character("c".into()),
            modified_key: keyboard::Key::Character("c".into()),
            physical_key: keyboard::key::Physical::Code(
                keyboard::key::Code::KeyC,
            ),
            location: keyboard::Location::Standard,
            modifiers: keyboard::Modifiers::COMMAND,
            text: None,
            repeat: false,
        };
        for (position, event) in [
            (
                start,
                Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            ),
            (end, Event::Mouse(mouse::Event::CursorMoved { position: end })),
            (
                end,
                Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            ),
            (end, Event::Keyboard(copy)),
            (
                start,
                Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right)),
            ),
            (
                start,
                Event::Mouse(mouse::Event::ButtonReleased(
                    mouse::Button::Right,
                )),
            ),
            (menu, Event::Mouse(mouse::Event::CursorMoved { position: menu })),
            (
                menu,
                Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            ),
            (
                menu,
                Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            ),
            (button, redraw(0)),
            (button, redraw(1500)),
            (
                button,
                Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            ),
            (
                button,
                Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            ),
            (button, redraw(1501)),
            (button, redraw(2100)),
            (button, redraw(3501)),
        ] {
            let view = view_lsp_overlay(
                &state,
                &editor,
                &Theme::Dark,
                14.,
                20.,
                |m| m,
            );
            let mut ui = UserInterface::build(
                view,
                iced::Size::new(640., 320.),
                cache,
                &mut renderer,
            );
            let mut messages = Vec::new();
            let _ = ui.update(
                std::slice::from_ref(&event),
                mouse::Cursor::Available(position),
                &mut renderer,
                &mut clipboard,
                &mut messages,
            );
            cache = ui.into_cache();
            for message in messages {
                match message {
                    LspOverlayMessage::HoverAction(action) => {
                        state.hover_action(action)
                    }
                    LspOverlayMessage::HoverCopy => {
                        copies.push(state.hover_copy_text());
                        let _ = state.copy_hover::<()>();
                    }
                    LspOverlayMessage::HoverCopyExpired(stamp) => {
                        assert_eq!(event, redraw(3501));
                        state.finish_hover_copy(stamp);
                    }
                    LspOverlayMessage::HoverMenuHovered(hovered) => {
                        state.set_hover_menu_hovered(hovered)
                    }
                    _ => {}
                }
            }
        }
        assert_eq!(clipboard.0, "print(value)\n");
        assert_eq!(copies, [clipboard.0.as_str(), clipboard.0.as_str()]);
        assert!(state.hover.copied_at.is_none());
        assert!(!state.hover.menu_hovered);
        Ok(())
    }
}
