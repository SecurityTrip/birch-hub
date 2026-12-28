#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use gpui_kit::{Entity, QuitMode};
mod feeds;
#[cfg(windows)]
mod instance;
mod library;
mod network;
mod platform;
mod popup;
mod self_update;
mod statistics;
mod transfer;
mod tray;
mod ui;

use gpui_kit::{App, AppContext as _, Bounds, WindowBounds, WindowOptions, px, size};
use library::{Library, Mode};

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let demo = args.iter().any(|a| a == "--demo");
    let status = args.iter().any(|a| a == "--status");
    if demo && !cfg!(debug_assertions) {
        eprintln!("Demo mode requires a debug build.");
        std::process::exit(2);
    }
    #[cfg(windows)]
    if !demo && !status {
        velopack::VelopackApp::build()
            .set_auto_apply_on_startup(false)
            .run();
    }
    let mode = if demo {
        Mode::Demo
    } else if args.iter().any(|a| a == "--offline") {
        Mode::Offline
    } else {
        Mode::Normal
    };
    let profile = if demo {
        None
    } else {
        platform::data_dir().ok()
    };
    if status {
        let lib = Library::load(profile.as_deref(), mode);
        println!(
            "Birch Hub {} | {:?} | catalog {:?} | updates {:?}",
            library::version(),
            lib.platform,
            lib.catalog.origin,
            lib.updates.origin
        );
        if let Some(editor) = &lib.editor {
            println!(
                "Birchpad: detected ({})",
                editor
                    .version
                    .as_ref()
                    .map(ToString::to_string)
                    .unwrap_or_else(|| "unknown version".into())
            );
        }
        if let Some(doc) = lib.catalog.document {
            for product in doc.products {
                let count = product
                    .releases
                    .iter()
                    .map(|r| r.installers.len())
                    .sum::<usize>();
                println!("{} | {count} installers", product.name);
            }
        }
        return;
    }
    let show_now = args.iter().any(|a| a == "--show");
    #[cfg(windows)]
    let owner = match profile
        .as_deref()
        .map(|dir| instance::start(dir, show_now && statistics::scheduled(mode)))
        .transpose()
    {
        Ok(Some(instance::Start::Forwarded)) => return,
        Ok(Some(instance::Start::Primary(handle))) => Some(handle),
        Ok(None) => None,
        Err(err) => {
            // A broken profile must not strand the user with an invisible app.
            eprintln!("Birch Hub profile lock: {err}");
            None
        }
    };
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .with_quit_mode(QuitMode::Explicit)
        .run(move |cx: &mut App| {
            gpui_kit::init(cx);
            #[cfg(windows)]
            let events = tray::events();
            let hub = cx.new(|cx| ui::Hub::new(profile, mode, cx));
            let keep = hub.clone();
            cx.on_window_closed(move |cx, _| {
                if cx.windows().is_empty() && !keep.read(cx).resident() {
                    cx.quit();
                }
            })
            .detach();

            #[cfg(windows)]
            {
                if let Some(primary) = owner {
                    instance::listen(primary, hub.clone(), cx);
                }
                ui::watch_tray(&hub, events, cx);
            }
            if show_now || !hub.read(cx).resident() {
                show(hub, None, show_now, cx);
            }
        });
}

fn show(hub: Entity<ui::Hub>, anchor: Option<tray::Anchor>, explicit: bool, cx: &mut App) {
    if hub.read(cx).creating {
        return;
    }
    if let Some(handle) = cx.windows().first().copied() {
        let _ = handle.update(cx, |_, window, _| {
            if !window.is_window_active() {
                window.activate_window();
            }
        });
        return;
    }
    let resident = hub.read(cx).resident();
    let compact = hub.read(cx).compact();
    let driven = cfg!(all(feature = "ui-driver", debug_assertions))
        && std::env::var_os("GPUI_KIT_DRIVER").is_some();
    let mut options = if compact {
        popup::options(cx, anchor.or_else(|| hub.read(cx).anchor()))
    } else {
        let bounds = Bounds::centered(None, size(px(700.), px(485.)), cx);
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(550.), px(410.))),
            app_id: Some("io.github.securitytrip.birchhub".into()),
            ..Default::default()
        }
    };
    options.focus = !driven;
    hub.update(cx, |app, _| app.creating = true);
    let retained = hub.clone();
    let open = gpui_kit::open_window(options, cx, move |window, cx| {
        window.set_window_title("Birch Hub");
        if resident {
            hub.update(cx, |app, cx| app.bind_panel(window, cx));
        } else {
            let weak = hub.downgrade();
            window.on_window_should_close(cx, move |_, cx| {
                weak.upgrade().is_none_or(|h| !h.read(cx).applying())
            });
        }
        hub
    });
    cx.spawn(async move |cx| {
        let result = open.await;
        cx.update(|cx| {
            retained.update(cx, |app, cx| {
                app.creating = false;
                if result.is_ok() && explicit && !driven {
                    app.conversion(statistics::Event::Opened, cx);
                }
            });
            match result {
                Err(e) => {
                    eprintln!("Birch Hub window failed: {e}");
                    if !resident {
                        cx.quit();
                    }
                }
                Ok((handle, _)) if resident && !driven => {
                    let _ = handle.update(cx, |_, window, _| {
                        if !window.is_window_active() {
                            window.activate_window();
                        }
                    });
                }
                _ => {}
            }
        });
    })
    .detach();
}
