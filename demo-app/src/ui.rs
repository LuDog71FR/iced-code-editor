mod lsp;

use crate::app::{DemoApp, EditorTab, Message};
use crate::log_highlighter::{LogHighlighter, LogPalette};
use crate::types::{EditorToggle, FontOption, LanguageOption, Template};
use iced::advanced::text::highlighter;
use iced::widget::{
    Space, button, center, checkbox, column, container, mouse_area, pick_list,
    row, scrollable, slider, stack, text, text_editor, text_input,
};
use iced::{Color, Element, Length, Theme};
use iced_code_editor::IndentStyle;

/// Renders the user interface.
pub fn view(app: &DemoApp) -> Element<'_, Message> {
    let palette = app.current_theme.extended_palette();
    let text_color = palette.background.base.text;

    // Toolbar
    let toolbar = row![
        button(text("Open")).on_press(Message::OpenFile),
        button(text("Save")).on_press(Message::SaveFile),
        button(text("Save As")).on_press(Message::SaveFileAs),
        button(text("Run")).on_press(Message::RunCode),
        button(text("+ New Tab")).on_press(Message::NewTab),
        Space::new().width(Length::Fill),
        mouse_area(
            text_input("Input for testing focus ...", &app.text_input_value)
                .on_input(Message::TextInputChanged)
                .width(200)
        )
        .on_press(Message::TextInputClicked),
        Space::new().width(10),
        button(text("Settings")).on_press(Message::ToggleSettings),
    ]
    .spacing(10)
    .padding(10)
    .align_y(iced::Center);

    // Error message if any
    let error_bar = if let Some(err) = &app.error_message {
        container(text(format!("Error: {}", err)).style(|_| text::Style {
            color: Some(Color::from_rgb(1.0, 0.3, 0.3)),
        }))
        .padding(5)
        .width(Length::Fill)
    } else {
        container(text("")).height(0)
    };

    // Tab Bar
    let tabs_list = row(app
        .tabs
        .iter()
        .map(|tab| view_tab_header(tab, tab.id == app.active_tab_id))
        .collect::<Vec<_>>())
    .spacing(2);

    let tab_height = 38.0;
    let tab_scrollbar_height = 12.0;
    let tab_bar_height = if app.tabs_overflow {
        tab_height + tab_scrollbar_height
    } else {
        tab_height
    };

    let tab_bar = scrollable(tabs_list)
        .direction(scrollable::Direction::Horizontal(
            scrollable::Scrollbar::new(),
        ))
        .height(tab_bar_height)
        .style(|theme: &Theme, _status| {
            let palette = theme.extended_palette();
            scrollable::Style {
                container: container::Style {
                    background: Some(palette.background.weak.color.into()),
                    ..Default::default()
                },
                vertical_rail: tab_bar_rail(theme),
                horizontal_rail: tab_bar_rail(theme),
                gap: None,
                auto_scroll: scrollable::AutoScroll {
                    background: Color::TRANSPARENT.into(),
                    border: iced::Border::default(),
                    shadow: iced::Shadow::default(),
                    icon: Color::TRANSPARENT,
                },
            }
        });

    // File path display below tabs
    let active_tab = app.find_tab(app.active_tab_id);
    let file_path_display: Element<'_, Message> = if let Some(tab) = active_tab
    {
        let path_text = tab
            .file_path
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "Untitled".to_string());

        container(text(path_text).size(12).style(move |_| text::Style {
            color: Some(palette.background.weak.text),
        }))
        .padding([4, 10])
        .width(Length::Fill)
        .style(move |theme: &Theme| {
            let palette = theme.extended_palette();
            container::Style {
                background: Some(palette.background.weak.color.into()),
                border: iced::Border {
                    width: 1.0,
                    color: palette.background.strong.color,
                    ..iced::Border::default()
                },
                ..Default::default()
            }
        })
        .into()
    } else {
        container(text("")).height(0).into()
    };

    // Editor Pane
    let editor_pane = if let Some(tab) = active_tab {
        view_editor_pane(app, tab)
    } else {
        container(text("No open tabs").size(20))
            .width(Length::Fill)
            .height(Length::Fill)
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .into()
    };

    // Output view
    let title_bar_style = palette.background.weak.color;
    let output_title = container(
        text("Output").style(move |_| text::Style { color: Some(text_color) }),
    )
    .padding(5)
    .width(Length::Fill)
    .style(move |_| container::Style {
        background: Some(iced::Background::Color(title_bar_style)),
        ..Default::default()
    });

    let output_content = container(view_output_pane(app, text_color))
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| container::Style {
            background: Some(iced::Background::Color(
                palette.background.base.color,
            )),
            ..Default::default()
        });

    let output_view = column![output_title, output_content]
        .spacing(0)
        .width(Length::Fill)
        .height(Length::FillPortion(3)); // 30% of available height

    // Main layout
    let content = container(
        column![
            toolbar,
            error_bar,
            tab_bar,
            file_path_display,
            editor_pane,
            output_view
        ]
        .spacing(2)
        .width(Length::Fill)
        .height(Length::Fill),
    )
    .style(move |_| container::Style {
        background: Some(iced::Background::Color(
            palette.background.base.color,
        )),
        ..Default::default()
    })
    .width(Length::Fill)
    .height(Length::Fill);

    if app.show_settings {
        let modal = center(
            container(
                column![
                    text("Settings").size(24),
                    settings_row(
                        "Font:",
                        pick_list(
                            FontOption::ALL,
                            Some(app.current_font),
                            Message::FontChanged
                        )
                    ),
                    settings_row(
                        format!("Size: {:.0}", app.current_font_size),
                        slider(
                            10.0..=30.0,
                            app.current_font_size,
                            Message::FontSizeChanged
                        )
                        .width(150)
                    ),
                    checkbox(app.auto_adjust_line_height)
                        .label("Auto-adjust Line Height")
                        .on_toggle(Message::ToggleAutoLineHeight),
                    settings_row(
                        format!("Height: {:.1}", app.current_line_height),
                        slider(
                            10.0..=50.0,
                            app.current_line_height,
                            Message::LineHeightChanged
                        )
                        .width(150)
                    ),
                    settings_row(
                        "Language:",
                        pick_list(
                            LanguageOption::ALL,
                            Some(LanguageOption::from(app.current_language)),
                            Message::LanguageChanged
                        )
                    ),
                    settings_row(
                        "Theme:",
                        pick_list(
                            Theme::ALL,
                            Some(app.current_theme.clone()),
                            Message::ThemeChanged
                        )
                    ),
                    button("Close").on_press(Message::ToggleSettings)
                ]
                .spacing(20)
                .padding(20),
            )
            .style(move |_| container::Style {
                background: Some(iced::Background::Color(
                    palette.background.weak.color,
                )),
                border: iced::Border {
                    color: palette.primary.base.color,
                    width: 1.0,
                    radius: 10.0.into(),
                },
                ..Default::default()
            }),
        );

        stack![
            content,
            mouse_area(
                container(
                    Space::new().width(Length::Fill).height(Length::Fill)
                )
                .style(|_| container::Style {
                    background: Some(
                        Color::from_rgba(0.0, 0.0, 0.0, 0.5).into()
                    ),
                    ..Default::default()
                })
            )
            .on_press(Message::ToggleSettings),
            modal
        ]
        .into()
    } else {
        content.into()
    }
}

