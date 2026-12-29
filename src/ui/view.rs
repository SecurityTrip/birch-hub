use gpui_kit::{Image, ImageFormat, ImageSource, StyledImage, img};
use std::sync::{Arc, LazyLock, atomic::Ordering};

static EDITOR_ICON: LazyLock<Arc<Image>> = LazyLock::new(|| {
    Arc::new(Image::from_bytes(
        ImageFormat::Svg,
        include_bytes!("../../assets/birchpad.svg").to_vec(),
    ))
});

use birch_feed::{Channel, InstallerKind, Platform};
use birch_ui::{Action as Label, action_button};
use gpui_kit::{
    Context, Div, FontWeight, IntoElement, Render, SharedString, Window,
    component::{
        Disableable, Icon, Sizable,
        button::{Button, ButtonVariants},
        switch::Switch,
    },
    div,
    prelude::*,
    px, relative, rgb,
};

use super::{Hub, Message, Step};
use crate::{
    feeds::Origin,
    library::{self, HUB, HUB_PAGE, Mode, PAD, PAD_PAGE, Task},
};

fn row() -> Div {
    div().flex().items_center()
}
fn col() -> Div {
    div().flex().flex_col()
}
fn icon(path: &'static str) -> Icon {
    Icon::default().path(path).with_size(px(17.))
}
fn spacer() -> Div {
    div().flex_1()
}
fn platform_label(p: Platform) -> &'static str {
    match p {
        Platform::WindowsX64 => "Windows x64",
        Platform::WindowsArm64 => "Windows ARM64",
        Platform::Macos => "macOS",
        Platform::MacosX64 => "macOS Intel",
        Platform::MacosArm64 => "macOS Apple Silicon",
        Platform::LinuxX64 => "Linux x64",
        Platform::LinuxArm64 => "Linux ARM64",
    }
}
fn kind_label(k: InstallerKind) -> &'static str {
    match k {
        InstallerKind::Setup => "Setup",
        InstallerKind::Msi => "MSI",
        InstallerKind::Zip => "ZIP",
        InstallerKind::Pkg => "PKG",
        InstallerKind::Dmg => "DMG",
    }
}

impl Hub {
    fn small(&self, text: impl Into<SharedString>) -> Div {
        div()
            .text_size(px(13.))
            .text_color(rgb(self.palette().muted))
            .child(text.into())
    }

