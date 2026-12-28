//! A single Hub notification icon, owned and polled on GPUI's UI thread.
//! The native menu only produces intents. The application owns all actions.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub enum TrayCommand {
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

    pub fn next(&self) -> Option<TrayCommand> {
        use tray_icon::{MouseButton, TrayIconEvent, menu::MenuEvent};

        // Native events are process-wide. Ignore stale IDs after a language switch.
        for event in MenuEvent::receiver().try_iter() {
            if let Some((_, command)) = self.commands.iter().find(|(id, _)| *id == event.id) {
                return Some(*command);
            }
        }
        for event in TrayIconEvent::receiver().try_iter() {
            if let TrayIconEvent::DoubleClick {
                id,
                button: MouseButton::Left,
                ..
            } = event
                && id == self.icon.id()
            {
                return Some(TrayCommand::Show);
            }
        }
        None
    }
}

// Unsupported hosts keep their normal window behavior.
#[cfg(not(windows))]
impl Tray {
    pub fn new(_russian: bool) -> anyhow::Result<Self> {
        anyhow::bail!("the notification icon is available only on Windows")
    }

    pub fn next(&self) -> Option<TrayCommand> {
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