/// Style of the tab bar's scrollbar rails, shared by both directions.
fn tab_bar_rail(theme: &Theme) -> scrollable::Rail {
    let palette = theme.extended_palette();
    let border = iced::Border {
        radius: 4.0.into(),
        width: 0.0,
        color: Color::TRANSPARENT,
    };
    scrollable::Rail {
        background: Some(palette.background.weak.color.into()),
        border,
        scroller: scrollable::Scroller {
            background: palette.primary.weak.color.into(),
            border,
        },
    }
}

/// Renders one row of the settings modal: a fixed-width label, then its
/// control.
fn settings_row<'a>(
    label: impl text::IntoFragment<'a>,
    control: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    row![text(label).width(80), control.into()]
        .spacing(10)
        .align_y(iced::Center)
        .into()
}

fn view_tab_header(tab: &EditorTab, is_active: bool) -> Element<'_, Message> {
    let label_text = text(tab.label()).size(14).style(move |theme: &Theme| {
        let palette = theme.extended_palette();
        text::Style {
            color: Some(if is_active {
                palette.background.base.text
            } else {
                let mut color = palette.background.base.text;
                color.a = 0.6;
                color
            }),
        }
    });

    let close_btn = button(text("×").size(16))
        .on_press(Message::CloseTab(tab.id))
        .padding(0)
        .width(20)
        .style(button::text);

    // Active tab indicator (top line)
    let indicator: Element<'_, Message> = if is_active {
        container(Space::new())
            .width(Length::Fill)
            .height(2)
            .style(move |theme: &Theme| {
                let palette = theme.extended_palette();
                container::Style {
                    background: Some(palette.primary.base.color.into()),
                    ..Default::default()
                }
            })
            .into()
    } else {
        container(Space::new()).width(Length::Fill).height(2).into()
    };

    let content = column![
        indicator,
        container(
            row![
                button(label_text)
                    .on_press(Message::SelectTab(tab.id))
                    .style(button::text),
                close_btn
            ]
            .spacing(5)
            .align_y(iced::Center)
        )
        .padding([3, 10])
        .height(Length::Fill)
    ]
    .spacing(0);

    container(content)
        .height(38)
        .style(move |theme: &Theme| {
            let palette = theme.extended_palette();
            container::Style {
                background: Some(
                    if is_active {
                        palette.background.base.color
                    } else {
                        palette.background.weak.color
                    }
                    .into(),
                ),
                border: iced::Border {
                    width: 1.0,
                    color: palette.background.strong.color,
                    ..iced::Border::default()
                },
                ..Default::default()
            }
        })
        .into()
}

