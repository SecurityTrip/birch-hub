//! A single Hub notification icon, owned by GPUI's UI thread.
//! The native menu only produces intents. The application owns all actions.

/// Physical screen pixels, including negative origins on multi-monitor desktops.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Anchor {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

#[cfg(windows)]
impl Anchor {
    fn from_rect(rect: tray_icon::Rect) -> Option<Self> {
        let width = i32::try_from(rect.size.width).ok()?;
        let height = i32::try_from(rect.size.height).ok()?;
        if width == 0 || height == 0 {
            return None;
        }
        Some(Self {
            x: rect.position.x.round() as i32,
            y: rect.position.y.round() as i32,
            width,
            height,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub enum TrayCommand {
    Toggle(Anchor),
    Show,
    Launch,
    Refresh,
    Quit,
}

#[cfg(any(windows, test))]
fn labels(russian: bool) -> [(TrayCommand, &'static str); 4] {
    use TrayCommand::*;
    if russian {
        [
            (Show, "Открыть Birch Hub"),
            (Launch, "Запустить Birchpad"),
            (Refresh, "Обновить список"),
            (Quit, "Выйти"),
        ]
    } else {
        [
            (Show, "Open Birch Hub"),
            (Launch, "Launch Birchpad"),
            (Refresh, "Refresh list"),
            (Quit, "Quit"),
        ]
    }
}

#[cfg(any(windows, test))]
const SIZE: u32 = 32;

/// The same light panels and green tile as the Hub header, aligned to a 16 px grid.
#[cfg(any(windows, test))]
fn icon_pixels() -> Vec<u8> {
    let mut rgba = Vec::with_capacity((SIZE * SIZE * 4) as usize);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let dx = x.abs_diff(x.clamp(7, 24));
            let dy = y.abs_diff(y.clamp(7, 24));
            let panel = ((6..14).contains(&x) && ((6..18).contains(&y) || (20..26).contains(&y)))
                || ((18..26).contains(&x) && ((6..12).contains(&y) || (14..26).contains(&y)));
            let rgb = if panel {
                birch_ui::BIRCH.background
            } else {
                birch_ui::BIRCH.accent
            };
            let [_, r, g, b] = rgb.to_be_bytes();
            let alpha = if dx * dx + dy * dy <= 52 { 255 } else { 0 };
            rgba.extend_from_slice(&[r, g, b, alpha]);
        }
    }
    rgba
}

#[cfg(windows)]
pub enum NativeEvent {
    Toggle(tray_icon::TrayIconId, Anchor),
    Menu(tray_icon::menu::MenuId),
}

/// Install exactly once before creating the first icon. Both libraries fix their
/// process-wide handlers on first use, including when no handler is registered.
#[cfg(windows)]
pub fn events() -> async_channel::Receiver<NativeEvent> {
    use tray_icon::{TrayIconEvent, menu::MenuEvent};
    let (sender, receiver) = async_channel::unbounded();
    let icons = sender.clone();
    TrayIconEvent::set_event_handler(Some(move |event| {
        if let Some(toggle) = click(event) {
            let _ = icons.try_send(toggle);
        }
    }));
    MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
        let _ = sender.try_send(NativeEvent::Menu(event.id));
    }));
    receiver
}

#[cfg(windows)]
fn click(event: tray_icon::TrayIconEvent) -> Option<NativeEvent> {
    use tray_icon::{MouseButton, MouseButtonState, TrayIconEvent};
    // Windows delivers Down, Up, DoubleClick, Up for a double-click. Acting
    // only on Down gives an immediate single toggle without a debounce timer.
    let TrayIconEvent::Click {
        id,
        button: MouseButton::Left,
        button_state: MouseButtonState::Down,
        position,
        rect,
    } = event
    else {
        return None;
    };
    // Capture the rectangle before Explorer can collapse its overflow flyout.
    // A zero-sized rectangle still has a known click position.
    let anchor = Anchor::from_rect(rect).unwrap_or_else(|| Anchor {
        x: position.x.round() as i32,
        y: position.y.round() as i32,
        width: 1,
        height: 1,
    });
    Some(NativeEvent::Toggle(id, anchor))
}

#[cfg(windows)]
impl NativeEvent {
    // A language change recreates the menu and icon. Resolve IDs only on the
    // UI thread, against the live instance, so queued stale events have no effect.
    fn resolve(
        self,
        icon: &tray_icon::TrayIconId,
        menu: &[(tray_icon::menu::MenuId, TrayCommand)],
    ) -> Option<TrayCommand> {
        match self {
            Self::Toggle(id, anchor) => (id == icon).then_some(TrayCommand::Toggle(anchor)),
            Self::Menu(id) => menu
                .iter()
                .find_map(|(key, cmd)| (key == &id).then_some(*cmd)),
        }
    }
}

pub struct Tray {
    #[cfg(windows)]
    icon: tray_icon::TrayIcon,
    #[cfg(windows)]
    commands: Vec<(tray_icon::menu::MenuId, TrayCommand)>,
}

