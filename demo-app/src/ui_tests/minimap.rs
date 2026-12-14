//! Exercise the real Options checkbox and the minimap's canvas hit area.
use super::*;

#[test]
fn minimap_defaults_off_and_scrolls_without_moving_the_caret() {
    let (mut app, _) = DemoApp::new();
    let mut ui = Ui::new(&mut app);
    ui.open_editor_with(&"let answer = 42;\n".repeat(500));
    let width = |app: &DemoApp| {
        simulator(view(app)).find(code_canvas).unwrap_or_default().width
    };
    let full = width(ui.app);
    assert!(full > 0.0);
    assert!(
        !ui.app
            .get_active_tab()
            .is_some_and(|tab| tab.editor.minimap_enabled())
    );
    ui.toggle_option("Show minimap");
    let _ = ui.click("Options ▲");
    let messages: Vec<_> = {
        let mut widgets = simulator(view(ui.app));
        let code = widgets.find(code_canvas).unwrap_or_default();
        assert!(code.width < full);
        widgets.point_at(Point::new(
            code.x + code.width + 12.0,
            code.y + code.height * 0.75,
        ));
        let _ = widgets.simulate(iced_test::simulator::click());
        widgets.into_messages().collect()
    };
    for message in messages {
        ui.deliver(message);
    }
    assert!(ui.scroll_offset() > 0.0);
    assert_eq!(ui.cursor(), (0, 0));
    ui.toggle_option("Show minimap");
    let _ = ui.click("Options ▲");
    assert!((width(ui.app) - full).abs() < 0.1);
}

#[test]
fn minimap_drag_and_wheel_keep_editor_focus() -> Result<(), &'static str> {
    let (mut app, _) = DemoApp::new();
    let mut ui = Ui::new(&mut app);
    let tab = ui.app.get_active_tab().ok_or("missing editor tab")?;
    tab.editor.set_minimap_enabled(true);
    ui.open_editor_with(&"abc\n".repeat(500));
    let messages: Vec<_> = {
        let mut widgets = simulator(view(ui.app));
        let code = widgets.find(code_canvas).unwrap_or_default();
        let x = code.x + code.width + 12.0;
        widgets.point_at(Point::new(x, code.y + 3.0));
        let _ = widgets.simulate([Event::Mouse(mouse::Event::ButtonPressed(
            mouse::Button::Left,
        ))]);
        let position = Point::new(x, code.y + code.height);
        widgets.point_at(position);
        let _ = widgets.simulate([
            Event::Mouse(mouse::Event::CursorMoved { position }),
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
        ]);
        widgets.into_messages().collect()
    };
    for message in messages {
        ui.deliver(message);
    }
    let end = ui.scroll_offset();
    assert!(end > 8000.0, "dragging to the bottom should reach the last page");
    let messages: Vec<_> = {
        let mut widgets = simulator(view(ui.app));
        let code = widgets.find(code_canvas).unwrap_or_default();
        widgets.point_at(Point::new(code.x + code.width + 12., code.y + 20.));
        let _ = widgets.simulate([Event::Mouse(mouse::Event::WheelScrolled {
            delta: mouse::ScrollDelta::Pixels { x: 0.0, y: 100.0 },
        })]);
        widgets.into_messages().collect()
    };
    for message in messages {
        ui.deliver(message);
    }
    assert!((ui.scroll_offset() - end + 100.).abs() < 0.1);
    assert_eq!(ui.cursor(), (0, 0));
    let _ = ui.tap(Named::ArrowRight);
    assert_eq!(ui.cursor(), (0, 1));
    Ok(())
}
