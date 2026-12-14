//! Transparent canvas layer that turns key presses into editor messages.
//!
//! The dialogs (search, command palette, go-to-line) stack this layer above
//! their focused text input, so keys the input would otherwise swallow
//! (Escape merely unfocusing it, arrows moving its caret) reach the editor.

use iced::widget::canvas::{self, Canvas};
use iced::{
    Element, Event, Length, Rectangle, Renderer, Theme, keyboard, mouse,
};

use crate::canvas_editor::Message;

/// Canvas program that publishes the message `on_key` maps a keyboard event
/// to, capturing the event so the widgets below never see it.
///
/// It draws nothing.
struct KeyListener<F>(F);

impl<F> canvas::Program<Message> for KeyListener<F>
where
    F: Fn(&keyboard::Event) -> Option<Message>,
{
    type State = ();

    fn update(
        &self,
        _state: &mut Self::State,
        event: &Event,
        _bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        let Event::Keyboard(event) = event else { return None };
        (self.0)(event)
            .map(|message| canvas::Action::publish(message).and_capture())
    }

    fn draw(
        &self,
        _state: &Self::State,
        _renderer: &Renderer,
        _theme: &Theme,
        _bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        Vec::new()
    }
}

/// Builds a full-size, invisible layer that publishes `on_key(event)` for
/// each keyboard event it maps to a message.
///
/// Push it on top of a [`iced::widget::Stack`], above the focused input.
pub(crate) fn layer<'a, F>(on_key: F) -> Element<'a, Message>
where
    F: Fn(&keyboard::Event) -> Option<Message> + 'a,
{
    Canvas::new(KeyListener(on_key))
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

/// Returns `true` when `event` is a press of `named`.
///
/// # Examples
///
/// ```text
/// assert!(is_named_press(&escape_press, keyboard::key::Named::Escape));
/// ```
pub(crate) fn is_named_press(
    event: &keyboard::Event,
    named: keyboard::key::Named,
) -> bool {
    matches!(
        event,
        keyboard::Event::KeyPressed { key: keyboard::Key::Named(key), .. }
            if *key == named
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use canvas::Program;
    use keyboard::key::Named;

    fn press(named: Named) -> keyboard::Event {
        keyboard::Event::KeyPressed {
            key: keyboard::Key::Named(named),
            modified_key: keyboard::Key::Named(named),
            physical_key: keyboard::key::Physical::Unidentified(
                keyboard::key::NativeCode::Unidentified,
            ),
            location: keyboard::Location::Standard,
            modifiers: keyboard::Modifiers::empty(),
            text: None,
            repeat: false,
        }
    }

    fn update(
        listener: &KeyListener<impl Fn(&keyboard::Event) -> Option<Message>>,
        event: &Event,
    ) -> bool {
        listener
            .update(
                &mut (),
                event,
                Rectangle::default(),
                mouse::Cursor::Unavailable,
            )
            .is_some()
    }

    #[test]
    fn test_is_named_press_matches_only_that_key() {
        assert!(is_named_press(&press(Named::Escape), Named::Escape));
        assert!(!is_named_press(&press(Named::Enter), Named::Escape));
        let release =
            keyboard::Event::ModifiersChanged(keyboard::Modifiers::empty());
        assert!(!is_named_press(&release, Named::Escape));
    }

    #[test]
    fn test_listener_publishes_only_mapped_keyboard_events() {
        let listener = KeyListener(|event: &keyboard::Event| {
            is_named_press(event, Named::Escape)
                .then_some(Message::CloseGotoLine)
        });

        assert!(update(&listener, &Event::Keyboard(press(Named::Escape))));
        assert!(!update(&listener, &Event::Keyboard(press(Named::Enter))));
        assert!(!update(&listener, &Event::Mouse(mouse::Event::CursorLeft)));
    }
}
