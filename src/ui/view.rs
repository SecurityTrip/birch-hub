use gpui_kit::{Image, ImageFormat, ImageSource, img};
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
            .px(px(24.))
            .h(px(64.))
            .gap_2()
            .bg(rgb(p.surface))
            .border_b_1()
            .border_color(rgb(p.border))
            .child(
                row()
                    .size(px(32.))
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
                    .text_size(px(19.))
                    .child("Birch Hub"),
            )
            .when(self.mode != Mode::Normal, |bar| {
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
            .when(self.tray.is_some(), |bar| {
                let label = self.t("Свернуть в трей", "Minimize to tray");
                bar.child(
                    Button::new("to-tray")
                        .ghost()
                        .tooltip(label)
                        .accessibility_label(label)
                        .icon(icon("icons/panel-bottom.svg"))
                        .disabled(self.applying())
                        .on_click(cx.listener(|app, _, window, cx| {
                            if app.tray.is_some() && !app.applying() {
                                app.hidden = true;
                                window.remove_window();
                                cx.notify();
                            }
                        })),
                )
            })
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
                            .w(px(190.))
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
        let glyph = if id == HUB {
            "icons/layout-dashboard.svg"
        } else {
            "icons/gallery-vertical-end.svg"
        };
        let product_icon = if id == PAD {
            img(ImageSource::Image(EDITOR_ICON.clone()))
                .size(px(48.))
                .flex_none()
                .into_any_element()
        } else {
            row()
                .flex_none()
                .size(px(48.))
                .rounded(px(13.))
                .justify_center()
                .bg(rgb(p.selected))
                .child(icon(glyph).with_size(px(26.)).text_color(rgb(p.accent)))
                .into_any_element()
        };
        let mut content = row().gap(px(14.)).child(product_icon).child(
            col()
                .min_w_0()
                .flex_1()
                .gap_1()
                .child(
                    div()
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(17.))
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
                    .icon(icon("icons/arrow-down.svg"))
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
                    .icon(icon("icons/external-link.svg"))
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
            .p(px(18.))
            .flex_none()
            .gap_3()
            .rounded(px(13.))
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
            .p(px(20.))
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
            return self.t("Подпись каталога проверена", "Catalog signature verified");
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
        let can_refresh = matches!(self.step, Step::Idle) && !self.opening && !self.refreshing;
        let mut body = col()
            .id("products")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(24.))
            .py(px(22.))
            .gap_3();
        let refresh = self.t("Обновить список", "Refresh");
        body = body.child(
            row()
                .mb_1()
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(23.))
                        .child(self.t("Приложения", "Applications")),
                )
                .child(spacer())
                .child(
                    Button::new("refresh")
                        .ghost()
                        .icon(icon("icons/refresh-cw.svg"))
                        .label(refresh)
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
                } else if self.mode == Mode::Demo {
                    body = body.child(self.small(self.t(
                        "Тестовый каталог. Загрузка и установка отключены.",
                        "Test catalog. Downloads and installation are disabled.",
                    )));
                } else if self.library.catalog.origin == Origin::Disabled && !self.refreshing {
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
            .child(self.header(cx))
            .child(body)
            .child(
                row()
                    .flex_none()
                    .gap_2()
                    .h(px(44.))
                    .px(px(24.))
                    .border_t_1()
                    .border_color(rgb(p.border))
                    .child(div().size(px(7.)).rounded_full().bg(rgb(
                        if self.library.catalog.origin == Origin::Live {
                            p.accent
                        } else {
                            p.muted
                        },
                    )))
                    .child(self.small(self.status()))
                    .child(spacer())
                    .child(self.small(self.library.platform.map(platform_label).unwrap_or("—")))
                    .child(self.small(format!("·  Hub {}", library::version()))),
            )
    }
}
