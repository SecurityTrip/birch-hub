mod view;
use gpui_kit::AppContext as _;

use birch_ui::{BIRCH, FOREST, Language, Palette};
use gpui_kit::{
    App, Context,
    component::{Theme, ThemeMode},
    rgb,
};
use serde::{Deserialize, Serialize};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use crate::{
    library::{Library, Mode, Task},
    platform, statistics,
    transfer::{self, Applied, Progress, Staged},
};

#[derive(Serialize, Deserialize, Default)]
struct Preferences {
    dark: bool,
    russian: bool,
}

#[derive(Clone, Copy)]
enum Message {
    Opened,
    LaunchFailed,
    InstallFailed,
    UpdateFailed,
    Installed,
    Cancelled,
    Demo,
    CannotSave,
    PageFailed,
}

enum Step {
    Idle,
    Review(Task),
    Downloading(Task, Arc<Progress>),
    Ready(Staged),
    Applying,
    Failed(Task),
}

impl Step {
    fn busy(&self) -> bool {
        matches!(self, Self::Downloading(..) | Self::Applying)
    }
}

#[derive(Default)]
struct ActivityPreference {
    enabled: bool,
    busy: bool,
    save_failed: bool,
    // Never re-enable an old worker after a rapid off/on toggle.
    allowed: Arc<AtomicBool>,
    conversions: Arc<statistics::Conversions>,
}

pub struct Hub {
    activity: ActivityPreference,
    autostart: Option<bool>,
    autostart_error: bool,
    startup_update_pending: bool,
    profile: Option<PathBuf>,
    mode: Mode,
    library: Library,
    preferences: Preferences,
    expanded: Option<String>,
    refreshing: bool,
    step: Step,
    message: Option<Message>,
    opening: bool,
    tray: Option<crate::tray::Tray>,
    pub(crate) creating: bool,
    last_blur: Option<std::time::Instant>,
}

impl Drop for Hub {
    fn drop(&mut self) {
        self.activity.allowed.store(false, Ordering::Release);
        if let Step::Downloading(_, progress) = &self.step {
            progress.cancelled.store(true, Ordering::Relaxed);
        }
    }
}

impl Hub {
    pub fn new(
        profile: Option<PathBuf>,
        mode: Mode,
        auto_update: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let preferences = profile
            .as_ref()
            .and_then(|dir| {
                let file = dir.join("appearance.json");
                if std::fs::metadata(&file).ok()?.len() > 1024 {
                    return None;
                }
                serde_json::from_slice(&std::fs::read(file).ok()?).ok()
            })
            .unwrap_or_else(|| Preferences {
                dark: false,
                russian: Language::resolve("auto", sys_locale::get_locale().as_deref())
                    == Language::Ru,
            });
        let autostart = if mode != Mode::Demo && profile.is_some() {
            crate::autostart::initialize()
        } else {
            None
        };
        let mut hub = Self {
            activity: ActivityPreference::default(),
            autostart_error: matches!(autostart, Some(Err(_))),
            autostart: autostart.map(|result| result.unwrap_or(false)),
            startup_update_pending: auto_update && mode == Mode::Normal && profile.is_some(),
            mode,
            profile,
            preferences,
            library: Library::empty(),
            expanded: None,
            refreshing: false,
            step: Step::Idle,
            message: None,
            opening: false,
            tray: None,
            creating: false,
            last_blur: None,
        };
        if mode != Mode::Demo {
            hub.tray = crate::tray::Tray::new(hub.preferences.russian).ok();
        }
        // The focused action disappears when the review panel replaces a card.
        // Intercept shortcuts once per Hub, including when no button owns focus.
        let weak = cx.weak_entity();
        cx.intercept_keystrokes(move |event, window, cx| {
            let key = &event.keystroke;
            let refresh = key.key == "r" && (key.modifiers.control || key.modifiers.platform);
            if (key.key == "escape" || refresh)
                && weak
                    .update(cx, |app, cx| {
                        if refresh {
                            app.refresh(cx)
                        } else if app.resident()
                            && (matches!(app.step, Step::Idle) && app.expanded.is_none()
                                || app.step.busy())
                        {
                            window.remove_window();
                        } else {
                            app.cancel(cx)
                        }
                    })
                    .is_ok()
            {
                cx.stop_propagation();
            }
        })
        .detach();
        hub.theme(cx);
        hub.refresh(cx);
        hub.start_activity(cx);
        hub
    }