    fn header(&self, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let compact = self.compact();
        let dark = self.preferences.dark;
        let language = if self.preferences.russian { "EN" } else { "RU" };
        let switch = self.t("Переключить на английский", "Switch to Russian");
        let theme = if dark {
            self.t("Светлая тема", "Light theme")
        } else {
            self.t("Тёмная тема", "Dark theme")
        };
        row()
            .flex_none()
            .px(px(if compact { 12. } else { 24. }))
            .h(px(if compact { 48. } else { 64. }))
            .gap(px(if compact { 4. } else { 8. }))
            .bg(rgb(p.surface))
            .border_b_1()
            .border_color(rgb(p.border))
            .child(
                row()
                    .size(px(if compact { 26. } else { 32. }))
                    .justify_center()
                    .bg(rgb(p.accent))
                    .rounded(px(9.))
                    .child(
                        icon("icons/layout-dashboard.svg")
                            .with_size(px(20.))
                            .text_color(rgb(p.background)),
                    ),
            )
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(if compact { 16. } else { 19. }))
                    .child("Birch Hub"),
            )
            .when(!compact && self.mode != Mode::Normal, |bar| {
                bar.child(
                    self.small(if self.mode == Mode::Demo {
                        self.t("Демо", "Demo")
                    } else {
                        self.t("Автономно", "Offline")
                    })
                    .px_2()
                    .py_0p5()
                    .rounded_md()
                    .bg(rgb(p.background)),
                )
            })
            .child(spacer())
            .child(
                Button::new("language")
                    .ghost()
                    .icon(icon("icons/globe.svg"))
                    .label(language)
                    .tooltip(switch)
                    .accessibility_label(switch)
                    .on_click(cx.listener(|this, _, _, cx| this.appearance(false, cx))),
            )
            .child(
                Button::new("theme")
                    .ghost()
                    .icon(icon(if dark {
                        "icons/sun.svg"
                    } else {
                        "icons/moon.svg"
                    }))
                    .tooltip(theme)
                    .accessibility_label(theme)
                    .on_click(cx.listener(|this, _, _, cx| this.appearance(true, cx))),
            )
            .when(compact, |bar| {
                let label = if self.resident() {
                    self.t("Скрыть", "Hide")
                } else {
                    self.t("Закрыть", "Close")
                };
                bar.child(
                    Button::new("close-panel")
                        .ghost()
                        .icon(icon("icons/close.svg"))
                        .tooltip(label)
                        .accessibility_label(label)
                        .on_click(|_, window, _| window.remove_window()),
                )
            })
    }

    fn version_summary(&self, id: &str) -> String {
        let installed = if id == HUB {
            Some(Some(library::version()))
        } else if id == PAD {
            self.library.editor.as_ref().map(|app| app.version.clone())
        } else {
            None
        };
        let mut parts = Vec::new();
        if let Some(local) = &installed {
            parts.push(match local {
                Some(v) if id == HUB => format!("{} {v}", self.t("Версия", "Version")),
                Some(v) => format!("{} {v}", self.t("Установлено", "Installed")),
                None => self.t("Установлено", "Installed").into(),
            })
        }
        let available = if id == HUB {
            self.library
                .updates
                .document
                .as_ref()
                .and_then(|doc| doc.newer(&library::version(), Channel::Stable))
                .map(|r| &r.version)
        } else {
            self.library.latest(id).map(|r| &r.version)
        };
        if let Some(version) = available {
            if installed
                .as_ref()
                .and_then(Option::as_ref)
                .is_none_or(|v| version.cmp_precedence(v).is_gt())
            {
                parts.push(format!("{} {version}", self.t("Доступно", "Available")));
            }
        } else if installed.is_none() && self.library.catalog.document.is_some() {
            parts.push(
                self.t("Нет доступных выпусков", "No published releases")
                    .into(),
            );
        }
        if parts.is_empty() {
            parts.push(self.t("Текстовый редактор", "Text editor").into());
        }
        if id == HUB
            && self.mode != Mode::Demo
            && self.profile.is_some()
            && !self.activity.busy
            && parts.len() == 1
        {
            parts.push(
                if self.activity.enabled {
                    self.t("Статистика вкл.", "Stats on")
                } else {
                    self.t("Статистика выкл.", "Stats off")
                }
                .to_owned(),
            );
        }
        parts.join("   ·   ")
    }

    fn page(&self, id: &str) -> Option<String> {
        if id == HUB {
            return self
                .library
                .updates
                .document
                .as_ref()
                .and_then(|doc| doc.newer(&library::version(), Channel::Stable))
                .map(|r| r.page.clone())
                .or_else(|| Some(HUB_PAGE.to_owned()));
        }
        if let Some(r) = self.library.latest(id) {
            return Some(r.page.clone());
        }
        (id == PAD && self.library.catalog.document.is_none()).then(|| PAD_PAGE.to_owned())
    }

    fn details(&self, id: &str, cx: &mut Context<Self>) -> Div {
        let compact = self.compact();
        let p = self.palette();
        let mut info = col()
            .pt_3()
            .gap_2()
            .border_t_1()
            .border_color(rgb(p.border));
        if id == PAD
            && let Some(app) = &self.library.editor
        {
            info = info.child(self.small(app.path.display().to_string()).truncate());
        }
        if id == HUB && self.mode != Mode::Demo && self.profile.is_some() {
            if let Some(enabled) = self.autostart {
                let label = self.t(
                    "Запускать в трее при входе в Windows",
                    "Start in the tray at Windows sign-in",
                );
                info = info.child(
                    Switch::new("start-at-login")
                        .label(label)
                        .accessibility_label(label)
                        .checked(enabled)
                        .on_change(cx.listener(|hub, checked: &bool, _, cx| {
                            hub.set_autostart(*checked, crate::autostart::set, cx)
                        })),
                );
                if self.autostart_error {
                    info = info.child(self.small(self.t(
                        "Не удалось настроить автозапуск. Проверьте настройки Windows.",
                        "Could not configure startup. Check Windows settings.",
                    )));
                }
            }
            let label = self.t("Статистика установок", "Installation statistics");
            let description = if self.library.platform == Some(Platform::WindowsX64) {
                self.t(
                    "Раз в сутки Hub отправляет на api.birchpad.ru случайный ID, версию и платформу. В течение 7 дней после установки из Birchpad Hub отдельно сообщает об открытии панели и запуске редактора из Hub. Эти события содержат ID и источник предложения, версию и платформу редактора. Отключение удаляет локальные ID.",
                    "Hub sends a random ID, version and platform to api.birchpad.ru once per UTC day. For 7 days after setup from Birchpad, Hub separately reports panel opens and editor launches from Hub with the offer ID, offer source, editor version and platform. Turning this off deletes both local IDs.",
                )
            } else {
                self.t(
                    "Раз в сутки Hub отправляет на api.birchpad.ru случайный ID, версию и платформу. При отключении локальный ID удаляется.",
                    "Once per UTC day, send a random Hub ID, version and platform to api.birchpad.ru. Turning this off deletes the local ID.",
                )
            };
            info = info
                .child(
                    Switch::new("installation-statistics")
                        .label(label)
                        .accessibility_label(label)
                        .checked(self.activity.enabled)
                        .disabled(self.activity.busy)
                        .on_change(
                            cx.listener(|hub, checked: &bool, _, cx| {
                                hub.set_activity(*checked, cx)
                            }),
                        ),
                )
                .child(self.small(description));
            if self.activity.save_failed {
                info = info
                    .child(self.small(self.t(
                        "Ошибка настроек. Отправка остановлена до перезапуска.",
                        "Settings error. Reporting is paused until restart.",
                    )))
                    .child(
                        row().child(
                            Button::new("retry-statistics-off")
                                .small()
                                .outline()
                                .label(self.t("Повторить отключение", "Retry disabling"))
                                .on_click(cx.listener(|hub, _, _, cx| hub.set_activity(false, cx))),
                        ),
                    );
            }
        }
        if let Some(release) = self.library.latest(id) {
            let mut items: Vec<_> = release.installers.iter().collect();
            items.sort_by_key(|item| !self.library.compatible(item.download.platform));
            for item in items {
                let compatible = self.library.compatible(item.download.platform);
                let text = if item.kind == InstallerKind::Zip {
                    self.t("Распаковать", "Extract")
                } else if id == PAD && item.supports_setup(Platform::WindowsX64) && compatible {
                    self.t("Установщик", "Setup")
                } else {
                    self.t("Вручную", "Manual")
                };
                info = info.child(
                    row()
                        .gap_2()
                        .child(
                            self.small(format!(
                                "{}  ·  {}",
                                platform_label(item.download.platform),
                                kind_label(item.kind)
                            ))
                            .w(px(if compact { 158. } else { 190. }))
                            .text_color(rgb(if compatible { p.accent } else { p.muted })),
                        )
                        .child(self.small(format!(
                            "{:.1} {}",
                            item.download.size as f64 / 1048576.,
                            self.t("МиБ", "MiB")
                        )))
                        .child(spacer())
                        .child(self.small(text)),
                );
            }
            if !release
                .installers
                .iter()
                .any(|i| self.library.compatible(i.download.platform))
            {
                info = info.child(self.small(self.t(
                    "Сборки для этой системы нет.",
                    "No installer for this system.",
                )));
            }
        }
        if id == HUB {
            info = info.child(self.small(match self.library.updates.origin {
                Origin::Live => self.t(
                    "Манифест обновлений Hub проверен.",
                    "Hub update manifest verified.",
                ),
                Origin::Cached => self.t(
                    "Обновления Hub из проверенного кеша.",
                    "Using cached Hub update metadata.",
                ),
                Origin::Unavailable => self.t(
                    "Не удалось проверить обновления Hub.",
                    "Could not check Hub updates.",
                ),
                Origin::Disabled => self.t(
                    "Проверка обновлений Hub не настроена.",
                    "Hub update checks are not configured.",
                ),
            }));
        }
        if self.mode == Mode::Normal
            && let Some(url) = self.page(id)
        {
            let key = SharedString::from(format!("notes-{id}"));
            info = info.child(
                row().child(
                    Button::new(key)
                        .ghost()
                        .small()
                        .icon(icon("icons/external-link.svg"))
                        .label(self.t("История версий на GitHub", "Release notes on GitHub"))
                        .on_click(
                            cx.listener(move |hub, _, _, cx| hub.open(Some(url.clone()), cx)),
                        ),
                ),
            );
        }
        info
    }

    fn card(&self, id: &str, name: &str, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let busy = self.opening || !matches!(self.step, Step::Idle);
        let expanded = self.expanded.as_deref() == Some(id);
        let current = id == HUB || id == PAD && self.library.editor.is_some();
        let compact = self.compact();
        let icon_size = px(if compact { 36. } else { 48. });
        let glyph = if id == HUB {
            "icons/layout-dashboard.svg"
        } else {
            "icons/gallery-vertical-end.svg"
        };
        let product_icon = if id == PAD {
            let placeholder = move || {
                row()
                    .size(icon_size)
                    .rounded(px(9.))
                    .justify_center()
                    .bg(rgb(p.selected))
                    .child(icon("icons/file-text.svg").text_color(rgb(p.accent)))
                    .into_any_element()
            };
            img(ImageSource::Image(EDITOR_ICON.clone()))
                .with_loading(placeholder)
                .with_fallback(placeholder)
                .size(icon_size)
                .flex_none()
                .into_any_element()
        } else {
            row()
                .flex_none()
                .size(icon_size)
                .rounded(px(if compact { 9. } else { 13. }))
                .justify_center()
                .bg(rgb(p.selected))
                .child(
                    icon(glyph)
                        .with_size(px(if compact { 20. } else { 26. }))
                        .text_color(rgb(p.accent)),
                )
                .into_any_element()
        };
        let mut content = row()
            .gap(px(if compact { 8. } else { 14. }))
            .child(product_icon)
            .child(
                col()
                    .min_w_0()
                    .flex_1()
                    .gap_1()
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(if compact { 15. } else { 17. }))
                            .child(name.to_owned()),
                    )
                    .child(self.small(self.version_summary(id)).truncate()),
            );
        let key = SharedString::from(format!("action-{id}"));
        let task = self.library.task(id);
        if id == PAD && current {
            content = content.child(
                action_button(key, Label::Open, self.language())
                    .primary()
                    .disabled(busy)
                    .icon(icon("icons/play.svg"))
                    .on_click(cx.listener(|hub, _, _, cx| hub.open(None, cx))),
            );
        } else if let Some(task) = task
            && self.mode != Mode::Offline
        {
            let label = if task.is_update() {
                Label::Update
            } else {
                Label::Install
            };
            content = content.child(
                action_button(key, label, self.language())
                    .primary()
                    .disabled(busy || self.refreshing)
                    .when(!compact, |btn| btn.icon(icon("icons/arrow-down.svg")))
                    .on_click(cx.listener(move |hub, _, _, cx| hub.review(task.clone(), cx))),
            );
        } else if self.mode == Mode::Normal
            && let Some(url) = self.page(id)
            && (id != HUB
                || self
                    .library
                    .updates
                    .document
                    .as_ref()
                    .is_some_and(|u| u.newer(&library::version(), Channel::Stable).is_some()))
        {
            content = content.child(
                action_button(key, Label::OpenPage, self.language())
                    .outline()
                    .when(!compact, |btn| btn.icon(icon("icons/external-link.svg")))
                    .when(compact, |btn| btn.label(self.t("Релизы", "Releases")))
                    .disabled(busy)
                    .on_click(cx.listener(move |hub, _, _, cx| hub.open(Some(url.clone()), cx))),
            );
        } else if current {
            content = content.child(
                row()
                    .gap_1()
                    .text_color(rgb(p.accent))
                    .child(icon("icons/circle-check.svg"))
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(self.t("Установлено", "Installed")),
                    ),
            );
        }
        let item = id.to_owned();
        let toggle = self.t("Сведения", "Details");
        content = content.child(
            Button::new(SharedString::from(format!("details-{id}")))
                .ghost()
                .icon(icon(if expanded {
                    "icons/chevron-up.svg"
                } else {
                    "icons/chevron-down.svg"
                }))
                .accessibility_label(format!("{toggle} · {name}"))
                .aria_expanded(expanded)
                .tooltip(toggle)
                .on_click(cx.listener(move |hub, _, _, cx| {
                    hub.expanded = if hub.expanded.as_ref() == Some(&item) {
                        None
                    } else {
                        Some(item.clone())
                    };
                    cx.notify();
                })),
        );
        col()
            .p(px(if compact { 10. } else { 18. }))
            .flex_none()
            .gap_3()
            .rounded(px(if compact { 9. } else { 13. }))
            .border_1()
            .border_color(rgb(p.border))
            .bg(rgb(if self.preferences.dark {
                0x1a231e
            } else {
                0xfffdf8
            }))
            .child(content)
            .when(expanded, |card| card.child(self.details(id, cx)))
    }

    fn message(&self, m: Message) -> &'static str {
        match m {
            Message::Opened => self.t("Birchpad запущен.", "Birchpad launched."),
            Message::InstallFailed => self.t(
                "Не удалось завершить установку. Проверьте состояние приложения.",
                "Installation did not finish. Check the installed application.",
            ),
            Message::UpdateFailed => self.t(
                "Не удалось обновить Birch Hub. Можно повторить вручную.",
                "Birch Hub could not update. You can retry manually.",
            ),
            Message::Installed => self.t("Birchpad установлен.", "Birchpad installed."),
            Message::LaunchFailed => self.t(
                "Не удалось запустить Birchpad. Проверьте установку.",
                "Could not launch Birchpad. Check the installation.",
            ),
            Message::Cancelled => self.t("Загрузка отменена.", "Download cancelled."),
            Message::CannotSave => self.t(
                "Не удалось сохранить настройки.",
                "Could not save preferences.",
            ),
            Message::PageFailed => self.t(
                "Не удалось открыть страницу релиза.",
                "Could not open the release page.",
            ),
            Message::Demo => self.t(
                "В деморежиме запуск отключён.",
                "Launching is disabled in demo mode.",
            ),
        }
    }

    fn confirmation(&self, task: &Task, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let asset = task.download();
        let mut section = col()
            .gap_3()
            .p(px(if self.compact() { 12. } else { 20. }))
            .border_1()
            .border_color(rgb(p.border))
            .rounded_lg()
            .bg(rgb(p.surface))
            .child(
                div()
                    .text_size(px(18.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(if task.is_update() {
                        self.t("Обновление Birch Hub", "Update Birch Hub")
                    } else {
                        self.t("Установка Birchpad", "Install Birchpad")
                    }),
            )
            .child(div().text_size(px(14.)).child(asset.file.clone()))
            .child(self.small(format!(
                "GitHub  ·  SecurityTrip  ·  {:.1} {}  ·  Windows x64",
                asset.size as f64 / 1048576.,
                self.t("МиБ", "MiB")
            )));
        let mut controls = row().gap_2().justify_end();
        let cancel = action_button("cancel", Label::Cancel, self.language())
            .on_click(cx.listener(|hub, _, _, cx| hub.cancel(cx)));
        match &self.step {
            Step::Review(_) if self.mode == Mode::Demo => {
                section = section.child(self.small(self.t(
                    "Демонстрация. Загрузка и запуск отключены.",
                    "Preview only. Downloads and launching are disabled.",
                )));
                controls = controls.child(cancel.label(self.t("Назад", "Back")));
            }
            Step::Review(_) | Step::Failed(_) => {
                let failed = matches!(self.step, Step::Failed(_));
                section=section.child(self.small(if failed {
                    self.t("Не удалось загрузить или проверить файл. Повторите попытку или обновите каталог.","Download or verification failed. Retry or refresh the catalog.")
                }else{self.t("После проверки файла вы сможете подтвердить запуск.","You can confirm the launch after the file is verified.")}));
                controls = controls.child(cancel).child(
                    action_button(
                        "download",
                        if failed {
                            Label::Retry
                        } else {
                            Label::Download
                        },
                        self.language(),
                    )
                    .primary()
                    .on_click(cx.listener(|hub, _, _, cx| hub.download(cx))),
                );
            }
            Step::Downloading(_, progress) => {
                let pct = progress.bytes.load(Ordering::Relaxed) as f32 / asset.size as f32;
                let stopping = progress.cancelled.load(Ordering::Relaxed);
                let label = if stopping {
                    self.t("Отмена…", "Cancelling…").to_owned()
                } else if pct >= 1. {
                    self.t("Проверка файла…", "Verifying file…").to_owned()
                } else {
                    format!("{} {:.0}%", self.t("Загрузка", "Downloading"), pct * 100.)
                };
                section = section.child(self.small(label)).child(
                    div()
                        .h(px(5.))
                        .w_full()
                        .rounded_md()
                        .bg(rgb(p.border))
                        .child(
                            div()
                                .h_full()
                                .w(relative(pct.clamp(0., 1.)))
                                .bg(rgb(p.accent))
                                .rounded_md(),
                        ),
                );
                controls = controls.child(cancel.disabled(stopping));
            }
            Step::Ready(_) => {
                section = section.child(self.small(self.t(
                    "Размер и SHA-256 проверены. Продолжить?",
                    "Size and SHA-256 verified. Continue?",
                )));
                let label = if task.is_update() {
                    self.t("Обновить и перезапустить", "Update and restart")
                } else {
                    self.t("Запустить установщик", "Run installer")
                };
                controls = controls.child(cancel).child(
                    Button::new("apply")
                        .label(label)
                        .primary()
                        .on_click(cx.listener(|hub, _, _, cx| hub.apply(cx))),
                );
            }
            _ => {}
        }
        section.child(controls)
    }

    fn status(&self) -> &'static str {
        if self.refreshing {
            return self.t("Проверяем приложения…", "Checking applications…");
        }
        if self.mode == Mode::Demo {
            return self.t("Подпись проверена", "Signature verified");
        }
        if self.mode == Mode::Offline {
            return self.t("Автономный режим", "Offline");
        }
        match self.library.catalog.origin {
            Origin::Live => self.t("Каталог проверен", "Catalog verified"),
            Origin::Cached => self.t("Каталог из проверенного кеша", "Verified cached catalog"),
            Origin::Unavailable => self.t("Каталог недоступен", "Catalog unavailable"),
            Origin::Disabled if self.profile.is_none() => {
                self.t("Профиль недоступен", "Profile unavailable")
            }
            Origin::Disabled => self.t("Локальный режим", "Local mode"),
        }
    }
}

