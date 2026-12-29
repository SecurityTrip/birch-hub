//! Sign-in registration belongs to the installed Windows Hub, never the shared ZIP profile.
//! Keep a separate initialization marker so a missing Run value stays disabled after updates.

use anyhow::Result;

pub(crate) fn initialize() -> Option<Result<bool>> {
    #[cfg(windows)]
    {
        registration::apply(registration::Action::Initialize)
    }
    #[cfg(not(windows))]
    {
        None
    }
}

pub(crate) fn set(enabled: bool) -> Result<()> {
    #[cfg(windows)]
    if let Some(result) = registration::apply(registration::Action::Set(enabled)) {
        return result.map(|_| ());
    }
    #[cfg(not(windows))]
    let _ = enabled;
    anyhow::bail!("Startup requires the Windows x64 installation")
}

#[cfg(windows)]
pub(crate) fn uninstall() {
    if let Some(Err(error)) = registration::apply(registration::Action::Uninstall) {
        eprintln!("Cannot remove Birch Hub startup entry: {error}");
    }
}

#[cfg(any(windows, test))]
mod registration {
    use std::path::Path;

    use anyhow::{Context, Result, ensure};

    #[derive(Clone, Copy)]
    pub(super) enum Action {
        Initialize,
        Set(bool),
        Uninstall,
    }

    #[derive(Clone, Copy)]
    enum Slot {
        Run,
        Marker,
    }

