//! LSP (Language Server Protocol) UI components.
//!
//! This module provides the UI integration point for LSP overlay features such as
//! hover tooltips and auto-completion menus.

use crate::app::{DemoApp, Message};
use crate::types::EditorId;
use iced::Element;
use iced::widget::Space;

/// Creates overlay UI elements for LSP features (hover tooltips and completion menus).
///
/// Returns an empty element when:
/// - Running on WebAssembly (LSP not available)
/// - This editor does not have LSP overlay focus
///
/// Otherwise delegates to [`iced_code_editor::view_lsp_overlay`].
#[cfg(not(target_arch = "wasm32"))]
pub fn view_lsp_overlay(
    app: &DemoApp,
    editor_id: EditorId,
) -> Element<'_, Message> {
    if app.lsp_overlay_editor != Some(editor_id) {
        return Space::new().into();
    }
    let Some(tab) = app.find_tab(editor_id) else {
        return Space::new().into();
    };

    iced_code_editor::view_lsp_overlay(
        &app.lsp_overlay,
        &tab.editor,
        &app.current_theme,
        app.current_font_size,
        app.current_line_height,
        Message::LspOverlay,
    )
}

/// Creates overlay UI elements for LSP features: always empty on WebAssembly,
/// where no language server can run.
#[cfg(target_arch = "wasm32")]
pub fn view_lsp_overlay(
    _app: &DemoApp,
    _editor_id: EditorId,
) -> Element<'_, Message> {
    Space::new().into()
}
