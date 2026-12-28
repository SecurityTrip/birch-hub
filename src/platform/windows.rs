//! Velopack's per-user installation and the stable, machine-wide Windows MSI.
use std::fs::{self, File};
use std::io::{ErrorKind, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use birch_feed::{Platform, Version};

use super::{Installation, absolute, linked, metadata, plain_file};

struct Locations {
    user: PathBuf,
    machine: PathBuf,
}

#[cfg(windows)]
fn locations() -> Option<Locations> {
    Some(Locations {
        user: super::location("LOCALAPPDATA")?.join("Birchpad"),
        machine: super::location("ProgramW6432")
            .or_else(|| super::location("ProgramFiles"))?
            .join("Birchpad"),
    })
}

fn pe(path: &Path) -> Result<()> {
    ensure!(plain_file(path), "expected an ordinary local executable");
    let mut file = File::open(path)?;
    let mut header = [0; 64];
    file.read_exact(&mut header)?;
    ensure!(header.starts_with(b"MZ"), "missing executable header");
    let offset = u32::from_le_bytes(header[60..64].try_into()?);
    file.seek(SeekFrom::Start(u64::from(offset)))?;
    let mut magic = [0; 4];
    file.read_exact(&mut magic)?;
    ensure!(magic == *b"PE\0\0", "missing PE signature");
    Ok(())
}

impl Locations {
    fn installed(&self) -> Option<Installation> {
        let current = self.user.join("current");
        let path = current.join("birchpad.exe");
        if pe(&path).is_ok()
            && plain_file(&self.user.join("Update.exe"))
            && let Some(version) = metadata::velopack(&current.join("sq.version"), "birchpad.exe")
        {
            return Some(Installation {
                path,
                version: Some(version),
            });
        }
        // The machine-wide MSI does not ship a Velopack manifest or use its updater.
        let path = self.machine.join("birchpad.exe");
        pe(&path).ok()?;
        Some(Installation {
            path,
            version: None,
        })
    }

    fn ready_for_install(&self) -> Result<()> {
        // Birchpad user data also lives in this folder. Its presence alone is harmless.
        idle(&self.user)?;
        for path in [
            self.user.join("current"),
            self.user.join("Update.exe"),
            self.machine.join("birchpad.exe"),
        ] {
            ensure!(
                matches!(fs::symlink_metadata(path), Err(e) if e.kind() == ErrorKind::NotFound),
                "Birchpad is installed, updating or inaccessible"
            );
        }
        Ok(())
    }
}

// Velopack holds packages/.velopack_lock with FileShare.None on Windows.
// An idle copy may leave the file behind. Never create, delete or hold its lock.
fn idle(root: &Path) -> Result<()> {
    let lock = root.join("packages/.velopack_lock");
    for parent in [root, root.join("packages").as_path()] {
        match fs::symlink_metadata(parent) {
            Ok(m) => ensure!(
                m.is_dir() && !linked(&m),
                "unexpected installation directory"
            ),
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
        }
    }
    match fs::symlink_metadata(&lock) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
        Ok(_) => {
            ensure!(plain_file(&lock), "invalid Velopack lock");
            File::open(&lock).context("Birchpad update in progress")?;
            Ok(())
        }
    }
}

#[cfg(windows)]
pub(super) fn detect() -> Option<Installation> {
    locations()?.installed()
}

#[cfg(windows)]
pub(super) fn check_updater(path: &Path) -> Result<()> {
    let dirs = locations().context("missing installation paths")?;
    if path == dirs.user.join("current/birchpad.exe") {
        idle(&dirs.user)?;
    }
    Ok(())
}

fn setup_with(
    dirs: &Locations,
    host: Option<Platform>,
    profile: &Path,
    temp: &Path,
    path: &Path,
    run_and_wait: impl FnOnce(&Path) -> Result<()>,
) -> Result<()> {
    ensure!(
        host == Some(Platform::WindowsX64),
        "automatic installation requires Windows x64"
    );
    let directory = path.parent().context("invalid setup location")?;
    ensure!(
        absolute(path)
            && directory.parent() == Some(temp)
            && directory
                .file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.starts_with("birch-hub-")),
        "unexpected setup directory"
    );
    let version = path
        .file_name()
        .and_then(|s| s.to_str())
        .and_then(|s| s.strip_prefix("birchpad-"))
        .and_then(|s| s.strip_suffix("-windows-x64-setup.exe"))
        .context("expected the Birchpad Windows x64 setup file")?;
    let expected = Version::parse(version)?;
    pe(path)?;

    // This lock serializes Hub instances, independently of Birchpad's own updater.
    fs::create_dir_all(profile)?;
    let lock = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(profile.join("birchpad-setup.lock"))?;
    lock.try_lock()
        .context("another Birch Hub installation is in progress")?;
    dirs.ready_for_install()?;
    run_and_wait(path)?;
    let installed = dirs
        .installed()
        .context("setup ended without a detected Birchpad installation")?;
    ensure!(
        installed.version.as_ref() == Some(&expected),
        "setup did not install the expected version"
    );
    Ok(())
}