#[cfg(windows)]
impl Tray {
    pub fn new(russian: bool) -> anyhow::Result<Self> {
        use tray_icon::{
            Icon, TrayIconBuilder,
            menu::{Menu, MenuItem, PredefinedMenuItem},
        };

        let menu = Menu::new();
        let mut commands = Vec::new();
        for (command, label) in labels(russian) {
            if command == TrayCommand::Quit {
                menu.append(&PredefinedMenuItem::separator())?;
            }
            let item = MenuItem::new(label, true, None);
            menu.append(&item)?;
            commands.push((item.id().clone(), command));
        }
        let icon = TrayIconBuilder::new()
            .with_icon(Icon::from_rgba(icon_pixels(), SIZE, SIZE)?)
            .with_tooltip("Birch Hub")
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()?;
        Ok(Self { icon, commands })
    }

    pub fn anchor(&self) -> Option<Anchor> {
        self.icon.rect().and_then(Anchor::from_rect)
    }

    pub fn command(&self, event: NativeEvent) -> Option<TrayCommand> {
        event.resolve(self.icon.id(), &self.commands)
    }
}

// Unsupported hosts keep their normal window behavior.
#[cfg(not(windows))]
impl Tray {
    pub fn new(_russian: bool) -> anyhow::Result<Self> {
        anyhow::bail!("the notification icon is available only on Windows")
    }

    pub fn anchor(&self) -> Option<Anchor> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_commands_are_stable_across_locales() {
        use TrayCommand::*;
        for lang in [true, false] {
            assert_eq!(
                labels(lang).map(|(cmd, _)| cmd),
                [Show, Launch, Refresh, Quit]
            );
        }
        for ((_, ru), (_, en)) in labels(true).into_iter().zip(labels(false)) {
            assert!(!ru.is_empty() && !en.is_empty() && ru != en);
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_native_double_click_toggles_once_at_the_original_icon_rectangle() {
        use tray_icon::{
            MouseButton, MouseButtonState, Rect, TrayIconEvent, TrayIconId,
            dpi::{PhysicalPosition, PhysicalSize},
        };
        let id = TrayIconId::new("current");
        let rect = Rect {
            position: PhysicalPosition::new(-134.0, -48.0),
            size: PhysicalSize::new(32, 28),
        };
        let position = PhysicalPosition::new(-120.0, -32.0);
        let mouse = |button, button_state| TrayIconEvent::Click {
            id: id.clone(),
            position,
            rect,
            button,
            button_state,
        };
        let down = mouse(MouseButton::Left, MouseButtonState::Down);
        let up = mouse(MouseButton::Left, MouseButtonState::Up);
        let double = TrayIconEvent::DoubleClick {
            id: id.clone(),
            position,
            rect,
            button: MouseButton::Left,
        };
        assert!(
            click(down.clone())
                .unwrap()
                .resolve(&TrayIconId::new("old"), &[])
                .is_none()
        );
        assert!(click(mouse(MouseButton::Right, MouseButtonState::Down)).is_none());
        let toggles = [down, up.clone(), double, up]
            .into_iter()
            .filter_map(click)
            .filter_map(|event| event.resolve(&id, &[]))
            .collect::<Vec<_>>();
        assert_eq!(
            toggles,
            [TrayCommand::Toggle(Anchor {
                x: -134,
                y: -48,
                width: 32,
                height: 28
            })]
        );
        assert_eq!(Anchor::from_rect(Rect::default()), None);
        let without_size = TrayIconEvent::Click {
            id: id.clone(),
            position,
            rect: Rect::default(),
            button: MouseButton::Left,
            button_state: MouseButtonState::Down,
        };
        assert_eq!(
            click(without_size).unwrap().resolve(&id, &[]),
            Some(TrayCommand::Toggle(Anchor {
                x: -120,
                y: -32,
                width: 1,
                height: 1
            }))
        );
    }

    #[cfg(windows)]
    #[test]
    fn queued_menu_actions_only_reach_the_current_instance() {
        use tray_icon::{TrayIconId, menu::MenuId};
        let id = TrayIconId::new("active");
        let items = [(MenuId::new("refresh-en"), TrayCommand::Refresh)];
        let (sender, receiver) = async_channel::unbounded();
        for name in ["refresh-ru", "refresh-en"] {
            sender
                .try_send(NativeEvent::Menu(MenuId::new(name)))
                .unwrap();
        }
        assert_eq!(receiver.try_recv().unwrap().resolve(&id, &items), None);
        assert_eq!(
            receiver.try_recv().unwrap().resolve(&id, &items),
            Some(TrayCommand::Refresh)
        );
    }

    #[test]
    fn icon_has_alpha_and_four_light_panels() {
        let rgba = icon_pixels();
        assert_eq!(rgba.len(), (SIZE * SIZE * 4) as usize);
        let pixel = |x: usize, y: usize| {
            let i = (y * SIZE as usize + x) * 4;
            [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
        };
        assert_eq!(pixel(0, 0)[3], 0);
        assert_eq!(pixel(16, 16), [0x2c, 0x71, 0x49, 0xff]);
        for (x, y) in [(10, 10), (10, 22), (22, 10), (22, 22)] {
            assert_eq!(pixel(x, y), [0xf8, 0xf4, 0xea, 0xff]);
        }
    }
}
