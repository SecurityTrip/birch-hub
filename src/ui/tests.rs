use super::*;
use birch_feed::Platform;
use gpui_kit::{
    Entity, TestAppContext, VisualTestContext, WindowOptions, test::TestWindowExt as _,
};

fn window(cx: &mut TestAppContext) -> (Entity<Hub>, &mut VisualTestContext) {
    cx.update(gpui_kit::init);
    let opening = cx.update(|cx| {
        gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| {
            cx.new(|cx| {
                let mut hub = Hub::new(None, Mode::Demo, cx);
                hub.library.platform = Some(Platform::WindowsX64);
                hub
            })
        })
    });
    let (window, hub) = cx.foreground_executor().block_test(opening).unwrap();
    let cx = VisualTestContext::from_window(window, cx).into_mut();
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    (hub, cx)
}

#[gpui_kit::test]
fn demo_shows_both_products_and_cannot_start_a_download(cx: &mut TestAppContext) {
    let (hub, cx) = window(cx);
    cx.update(|window, cx| {
        assert!(window.try_find("details-birch-hub").is_some());
        assert!(window.try_find("details-birchpad").is_some());
        assert!(window.try_find("to-tray").is_none());
        window.click("action-birchpad", cx);
    });
    assert!(hub.read_with(cx, |h, _| matches!(h.step, Step::Review(_))));
    cx.update(|window, cx| {
        assert!(window.try_find("download").is_none());
        assert!(window.try_find("apply").is_none());
        window.click("cancel", cx);
    });
    assert!(hub.read_with(cx, |h, _| matches!(h.step, Step::Idle)));
    cx.update(|w, cx| {
        w.click("action-birchpad", cx);
        w.press("escape", cx);
    });
    assert!(hub.read_with(cx, |h, _| matches!(h.step, Step::Idle)));
}

#[gpui_kit::test]
fn toggle_details_language_and_palette(cx: &mut TestAppContext) {
    let (hub, cx) = window(cx);
    let previous = hub.read_with(cx, |h, _| h.language());
    cx.update(|window, cx| window.click("details-birchpad", cx));
    assert!(hub.read_with(cx, |h, _| h.expanded.as_deref() == Some("birchpad")));
    cx.update(|window, cx| window.click("language", cx));
    assert_ne!(hub.read_with(cx, |h, _| h.language()), previous);
    cx.update(|window, cx| window.click("theme", cx));
    assert!(hub.read_with(cx, |h, _| h.preferences.dark));
    cx.update(|window, cx| window.click("details-birchpad", cx));
    assert!(hub.read_with(cx, |h, _| h.expanded.is_none()));
}

#[cfg(windows)]
#[gpui_kit::test]
fn tray_layout_fits_both_actions_in_the_popup(cx: &mut TestAppContext) {
    use gpui_kit::{Bounds, WindowBounds, px, size};
    cx.update(gpui_kit::init);
    let opening = cx.update(|cx| {
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(408.), px(322.)),
                cx,
            ))),
            ..WindowOptions::default()
        };
        gpui_kit::open_window(options, cx, |_, cx| {
            cx.new(|cx| {
                let mut app = Hub::new(None, Mode::Demo, cx);
                app.library.platform = Some(Platform::WindowsX64);
                app
            })
        })
    });
    let (window, _hub) = cx.foreground_executor().block_test(opening).unwrap();
    let cx = VisualTestContext::from_window(window, cx).into_mut();
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        for item in [
            "close-panel",
            "language",
            "theme",
            "refresh",
            "details-birchpad",
            "action-birchpad",
            "details-birch-hub",
        ] {
            let rect = window.find(item).bounds();
            assert!(
                rect.left() >= px(0.) && rect.right() <= px(408.) && rect.bottom() <= px(322.),
                "clipped {item}: {rect:?}"
            );
        }
    });
}