/// Renders the editor pane content.
pub fn view_editor_pane<'a>(
    app: &'a DemoApp,
    tab: &'a EditorTab,
) -> Element<'a, Message> {
    let editor_id = tab.id;
    let editor = &tab.editor;

    // We assume these settings are global for now, but could be per-tab
    let current_indent_style = editor.indent_style();

    // Template picker using pick_list
    let template_picker =
        pick_list(Template::ALL, None::<Template>, move |template| {
            Message::TemplateSelected(editor_id, template)
        })
        .placeholder("Choose template...")
        .text_size(14);

    // One checkbox per `EditorToggle`, in place of thirteen near-identical
    // `checkbox(...).on_toggle(...)` blocks that used to live here.
    let toggle_checkboxes: Vec<Element<'_, Message>> = EditorToggle::ALL
        .into_iter()
        .map(|toggle| {
            checkbox(toggle.is_enabled(editor))
                .label(toggle.label())
                .on_toggle(move |b| Message::ToggleEditor(editor_id, toggle, b))
                .width(226)
                .text_size(14)
                .into()
        })
        .collect();

    // Indent style pick_list
    let indent_style_picker = pick_list(
        IndentStyle::ALL.as_slice(),
        Some(current_indent_style),
        move |style| Message::IndentStyleChanged(editor_id, style),
    )
    .text_size(14);

    // Active grammar, as resolved by the highlighter rather than as requested:
    // it also reports the plain-text fallback for an unknown extension.
    let language_indicator =
        text(editor.syntax_name()).size(14).style(|theme: &Theme| {
            let palette = theme.extended_palette();
            text::Style { color: Some(palette.background.strong.color) }
        });

    let lsp_status = view_lsp_status(app, tab);

    // Editor in a constrained container
    let editor_view = container(
        editor.view().map(move |e| Message::EditorEvent(editor_id, e)),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .clip(true)
    .style(|_| container::Style {
        border: iced::Border {
            color: Color::from_rgb(0.3, 0.3, 0.35),
            width: 1.0,
            radius: 0.0.into(),
        },
        ..Default::default()
    });

    let overlay = lsp::view_lsp_overlay(app, editor_id);
    let editor_stack: Element<'_, Message> =
        stack![editor_view, overlay].into();
    let editor_stack = mouse_area(editor_stack)
        .on_enter(Message::EditorMouseEntered(editor_id))
        .on_exit(Message::EditorMouseExited(editor_id));

    // Single button that expands/collapses the options dropdown panel,
    // replacing the long row of individual checkboxes.
    let options_button = button(
        text(if app.show_editor_options {
            "Options ▲"
        } else {
            "Options ▼"
        })
        .size(14),
    )
    .on_press(Message::ToggleEditorOptions)
    .style(button::secondary);

    let options_panel: Element<'_, Message> = if app.show_editor_options {
        container(
            row(toggle_checkboxes)
                .spacing(10)
                .padding(10)
                .wrap()
                .vertical_spacing(8),
        )
        .style(|theme: &Theme| {
            let palette = theme.extended_palette();
            container::Style {
                background: Some(palette.background.weak.color.into()),
                border: iced::Border {
                    color: palette.background.strong.color,
                    width: 1.0,
                    radius: 6.0.into(),
                },
                ..Default::default()
            }
        })
        .into()
    } else {
        Space::new().into()
    };

    container(
        column![
            row![
                template_picker,
                Space::new().width(10),
                indent_style_picker,
                Space::new().width(10),
                options_button,
                Space::new().width(10),
                language_indicator,
                Space::new().width(10),
                lsp_status
            ]
            .padding(10)
            .align_y(iced::Center),
            options_panel,
            editor_stack,
        ]
        .spacing(5)
        .width(Length::Fill)
        .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::FillPortion(7))
    .into()
}