    pub(crate) fn resident(&self) -> bool {
        self.tray.is_some()
    }

    pub(crate) fn compact(&self) -> bool {
        self.resident() || (cfg!(windows) && self.mode == Mode::Demo)
    }

    pub(crate) fn anchor(&self) -> Option<crate::tray::Anchor> {
        self.tray.as_ref().and_then(crate::tray::Tray::anchor)
    }

    pub(crate) fn bind_panel(&mut self, window: &mut gpui_kit::Window, cx: &mut Context<Self>) {
        self.last_blur = None;
        let mut active = window.is_window_active();
        cx.observe_window_activation(window, move |hub, window, _| {
            if window.is_window_active() {
                active = true;
            } else if active {
                active = false;
                // Explorer can take focus before forwarding the very same tray click.
                hub.last_blur = Some(std::time::Instant::now());
                window.remove_window();
            }
        })
        .detach();
    }

    pub(crate) fn applying(&self) -> bool {
        matches!(self.step, Step::Applying)
    }
    fn palette(&self) -> Palette {
        if self.preferences.dark { FOREST } else { BIRCH }
    }
    fn language(&self) -> Language {
        if self.preferences.russian {
            Language::Ru
        } else {
            Language::En
        }
    }
    fn t(&self, ru: &'static str, en: &'static str) -> &'static str {
        if self.preferences.russian { ru } else { en }
    }

    fn theme(&self, cx: &mut App) {
        let p = self.palette();
        Theme::change(
            if self.preferences.dark {
                ThemeMode::Dark
            } else {
                ThemeMode::Light
            },
            None,
            cx,
        );
        Theme::update(cx, |theme| {
            let colors = &mut theme.colors;
            colors.background = rgb(p.background).into();
            colors.foreground = rgb(p.text).into();
            colors.primary = rgb(p.accent).into();
            colors.primary_foreground = rgb(p.background).into();
            colors.primary_hover = rgb(if self.preferences.dark {
                0x91d5a8
            } else {
                0x205b39
            })
            .into();
            colors.primary_active = colors.primary_hover;
            colors.accent = rgb(p.hovered).into();
            colors.accent_foreground = rgb(p.text).into();
            colors.muted = rgb(p.surface).into();
            colors.muted_foreground = rgb(p.muted).into();
            colors.ring = rgb(p.accent).into();
            colors.border = rgb(p.border).into();
        });
    }

    fn appearance(&mut self, dark: bool, cx: &mut Context<Self>) {
        if dark {
            self.preferences.dark = !self.preferences.dark;
            self.theme(cx);
        } else {
            self.preferences.russian = !self.preferences.russian;
            if self.tray.is_some()
                && let Ok(next) = crate::tray::Tray::new(self.preferences.russian)
            {
                self.tray = Some(next);
            }
        }
        if let Some(dir) = &self.profile {
            let saved = (|| -> anyhow::Result<()> {
                std::fs::create_dir_all(dir)?;
                let mut temp = tempfile::NamedTempFile::new_in(dir)?;
                serde_json::to_writer(&mut temp, &self.preferences)?;
                temp.persist(dir.join("appearance.json"))?;
                Ok(())
            })();
            if saved.is_err() {
                self.message = Some(Message::CannotSave);
            }
        }
        cx.notify();
    }

    fn set_autostart(
        &mut self,
        enabled: bool,
        save: impl FnOnce(bool) -> anyhow::Result<()>,
        cx: &mut Context<Self>,
    ) {
        let Some(current) = &mut self.autostart else {
            return;
        };
        self.autostart_error = save(enabled).is_err();
        if !self.autostart_error {
            *current = enabled;
        }
        cx.notify();
    }

    fn start_activity(&mut self, cx: &mut Context<Self>) {
        let Some(dir) = self.profile.clone() else {
            return;
        };
        if self.mode == Mode::Demo {
            return;
        }
        self.activity.busy = true;
        let scheduled = statistics::scheduled(self.mode);
        let load_dir = dir.clone();
        let read = cx.background_spawn(async move { statistics::enabled(&load_dir) });
        cx.spawn(async move |this, cx| {
            let initial = read.await;
            if this
                .update(cx, |hub, cx| hub.activity_saved(initial, cx))
                .is_err()
                || !scheduled
            {
                return;
            }
            cx.background_executor()
                .timer(statistics::FIRST_DELAY)
                .await;
            loop {
                let Ok(allowed) = this.read_with(cx, |hub, _| hub.activity.allowed.clone()) else {
                    break;
                };
                if allowed.load(Ordering::Acquire) {
                    let profile = dir.clone();
                    cx.background_spawn(async move {
                        // Fail quietly and never interrupt launch, installs or feed refresh.
                        let _ = statistics::report(&profile, crate::library::now(), &allowed);
                    })
                    .await;
                }
                cx.background_executor().timer(statistics::POLL).await;
            }
        })
        .detach();
    }

    pub(crate) fn conversion(&self, event: statistics::Event, cx: &mut Context<Self>) {
        if !statistics::scheduled(self.mode)
            || platform::host() != Some(birch_feed::Platform::WindowsX64)
            || (!self.activity.busy && !self.activity.enabled)
        {
            return;
        }
        let Some(dir) = self.profile.clone() else {
            return;
        };
        let allowed = self.activity.allowed.clone();
        let conversions = self.activity.conversions.clone();
        let occurred = crate::library::now();
        cx.spawn(async move |_, cx| {
            // Give the user time to opt out even when the tray has been running
            // for a while. No event or retry queue is persisted to disk.
            cx.background_executor()
                .timer(statistics::FIRST_DELAY)
                .await;
            cx.background_spawn(async move {
                let _ = conversions.report(&dir, event, occurred, &allowed);
            })
            .await;
        })
        .detach();
    }

    fn activity_saved(&mut self, result: anyhow::Result<bool>, cx: &mut Context<Self>) {
        self.activity.busy = false;
        self.activity.save_failed = result.is_err();
        self.activity.enabled = result.unwrap_or(false);
        // A panel may have opened before the first preference read finished.
        self.activity
            .allowed
            .store(self.activity.enabled, Ordering::Release);
        cx.notify();
    }

    fn set_activity(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.activity.busy || self.mode == Mode::Demo {
            return;
        }
        let Some(dir) = self.profile.clone() else {
            return;
        };
        self.activity.allowed.store(false, Ordering::Release);
        self.activity.allowed = Arc::default();
        self.activity.conversions = Arc::default();
        self.activity.busy = true;
        self.activity.enabled = enabled;
        self.activity.save_failed = false;
        let save =
            cx.background_spawn(
                async move { statistics::set_enabled(&dir, enabled).map(|_| enabled) },
            );
        cx.spawn(async move |this, cx| {
            let result = save.await;
            this.update(cx, |hub, cx| hub.activity_saved(result, cx))
                .ok();
        })
        .detach();
        cx.notify();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.refreshing || self.opening || !matches!(self.step, Step::Idle) {
            return;
        }
        self.message = None;
        let mode = self.mode;
        if mode == Mode::Demo {
            self.library = Library::load(None, mode);
            cx.notify();
            return;
        }
        self.refreshing = true;
        let dir = self.profile.clone();
        // Make local launch independent of both update endpoints.
        let local =
            cx.background_spawn(async move { Library::load(dir.as_deref(), Mode::Offline) });
        let dir = self.profile.clone();
        cx.spawn(async move |this, cx| {
            let local = local.await;
            let library = if mode == Mode::Normal
                && (local.catalog.origin != crate::feeds::Origin::Disabled
                    || local.updates.origin != crate::feeds::Origin::Disabled)
            {
                if this
                    .update(cx, |hub, cx| {
                        hub.library = local;
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
                cx.background_spawn(async move { Library::load(dir.as_deref(), mode) })
                    .await
            } else {
                local
            };
            this.update(cx, |hub, cx| {
                hub.library = library;
                hub.refreshing = false;
                hub.check_startup_update(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn open(&mut self, page: Option<String>, cx: &mut Context<Self>) {
        if self.mode == Mode::Demo {
            self.message = Some(Message::Demo);
            cx.notify();
            return;
        }
        if self.opening || self.step.busy() || !matches!(self.step, Step::Idle) {
            return;
        }
        if page.is_some() && self.mode != Mode::Normal {
            return;
        }
        self.opening = true;
        let is_page = page.is_some();
        let job = cx.background_spawn(async move {
            let result = match page {
                Some(url) => platform::open_page(&url),
                None => platform::launch(),
            };
            (result.is_ok(), platform::detect())
        });
        cx.spawn(async move |this, cx| {
            let (ok, editor) = job.await;
            this.update(cx, |hub, cx| {
                hub.library.editor = editor;
                if ok && !is_page {
                    hub.conversion(statistics::Event::EditorLaunched, cx);
                }
                hub.message = match (ok, is_page) {
                    (true, true) => None,
                    (true, false) => Some(Message::Opened),
                    (false, true) => Some(Message::PageFailed),
                    (false, false) => Some(Message::LaunchFailed),
                };
                cx.notify();
            })
            .ok();
            cx.background_executor()
                .timer(Duration::from_millis(900))
                .await;
            this.update(cx, |hub, cx| {
                hub.opening = false;
                hub.check_startup_update(cx);
                cx.notify()
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    // A local launch can finish before or after the first online refresh. Wait for
    // both, then consume this one opportunity, even if no eligible release exists.
    fn take_startup_update(&mut self) -> Option<Task> {
        if self.refreshing || self.opening || !std::mem::take(&mut self.startup_update_pending) {
            return None;
        }
        if self.mode != Mode::Normal
            || self.profile.is_none()
            || !matches!(self.step, Step::Idle)
            || self.library.updates.origin != crate::feeds::Origin::Live
        {
            return None;
        }
        self.library.task(crate::library::HUB)
    }

    fn check_startup_update(&mut self, cx: &mut Context<Self>) {
        if let Some(task @ Task::Update(..)) = self.take_startup_update() {
            self.begin_download(task, true, cx);
        }
    }

    fn review(&mut self, task: Task, cx: &mut Context<Self>) {
        if self.refreshing || self.opening || !matches!(self.step, Step::Idle) {
            return;
        }
        self.expanded = None;
        self.message = None;
        self.step = Step::Review(task);
        cx.notify();
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        match &self.step {
            Step::Downloading(_, p) => p.cancelled.store(true, Ordering::Relaxed),
            Step::Applying => return,
            _ => {
                self.step = Step::Idle;
                self.message = None;
                self.expanded = None;
            }
        }
        cx.notify();
    }

    fn download(&mut self, cx: &mut Context<Self>) {
        let (Step::Review(task) | Step::Failed(task)) = &self.step else {
            return;
        };
        self.begin_download(task.clone(), false, cx);
    }

    fn begin_download(&mut self, task: Task, automatic: bool, cx: &mut Context<Self>) {
        let Some(profile) = self.profile.clone() else {
            return;
        };
        let mode = self.mode;
        if mode != Mode::Normal {
            return;
        }
        let p = Arc::new(Progress::default());
        self.step = Step::Downloading(task.clone(), p.clone());
        self.message = None;
        let watch = p.clone();
        let worker = p.clone();
        let job =
            cx.background_spawn(async move { transfer::stage(task, &profile, mode, &worker) });
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let busy = this
                    .update(cx, |hub, cx| {
                        if matches!(&hub.step,Step::Downloading(_,p) if Arc::ptr_eq(&watch,p)) {
                            cx.notify();
                            true
                        } else {
                            false
                        }
                    })
                    .unwrap_or(false);
                if !busy {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let result = job.await;
            this.update(cx, |hub, cx| {
                hub.finish_download(&p, result, automatic, cx);
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn finish_download(
        &mut self,
        progress: &Arc<Progress>,
        result: anyhow::Result<Staged>,
        automatic: bool,
        cx: &mut Context<Self>,
    ) {
        let Step::Downloading(task, active) = &self.step else {
            return;
        };
        if !Arc::ptr_eq(progress, active) {
            return;
        }
        if progress.cancelled.load(Ordering::Relaxed) {
            self.step = Step::Idle;
            self.message = Some(Message::Cancelled);
        } else {
            match result {
                Ok(file) => {
                    let restart = automatic && file.task.is_update();
                    self.step = Step::Ready(file);
                    if restart {
                        self.apply(cx);
                    }
                }
                Err(_) if automatic => {
                    self.step = Step::Idle;
                    self.message = Some(Message::UpdateFailed);
                }
                Err(_) => self.step = Step::Failed(task.clone()),
            }
        }
        cx.notify();
    }

    fn apply(&mut self, cx: &mut Context<Self>) {
        if self.mode != Mode::Normal || !matches!(self.step, Step::Ready(_)) {
            return;
        }
        let Some(dir) = self.profile.clone() else {
            return;
        };
        let Step::Ready(file) = std::mem::replace(&mut self.step, Step::Applying) else {
            return;
        };
        let mode = self.mode;
        let update = file.task.is_update();
        let job = cx.background_spawn(async move {
            let result = file.apply(&dir, mode);
            (result, if update { None } else { platform::detect() })
        });
        cx.spawn(async move |this, cx| {
            let (result, editor) = job.await;
            this.update(cx, |hub, cx| {
                hub.step = Step::Idle;
                if !update {
                    hub.library.editor = editor;
                }
                match result {
                    Ok(Applied::Restart) => cx.quit(),
                    Ok(Applied::Editor) => hub.message = Some(Message::Installed),
                    Err(_) if update => hub.message = Some(Message::UpdateFailed),
                    Err(_) => hub.message = Some(Message::InstallFailed),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }
}

#[cfg(windows)]
pub(crate) fn watch_tray(
    hub: &gpui_kit::Entity<Hub>,
    events: async_channel::Receiver<crate::tray::NativeEvent>,
    cx: &mut App,
) {
    use crate::tray::TrayCommand;
    if !hub.read(cx).resident() {
        return;
    }
    let h = hub.clone();
    cx.spawn(async move |cx| {
        while let Ok(event) = events.recv().await {
            cx.update(|cx| {
                let Some(cmd) = h
                    .read(cx)
                    .tray
                    .as_ref()
                    .and_then(|icon| icon.command(event))
                else {
                    return;
                };
                match cmd {
                    TrayCommand::Quit => {
                        if !h.read(cx).applying() {
                            cx.quit()
                        }
                    }
                    TrayCommand::Toggle(anchor) => {
                        if let Some(handle) = cx.windows().first().copied() {
                            let _ = handle.update(cx, |_, window, _| window.remove_window());
                        } else if !h
                            .read(cx)
                            .last_blur
                            .is_some_and(|t| t.elapsed() < Duration::from_millis(180))
                        {
                            crate::show(h.clone(), Some(anchor), true, cx);
                        }
                    }
                    TrayCommand::Launch
                        if h.read(cx).library.editor.is_some()
                            && matches!(h.read(cx).step, Step::Idle) =>
                    {
                        h.update(cx, |app, cx| app.open(None, cx));
                    }
                    TrayCommand::Refresh => {
                        h.update(cx, |app, cx| app.refresh(cx));
                    }
                    TrayCommand::Show | TrayCommand::Launch => {
                        crate::show(h.clone(), None, true, cx)
                    }
                }
            });
        }
    })
    .detach();

    // The tray remains useful even with no windows. Do not create a service or
    // touch the network when offline or when no publisher keys are configured.
    let weak = hub.downgrade();
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor()
                .timer(Duration::from_secs(3600))
                .await;
            if weak.update(cx, |app, cx| app.refresh(cx)).is_err() {
                break;
            }
        }
    })
    .detach();
}

#[cfg(test)]
mod tests;