    fn command(exe: &Path) -> Result<String> {
        ensure!(
            exe.is_absolute() && exe.ends_with(Path::new("current").join("birch-hub.exe")),
            "Unexpected Hub executable"
        );
        let path = exe.to_str().context("Invalid sign-in path")?;
        ensure!(!path.contains(['"', '\0']), "Invalid sign-in path");
        let command = format!(r#""{path}" --startup"#);
        ensure!(
            command.encode_utf16().count() <= 260,
            "Sign-in path too long"
        );
        Ok(command)
    }

    fn reconcile(
        action: Action,
        expected: &str,
        run: Option<&str>,
        marker: Option<&str>,
        mut write: impl FnMut(Slot, Option<&str>) -> Result<()>,
    ) -> Result<bool> {
        ensure!(
            run.is_none_or(|s| s == expected) && marker.is_none_or(|s| s == expected),
            "Another application owns this startup entry"
        );
        let enabled = run.is_some();
        let wanted = match action {
            Action::Initialize if marker.is_some() => return Ok(enabled),
            Action::Initialize => true,
            Action::Set(value) => value,
            Action::Uninstall => {
                if marker.is_some() {
                    if enabled {
                        write(Slot::Run, None)?;
                    }
                    write(Slot::Marker, None)?;
                }
                return Ok(false);
            }
        };
        if marker.is_none() {
            write(Slot::Marker, Some(expected))?;
        }
        if wanted != enabled
            && let Err(error) = write(Slot::Run, wanted.then_some(expected))
        {
            // A failed first registration is not an opt-out. Retry it on the next launch.
            if marker.is_none() && wanted {
                let _ = write(Slot::Marker, None);
            }
            return Err(error);
        }
        Ok(wanted)
    }

    #[cfg(windows)]
    impl Slot {
        fn location(self) -> (&'static str, &'static str) {
            match self {
                Self::Run => (r"Software\Microsoft\Windows\CurrentVersion\Run", "BirchHub"),
                Self::Marker => (r"Software\BirchHub", "StartupCommand"),
            }
        }

        fn read(self) -> Result<Option<String>> {
            use winreg::{
                HKCU,
                enums::KEY_QUERY_VALUE,
                types::{FromRegValue, ToRegValue},
            };

            let (path, name) = self.location();
            match HKCU
                .open_subkey_with_flags(path, KEY_QUERY_VALUE)
                .and_then(|key| key.get_raw_value(name))
            {
                Ok(raw) => {
                    let value = String::from_reg_value(&raw)?;
                    ensure!(raw == value.to_reg_value(), "Unexpected sign-in value");
                    Ok(Some(value))
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(error) => Err(error.into()),
            }
        }

        fn write(self, value: Option<&str>) -> Result<()> {
            use winreg::{HKCU, enums::KEY_SET_VALUE};

            let (path, name) = self.location();
            if let Some(value) = value {
                let (key, _) = HKCU.create_subkey_with_flags(path, KEY_SET_VALUE)?;
                key.set_value(name, &value)?;
            } else {
                HKCU.open_subkey_with_flags(path, KEY_SET_VALUE)?
                    .delete_value(name)?;
            }
            Ok(())
        }
    }

    #[cfg(windows)]
    pub(super) fn apply(action: Action) -> Option<Result<bool>> {
        if cfg!(any(test, debug_assertions))
            || crate::platform::host() != Some(birch_feed::Platform::WindowsX64)
            || (!matches!(action, Action::Uninstall) && !crate::self_update::installed())
        {
            return None;
        }
        Some(update(action))
    }

    #[cfg(windows)]
    fn update(action: Action) -> Result<bool> {
        // Update.exe or sq.version can already be gone at uninstall. In that case
        // only a matching marker and the exact local command allow removal.
        let exe = std::env::current_exe()?;
        ensure!(crate::platform::plain_file(&exe), "Invalid Hub executable");
        reconcile(
            action,
            &command(&exe)?,
            Slot::Run.read()?.as_deref(),
            Slot::Marker.read()?.as_deref(),
            Slot::write,
        )
    }

    #[cfg(test)]
    mod tests {
        use super::{Action::*, *};

        #[test]
        fn qualified_current_executable_is_quoted_with_only_the_startup_flag() {
            let root = std::env::current_dir()
                .unwrap()
                .ancestors()
                .last()
                .unwrap()
                .join("Birch Hub 한글");
            let app = root.join("current").join("birch-hub.exe");
            assert_eq!(
                command(&app).unwrap(),
                format!(r#""{}" --startup"#, app.display())
            );
            assert!(command(Path::new("current/birch-hub.exe")).is_err());
            assert!(command(&root.join("birch-hub.exe")).is_err());
            assert!(command(&app.with_file_name("birchpad.exe")).is_err());
            assert!(command(&root.join("a\"b").join("current/birch-hub.exe")).is_err());
            let remaining = 260 - command(&app).unwrap().encode_utf16().count() - 1;
            let within = root
                .join("x".repeat(remaining))
                .join("current/birch-hub.exe");
            let over = root
                .join("x".repeat(remaining + 1))
                .join("current/birch-hub.exe");
            assert!(command(&within).is_ok());
            assert!(command(&over).is_err());
        }

        #[test]
        fn enable_once_preserve_opt_out_and_remove_only_owned_entries() {
            let mut entries = [None::<String>, None];
            let mut apply = |action| {
                let current = entries.clone();
                let mut writes = 0;
                let enabled = reconcile(
                    action,
                    "hub",
                    current[0].as_deref(),
                    current[1].as_deref(),
                    |slot, value| {
                        entries[slot as usize] = value.map(str::to_owned);
                        writes += 1;
                        Ok(())
                    },
                )
                .unwrap();
                (enabled, writes)
            };
            assert_eq!(apply(Initialize), (true, 2));
            assert_eq!(apply(Initialize), (true, 0));
            assert_eq!(apply(Set(false)), (false, 1));
            assert_eq!(apply(Initialize), (false, 0));
            assert_eq!(apply(Set(false)), (false, 0));
            assert_eq!(apply(Set(true)), (true, 1));
            assert_eq!(apply(Uninstall), (false, 2));
            assert_eq!(apply(Uninstall), (false, 0));
            assert_eq!(entries, [None, None]);
        }

        #[test]
        fn failed_first_registration_leaves_no_opt_out_marker() {
            let mut marked = false;
            let result = reconcile(Initialize, "hub", None, None, |slot, value| {
                match slot {
                    Slot::Marker => marked = value.is_some(),
                    Slot::Run => anyhow::bail!("access denied"),
                }
                Ok(())
            });
            assert!(result.is_err());
            assert!(!marked);
        }

        #[test]
        fn never_clobbers_another_entry_or_reports_success_after_failed_write() {
            for action in [Initialize, Set(true), Set(false), Uninstall] {
                for (run, marker) in [(Some("other"), Some("hub")), (Some("hub"), Some("other"))] {
                    assert!(
                        reconcile(action, "hub", run, marker, |_, _| panic!("foreign entry"))
                            .is_err()
                    );
                }
            }
            let result = reconcile(Set(false), "hub", Some("hub"), Some("hub"), |_, _| {
                anyhow::bail!("read only")
            });
            assert!(result.is_err());
        }
    }
}