/// Renders the LSP status shown in the editor pane's toolbar: the attached
/// server and its progress, or why there is none.
#[cfg(not(target_arch = "wasm32"))]
fn view_lsp_status<'a>(
    app: &'a DemoApp,
    tab: &'a EditorTab,
) -> Element<'a, Message> {
    if !tab.editor.lsp_enabled() {
        Space::new().into()
    } else if let Some(key) = tab.lsp_server_key {
        let (status_text, is_working, is_finishing) =
            if let Some(progress_map) = app.lsp_progress.get(key) {
                if let Some(progress) = progress_map.values().next() {
                    let percent_val = progress.percentage.unwrap_or(0);
                    if percent_val >= 100 {
                        (format!("LSP: {} (Finishing...)", key), true, true)
                    } else {
                        let percent = progress
                            .percentage
                            .map(|p| format!(" {}%", p))
                            .unwrap_or_default();
                        let msg = progress
                            .message
                            .as_ref()
                            .map(|m| format!(": {}", m))
                            .unwrap_or_default();
                        (
                            format!(
                                "LSP: {} ({}{}{})",
                                key, progress.title, msg, percent
                            ),
                            true,
                            false,
                        )
                    }
                } else {
                    (format!("LSP: {}", key), false, false)
                }
            } else {
                (format!("LSP: {}", key), false, false)
            };

        let spinner = if is_working {
            if is_finishing {
                text("✓").size(14).style(move |theme: &Theme| {
                    let palette = theme.extended_palette();
                    text::Style { color: Some(palette.success.base.color) }
                })
            } else {
                let frames = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
                let frame = frames[app.spinner_frame % frames.len()];
                text(frame).size(14).font(iced::font::Font::MONOSPACE).style(
                    move |theme: &Theme| {
                        let palette = theme.extended_palette();
                        text::Style { color: Some(palette.primary.base.color) }
                    },
                )
            }
        } else {
            text("●").size(14).style(move |theme: &Theme| {
                let palette = theme.extended_palette();
                text::Style { color: Some(palette.success.base.color) }
            })
        };

        row![
            spinner,
            text(status_text).size(14).style(move |theme: &Theme| {
                let palette = theme.extended_palette();
                text::Style { color: Some(palette.success.base.color) }
            })
        ]
        .spacing(5)
        .align_y(iced::Center)
        .into()
    } else {
        text("LSP: Inactive")
            .size(14)
            .style(move |theme: &Theme| {
                let palette = theme.extended_palette();
                text::Style { color: Some(palette.danger.base.color) }
            })
            .into()
    }
}

/// Renders the LSP status shown in the editor pane's toolbar; no language
/// server can run on WebAssembly.
#[cfg(target_arch = "wasm32")]
fn view_lsp_status<'a>(
    _app: &'a DemoApp,
    tab: &'a EditorTab,
) -> Element<'a, Message> {
    if tab.editor.lsp_enabled() {
        text("LSP: N/A").size(14).into()
    } else {
        Space::new().into()
    }
}

/// Renders a small toolbar button for the output pane.
fn output_toolbar_button(
    label: &str,
    message: Message,
) -> Element<'_, Message> {
    button(text(label).size(12))
        .on_press(message)
        .padding(4)
        .style(|theme: &iced::Theme, status| {
            let palette = theme.extended_palette();
            let pair = match status {
                iced::widget::button::Status::Hovered => palette.primary.weak,
                _ => palette.background.weak,
            };

            iced::widget::button::Style {
                background: Some(iced::Background::Color(pair.color)),
                text_color: pair.text,
                border: iced::Border {
                    radius: 4.0.into(),
                    ..Default::default()
                },
                ..Default::default()
            }
        })
        .into()
}

/// Renders the output pane content.
///
/// The log itself is a read-only [`text_editor`]: it accepts selection,
/// scrolling and `Ctrl+C`, while [`DemoApp::update`](crate::app::DemoApp)
/// drops every editing action. Per-level coloring, which a plain
/// `text_editor` does not do, comes from [`LogHighlighter`].
pub fn view_output_pane(
    app: &DemoApp,
    text_color: Color,
) -> Element<'_, Message> {
    // Toolbar buttons aligned to the right
    let toolbar = row![
        Space::new().width(Length::Fill),
        output_toolbar_button("Copy", Message::CopyLog),
        output_toolbar_button("Clear", Message::ClearLog),
    ]
    .spacing(5)
    .padding(5)
    .align_y(iced::Center);

    // `LogPalette` doubles as the highlighter's settings, so deriving it from
    // the theme is also what makes switching the theme recolor the log.
    let palette = LogPalette::for_theme(&app.current_theme);

    let log_view = text_editor(&app.log_content)
        .on_action(Message::LogAction)
        .size(13)
        .padding(10)
        .height(Length::Fill)
        .highlight_with::<LogHighlighter>(palette, |color, _theme| {
            highlighter::Format { color: Some(*color), font: None }
        })
        .style(move |theme: &Theme, _status| {
            let theme_palette = theme.extended_palette();

            text_editor::Style {
                background: iced::Background::Color(Color::TRANSPARENT),
                border: iced::Border::default(),
                placeholder: theme_palette.background.strong.color,
                value: text_color,
                selection: theme_palette.primary.weak.color,
            }
        });

    column![toolbar, log_view].width(Length::Fill).height(Length::Fill).into()
}
