//! Compact go-to-line dialog UI.

use iced::widget::{Space, Stack, button, container, row, text, text_input};
use iced::{Element, Length, keyboard};
use iced_font_awesome::fa_icon_solid;

use super::GotoLineState;
use crate::canvas_editor::Message;
use crate::canvas_editor::features::key_listener;

/// Builds the go-to-line input shown over the editor.
pub(crate) fn view(
    state: &GotoLineState,
    line_count: usize,
) -> Element<'_, Message> {
    if !state.is_open {
        return Space::new().into();
    }

    let line_input = text_input("1..N", &state.query)
        .id(state.input_id.clone())
        .on_input(Message::GotoLineChanged)
        .on_submit(Message::SubmitGotoLine)
        .padding(6)
        .width(Length::Fixed(110.0));

    let close_button = button(fa_icon_solid("xmark").size(10.0_f32))
        .on_press(Message::CloseGotoLine)
        .padding(4);

    let content = row![
        text(":").size(16),
        line_input,
        text(format!("/ {}", line_count.max(1))).size(12),
        close_button,
    ]
    .spacing(6)
    .align_y(iced::Alignment::Center);

    let dialog = container(content).padding(8).style(|theme| {
        let base = container::rounded_box(theme);
        container::Style {
            background: base.background.map(|background| match background {
                iced::Background::Color(color) => {
                    iced::Background::Color(iced::Color { a: 0.9, ..color })
                }
                _ => background,
            }),
            ..base
        }
    });

    Stack::new()
        .push(dialog)
        // Lets Escape close the dialog before the focused text input
        // consumes the key to merely unfocus itself.
        .push(key_listener::layer(|event| {
            key_listener::is_named_press(event, keyboard::key::Named::Escape)
                .then_some(Message::CloseGotoLine)
        }))
        .into()
}
