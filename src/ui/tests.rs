use super::*;
use crate::{
    feeds::Origin,
    library::{HUB, PAD},
    transfer::tests::{staged, with_update},
};
use birch_feed::Platform;
use gpui_kit::{
    Entity, TestAppContext, VisualTestContext, WindowOptions, test::TestWindowExt as _,
};

fn window(cx: &mut TestAppContext) -> (Entity<Hub>, &mut VisualTestContext) {
    cx.update(gpui_kit::init);
    let opening = cx.update(|cx| {
        gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| {
            cx.new(|cx| {
                let mut hub = Hub::new(None, Mode::Demo, false, cx);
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
                let mut app = Hub::new(None, Mode::Demo, false, cx);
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

#[gpui_kit::test]
fn activity_setting_can_be_disabled_offline_without_generating_an_id(cx: &mut TestAppContext) {
    let (hub, cx) = window(cx);
    let dir = tempfile::tempdir().unwrap();
    hub.update(cx, |h, cx| {
        h.mode = Mode::Offline;
        h.profile = Some(dir.path().to_path_buf());
        h.expanded = Some(crate::library::HUB.to_owned());
        h.start_activity(cx);
        cx.notify();
    });
    cx.run_until_parked();
    assert!(hub.read_with(cx, |h, _| h.activity.enabled));
    cx.update(|w, cx| {
        w.render_frame(cx);
        w.click("installation-statistics", cx);
    });
    cx.run_until_parked();
    assert!(!hub.read_with(cx, |h, _| h.activity.enabled));
    assert_eq!(
        std::fs::read_to_string(dir.path().join("statistics.json")).unwrap(),
        r#"{"enabled":false}"#
    );
}

#[gpui_kit::test]
fn failed_opt_out_blocks_further_attempts_and_preserves_the_error(cx: &mut TestAppContext) {
    let (hub, cx) = window(cx);
    let dir = tempfile::tempdir().unwrap();
    let invalid = dir.path().join("file");
    std::fs::write(&invalid, b"unchanged").unwrap();
    hub.update(cx, |h, cx| {
        h.mode = Mode::Offline;
        h.profile = Some(invalid.clone());
        h.activity_saved(Ok(true), cx);
        let permit = h.activity.allowed.clone();
        h.set_activity(false, cx);
        assert!(!permit.load(Ordering::Acquire));
    });
    cx.run_until_parked();
    assert!(hub.read_with(cx, |h, _| h.activity.save_failed
        && !h.activity.enabled
        && !h.activity.allowed.load(Ordering::Acquire)));
    assert_eq!(std::fs::read(invalid).unwrap(), b"unchanged");
}

#[gpui_kit::test]
fn login_setting_is_only_shown_for_managed_installs_and_reports_save_failures(
    cx: &mut TestAppContext,
) {
    let (hub, cx) = window(cx);
    let dir = tempfile::tempdir().unwrap();
    hub.update(cx, |h, cx| {
        h.profile = Some(dir.path().into());
        h.mode = Mode::Offline;
        h.expanded = Some(HUB.into());
        h.set_autostart(true, |_| panic!("portable"), cx);
        cx.notify();
    });
    cx.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("start-at-login").is_none());
    });
    hub.update(cx, |h, cx| {
        h.library.managed = true;
        h.autostart = Some(true);
        cx.notify();
    });
    cx.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("start-at-login").is_some());
    });
    hub.update(cx, |h, cx| {
        h.set_autostart(false, |_| anyhow::bail!("denied"), cx);
        assert!(h.autostart_error);
        assert_eq!(h.autostart, Some(true));
        for enabled in [false, true] {
            h.set_autostart(
                enabled,
                |value| {
                    assert_eq!(value, enabled);
                    Ok(())
                },
                cx,
            );
            assert_eq!(h.autostart, Some(enabled));
            assert!(!h.autostart_error);
        }
    });
}