#[cfg(windows)]
pub(super) fn run_setup(path: &Path) -> Result<()> {
    let dirs = locations().context("missing installation paths")?;
    setup_with(
        &dirs,
        super::host(),
        &super::data_dir()?,
        &std::env::temp_dir(),
        path,
        |file| {
            let status = std::process::Command::new(file)
                .current_dir(file.parent().context("missing setup directory")?)
                .status()?;
            ensure!(
                status.success(),
                "Birchpad setup failed or was cancelled ({status})"
            );
            Ok(())
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    const SETUP: &str = "birchpad-0.9.7-windows-x64-setup.exe";

    fn fake_pe(path: &Path) {
        let mut bytes = [0_u8; 68];
        bytes[..2].copy_from_slice(b"MZ");
        bytes[60] = 64;
        bytes[64..].copy_from_slice(b"PE\0\0");
        fs::write(path, bytes).unwrap();
    }

    struct Fixture {
        _dir: TempDir,
        dirs: Locations,
        temp: PathBuf,
        file: PathBuf,
        profile: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let dir = TempDir::new().unwrap();
            let temp = dir.path().canonicalize().unwrap();
            let staging = temp.join("birch-hub-test");
            let file = staging.join(SETUP);
            fs::create_dir(&staging).unwrap();
            fake_pe(&file);
            Self {
                _dir: dir,
                dirs: Locations {
                    user: temp.join("Local/Birchpad"),
                    machine: temp.join("Program Files/Birchpad"),
                },
                profile: temp.join("Local/BirchHub/profile"),
                file,
                temp,
            }
        }

        fn setup(&self, path: &Path, run: impl FnOnce(&Path) -> Result<()>) -> Result<()> {
            setup_with(
                &self.dirs,
                Some(Platform::WindowsX64),
                &self.profile,
                &self.temp,
                path,
                run,
            )
        }

        fn install(&self, id: &str, version: &str, executable: &str) {
            let current = self.dirs.user.join("current");
            fs::create_dir_all(&current).unwrap();
            fake_pe(&current.join("birchpad.exe"));
            fake_pe(&self.dirs.user.join("Update.exe"));
            fs::write(current.join("sq.version"), format!(
                r#"<package xmlns="http://schemas.microsoft.com/packaging/2010/07/nuspec.xsd"><metadata><id>{id}</id><mainExe>{executable}</mainExe><version>{version}</version></metadata></package>"#
            )).unwrap();
        }
    }

    #[test]
    fn waits_for_the_runner_then_redetects_installation() {
        let f = Fixture::new();
        assert!(f.setup(&f.file, |_| Ok(())).is_err());
        assert!(f.setup(&f.file, |_| anyhow::bail!("cancelled")).is_err());
        f.setup(&f.file, |path| {
            assert_eq!(path, f.file);
            assert!(f.setup(path, |_| panic!("duplicate setup")).is_err());
            f.install("Birchpad", "0.9.7", "birchpad.exe");
            Ok(())
        })
        .unwrap();
        assert_eq!(
            f.dirs.installed().unwrap().version,
            Some(Version::new(0, 9, 7))
        );
        assert!(f.setup(&f.file, |_| panic!("already installed")).is_err());
    }

    #[test]
    fn rejects_other_targets_and_detects_version_mismatch() {
        let f = Fixture::new();
        assert!(
            setup_with(
                &f.dirs,
                Some(Platform::WindowsArm64),
                &f.profile,
                &f.temp,
                &f.file,
                |_| panic!("wrong host")
            )
            .is_err()
        );
        for name in [
            "birch-hub-0.9.7-windows-x64-setup.exe",
            "birchpad-0.9.7-windows-arm64-setup.exe",
            "other.cmd",
        ] {
            let path = f.file.with_file_name(name);
            fake_pe(&path);
            assert!(f.setup(&path, |_| panic!("wrong installer")).is_err());
        }
        let other = f.temp.join(SETUP);
        fake_pe(&other);
        assert!(f.setup(&other, |_| panic!("outside staging")).is_err());
        assert!(
            f.setup(&f.file, |_| {
                f.install("Birchpad", "0.9.6", "birchpad.exe");
                Ok(())
            })
            .is_err()
        );
    }

    #[test]
    fn malformed_or_mismatched_metadata_never_selects_a_program() {
        let f = Fixture::new();
        for (id, version, exe) in [
            ("BirchHub", "1.0.0", "birchpad.exe"),
            ("Birchpad", "1.0.0", "../other.exe"),
            ("Birchpad", "1", "birchpad.exe"),
        ] {
            f.install(id, version, exe);
            assert!(f.dirs.installed().is_none());
            assert!(
                f.setup(&f.file, |_| panic!("partial installation"))
                    .is_err()
            );
        }
        f.install("Birchpad", "1.0.0-rc.1", "birchpad.exe");
        assert_eq!(
            f.dirs.installed().unwrap().version.unwrap().to_string(),
            "1.0.0-rc.1"
        );
    }

    #[test]
    fn machine_install_and_updater_block_setup() {
        let f = Fixture::new();
        let path = f.dirs.user.join("packages/.velopack_lock");
        fs::create_dir_all(&path).unwrap();
        assert!(f.setup(&f.file, |_| panic!("invalid lock")).is_err());
        fs::remove_dir(&path).unwrap();
        fs::write(&path, []).unwrap();
        assert!(f.dirs.ready_for_install().is_ok());
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let _busy = File::options()
                .read(true)
                .share_mode(0)
                .open(&path)
                .unwrap();
            assert!(f.setup(&f.file, |_| panic!("update in progress")).is_err());
        }
        fs::create_dir_all(&f.dirs.machine).unwrap();
        let msi = f.dirs.machine.join("birchpad.exe");
        fake_pe(&msi);
        assert_eq!(f.dirs.installed().unwrap().path, msi);
        assert!(f.setup(&f.file, |_| panic!("MSI installed")).is_err());
    }
}