impl Render for Hub {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette();
        let compact = self.compact();
        let can_refresh = matches!(self.step, Step::Idle) && !self.opening && !self.refreshing;
        let mut body = col()
            .id("products")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(if compact { 12. } else { 24. }))
            .py(px(if compact { 8. } else { 22. }))
            .gap(px(if compact { 8. } else { 12. }));
        let refresh = self.t("Обновить список", "Refresh");
        body = body.child(
            row()
                .flex_none()
                .when(!compact, |r| r.mb_1())
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(if compact { 16. } else { 23. }))
                        .child(self.t("Приложения", "Applications")),
                )
                .child(spacer())
                .child(
                    Button::new("refresh")
                        .ghost()
                        .icon(icon("icons/refresh-cw.svg"))
                        .when(!compact, |b| b.label(refresh))
                        .when(compact, |b| {
                            b.small().tooltip(refresh).accessibility_label(refresh)
                        })
                        .disabled(!can_refresh)
                        .on_click(cx.listener(|hub, _, _, cx| hub.refresh(cx))),
                ),
        );
        match &self.step {
            Step::Idle => {
                body = body.child(self.card(PAD, "Birchpad", cx)).child(self.card(
                    HUB,
                    "Birch Hub",
                    cx,
                ));
                if let Some(doc) = &self.library.catalog.document {
                    for product in &doc.products {
                        if !matches!(product.id.as_str(), PAD | HUB) {
                            body = body.child(self.card(&product.id, &product.name, cx));
                        }
                    }
                }
                if let Some(message) = self.message {
                    body = body.child(self.small(self.message(message)));
                } else if compact && self.mode == Mode::Demo {
                    body = body.child(self.small(self.t(
                        "Демо · загрузка и запуск отключены",
                        "Demo · downloads and launch disabled",
                    )));
                } else if self.mode == Mode::Demo {
                    body = body.child(self.small(self.t(
                        "Тестовый каталог. Загрузка и установка отключены.",
                        "Test catalog. Downloads and installation are disabled.",
                    )));
                } else if !compact
                    && self.library.catalog.origin == Origin::Disabled
                    && !self.refreshing
                {
                    body = body.child(self.small(self.t(
                        "Каталог пока не подключён. Доступен запуск установленных приложений.",
                        "The catalog is not connected yet. You can launch installed apps.",
                    )));
                }
            }
            Step::Review(task) | Step::Failed(task) | Step::Downloading(task, _) => {
                body = body.child(self.confirmation(task, cx))
            }
            Step::Ready(staged) => body = body.child(self.confirmation(&staged.task, cx)),
            Step::Applying => {
                body =
                    body.child(self.small(
                        self.t("Ожидаем завершения установки…", "Waiting for installation…"),
                    ))
            }
        }
        col()
            .size_full()
            .bg(rgb(p.background))
            .text_color(rgb(p.text))
            .text_size(px(14.))
            .when(compact, |panel| {
                panel.border_1().border_color(rgb(p.border))
            })
            .child(self.header(cx))
            .child(body)
            .child(
                row()
                    .flex_none()
                    .gap_2()
                    .h(px(if compact { 34. } else { 44. }))
                    .px(px(if compact { 14. } else { 24. }))
                    .border_t_1()
                    .border_color(rgb(p.border))
                    .child(div().size(px(7.)).rounded_full().bg(rgb(
                        if self.library.catalog.origin == Origin::Live {
                            p.accent
                        } else {
                            p.muted
                        },
                    )))
                    .child(self.small(self.status()).min_w_0().truncate())
                    .child(spacer())
                    .child(self.small(self.library.platform.map(platform_label).unwrap_or("—")))
                    .when(!compact, |bar| {
                        bar.child(self.small(format!("·  Hub {}", library::version())))
                    }),
            )
    }
}