#[gpui_kit::test]
fn startup_update_waits_for_the_first_online_refresh_and_never_auto_installs_the_editor(
    cx: &mut TestAppContext,
) {
    let (hub, cx) = window(cx);
    let dir = tempfile::tempdir().unwrap();
    hub.update(cx, |h, _| {
        h.mode = Mode::Normal;
        h.profile = Some(dir.path().into());
        h.library = with_update();
        assert!(h.library.task(PAD).is_some());
        h.startup_update_pending = true;
        h.refreshing = true;
        assert!(h.take_startup_update().is_none());
        h.refreshing = false;
        h.opening = true;
        assert!(h.take_startup_update().is_none());
        h.opening = false;
        assert!(matches!(h.take_startup_update(), Some(Task::Update(..))));
        assert!(h.take_startup_update().is_none(), "only once per launch");

        for mode in [Mode::Offline, Mode::Demo] {
            h.mode = mode;
            h.startup_update_pending = true;
            assert!(h.take_startup_update().is_none());
        }
        h.mode = Mode::Normal;
        for origin in [Origin::Cached, Origin::Unavailable, Origin::Disabled] {
            h.library.updates.origin = origin;
            h.startup_update_pending = true;
            assert!(h.take_startup_update().is_none());
        }
        h.library.updates.origin = Origin::Live;
        h.library.managed = false;
        h.startup_update_pending = true;
        assert!(h.take_startup_update().is_none(), "portable");
        h.library.managed = true;
        h.library.platform = Some(Platform::WindowsArm64);
        h.startup_update_pending = true;
        assert!(h.take_startup_update().is_none());
        h.library.platform = Some(Platform::WindowsX64);
        h.library.updates.document = None;
        h.startup_update_pending = true;
        assert!(h.take_startup_update().is_none(), "editor alone");
    });
}

#[gpui_kit::test]
fn startup_skips_the_prompt_only_for_hub_and_releases_the_ui_if_reverification_fails(
    cx: &mut TestAppContext,
) {
    let (hub, cx) = window(cx);
    let dir = tempfile::tempdir().unwrap();
    hub.update(cx, |h, cx| {
        h.mode = Mode::Normal;
        h.profile = Some(dir.path().into());
        h.library = with_update();
        for (id, automatic) in [(PAD, false), (PAD, true), (HUB, false)] {
            let progress = Arc::new(Progress::default());
            let file = staged(&h.library, id, dir.path());
            h.step = Step::Downloading(file.task.clone(), progress.clone());
            h.finish_download(&progress, Ok(file), automatic, cx);
            assert!(matches!(h.step, Step::Ready(_)));
            h.cancel(cx);
        }
        let progress = Arc::new(Progress::default());
        let file = staged(&h.library, HUB, dir.path());
        h.step = Step::Downloading(file.task.clone(), progress.clone());
        // The temporary profile has no trusted feed. Final verification must fail
        // before Velopack can be invoked, even after successful staging.
        h.finish_download(&progress, Ok(file), true, cx);
        assert!(h.applying());
    });
    cx.run_until_parked();
    assert!(hub.read_with(cx, |h, _| matches!(h.step, Step::Idle)
        && matches!(h.message, Some(Message::UpdateFailed))));
}

#[gpui_kit::test]
fn failed_cancelled_or_stale_startup_download_never_restarts_hub(cx: &mut TestAppContext) {
    let (hub, cx) = window(cx);
    let dir = tempfile::tempdir().unwrap();
    hub.update(cx, |h, cx| {
        h.mode = Mode::Normal;
        h.profile = Some(dir.path().into());
        h.library = with_update();
        let progress = Arc::new(Progress::default());
        let task = h.library.task(HUB).unwrap();
        h.step = Step::Downloading(task.clone(), progress.clone());
        h.finish_download(&Arc::default(), Err(anyhow::anyhow!("stale")), true, cx);
        assert!(matches!(h.step, Step::Downloading(..)));
        h.finish_download(&progress, Err(anyhow::anyhow!("offline")), true, cx);
        assert!(matches!(h.step, Step::Idle));
        assert!(matches!(h.message, Some(Message::UpdateFailed)));
        h.step = Step::Downloading(task, progress.clone());
        h.cancel(cx);
        let ready = staged(&h.library, HUB, dir.path());
        h.finish_download(&progress, Ok(ready), true, cx);
        assert!(matches!(h.step, Step::Idle));
        assert!(matches!(h.message, Some(Message::Cancelled)));
    });
}
