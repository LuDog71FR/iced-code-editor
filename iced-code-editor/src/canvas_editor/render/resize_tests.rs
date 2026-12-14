use super::*;
use iced::advanced::{Layout, layout, renderer::Headless, widget};

#[derive(Default)]
struct ScrollBounds {
    vertical: Option<(Size, Size, f32)>,
    scroll_to: Option<f32>,
}

impl widget::Operation for ScrollBounds {
    fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn widget::Operation)) {
        visit(self);
    }

    fn scrollable(
        &mut self,
        _: Option<&widget::Id>,
        bounds: Rectangle,
        content: Rectangle,
        translation: iced::Vector,
        state: &mut dyn widget::operation::Scrollable,
    ) {
        if self.vertical.is_none() {
            self.vertical =
                Some((bounds.size(), content.size(), translation.y));
            if self.scroll_to.is_some() {
                state.scroll_to(scrollable::AbsoluteOffset {
                    x: None,
                    y: self.scroll_to,
                });
            }
        }
    }
}

fn renderer() -> Result<iced::Renderer, &'static str> {
    iced::futures::executor::block_on(iced::Renderer::new(
        iced::Font::DEFAULT,
        iced::Pixels(13.0),
        Some("tiny-skia"),
    ))
    .ok_or("headless software renderer unavailable")
}

#[test]
fn relayout_rewraps_and_clamps_scroll_before_draw() -> Result<(), &'static str>
{
    let renderer = renderer()?;
    let mut editor = CodeEditor::new(
        &format!("{}target", "abcdefghijklmno\n".repeat(20)),
        "txt",
    );
    let narrow = editor.gutter_width() + 10.5 * editor.char_width();
    let wide = editor.gutter_width() + 20.5 * editor.char_width();
    let line = editor.line_height();
    let bottom = 16.0 * line;
    editor.update_drag_viewport(bottom, 25.0 * line, narrow);
    let mut view = editor.view();
    let mut tree = widget::Tree::new(&view);

    let mut initial = Some(bottom);
    // Reuse one widget tree, without any draw or scroll notifications.
    for (width, height, canvas_rows) in [
        (narrow, 25.0, 41.0),
        (wide, 25.0, 25.0),
        (narrow, 38.0, 41.0),
        (narrow, 55.0, 55.0),
        (narrow, 25.0, 41.0),
    ] {
        let size = Size::new(width, height * line);
        let node = view.as_widget_mut().layout(
            &mut tree,
            &renderer,
            &layout::Limits::new(Size::ZERO, size),
        );
        let mut probe =
            ScrollBounds { scroll_to: initial.take(), ..Default::default() };
        let mut operate = |probe: &mut ScrollBounds| {
            view.as_widget_mut().operate(
                &mut tree,
                Layout::new(&node),
                &renderer,
                probe,
            );
        };
        operate(&mut probe);
        let mut actual = ScrollBounds::default();
        operate(&mut actual);
        let (viewport, content, y) =
            actual.vertical.ok_or("missing scrollable")?;
        assert_eq!(viewport, size);
        assert_eq!(content, Size::new(width, canvas_rows * line));
        assert_eq!(editor.viewport_height(), viewport.height);
        assert_eq!(editor.viewport_width(), viewport.width);
        assert!((editor.viewport_scroll() - y).abs() < 0.01);
        let target_row = if width < wide { 40.0 } else { 20.0 };
        let point = iced::Point::new(
            editor.gutter_width() + 5.0 + 2.0 * editor.char_width(),
            (target_row + 0.5) * line,
        );
        assert_eq!(editor.calculate_cursor_from_point(point), Some((20, 2)));
        let (start, end) = editor.cache_window.get();
        assert!(start as f32 * line <= y);
        assert!(end as f32 * line >= y + viewport.height);
    }
    Ok(())
}

#[test]
fn horizontal_bar_changes_available_height_on_first_layout()
-> Result<(), &'static str> {
    let renderer = renderer()?;
    let mut editor = CodeEditor::new(&"a".repeat(100), "txt");
    editor.set_wrap_enabled(false);
    editor.horizontal_scroll_offset.set(30.0);
    let mut view = editor.view();
    let mut tree = widget::Tree::new(&view);
    for (width, height) in [(200.0, 288.0), (2000.0, 300.0), (200.0, 288.0)] {
        let size = Size::new(width, 300.0);
        let node = view.as_widget_mut().layout(
            &mut tree,
            &renderer,
            &layout::Limits::new(Size::ZERO, size),
        );
        let mut probe = ScrollBounds::default();
        view.as_widget_mut().operate(
            &mut tree,
            Layout::new(&node),
            &renderer,
            &mut probe,
        );
        let (viewport, content, _) =
            probe.vertical.ok_or("missing scrollable")?;
        assert_eq!(viewport, Size::new(width, height));
        assert_eq!(content, viewport);
        assert_eq!(editor.viewport_height(), height);
    }
    assert_eq!(editor.horizontal_scroll_offset.get(), 0.0);
    Ok(())
}

#[test]
fn drag_across_resize_keeps_the_logical_anchor() -> Result<(), &'static str> {
    let renderer = renderer()?;
    let mut editor = CodeEditor::new(
        &format!("{}target", "abcdefghijklmno\n".repeat(6)),
        "txt",
    );
    let mut tree = widget::Tree::new(editor.view());
    let line = editor.line_height();
    let char_width = editor.char_width();
    let gutter = editor.gutter_width();
    let left = mouse::Button::Left;
    for (columns, row, col, press) in [
        (20.5, 6.0, 2.0, true),
        (10.5, 12.0, 4.0, false),
        (20.5, 6.0, 5.0, false),
    ] {
        let size = Size::new(gutter + columns * char_width, 16.0 * line);
        let position = iced::Point::new(
            gutter + 5.0 + col * char_width,
            (row + 0.5) * line,
        );
        let event = if press {
            mouse::Event::ButtonPressed(left)
        } else {
            mouse::Event::CursorMoved { position }
        };
        let mut messages = Vec::new();
        {
            let mut view = editor.view();
            tree.diff(&view);
            let node = view.as_widget_mut().layout(
                &mut tree,
                &renderer,
                &layout::Limits::new(Size::ZERO, size),
            );
            view.as_widget_mut().update(
                &mut tree,
                &iced::Event::Mouse(event),
                Layout::new(&node),
                mouse::Cursor::Available(position),
                &renderer,
                &mut iced::advanced::clipboard::Null,
                &mut iced::advanced::Shell::new(&mut messages),
                &node.bounds(),
            );
        }
        for message in messages {
            let _ = editor.update(&message);
        }
        assert_eq!(editor.cursor_position(), (6, col as usize));
    }
    let _ = editor.update(&Message::MouseRelease);
    assert_eq!(editor.selected_text().as_deref(), Some("rge"));
    Ok(())
}
