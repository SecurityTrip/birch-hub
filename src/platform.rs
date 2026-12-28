//! Fixed local installation locations and user-initiated process launches.
//! Neither the catalog nor a cached path can name an executable to start.
use std::env;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, ensure};
use birch_feed::{Platform, Version};

#[cfg(any(windows, target_os = "macos", test))]
mod metadata;
#[cfg(test)]
mod tests;
#[cfg(any(windows, test))]
mod windows;

#[derive(Clone, Debug)]
pub struct Installation {
    pub path: PathBuf,
    pub version: Option<Version>,
}

pub fn host() -> Option<Platform> {
    use Platform::*;
    Some(match (env::consts::OS, env::consts::ARCH) {
        ("windows", "x86_64") => {
            // An emulated x64 process must not elect the native Windows x64 installer.
            if ["PROCESSOR_ARCHITEW6432", "PROCESSOR_ARCHITECTURE"]
                .iter()
                .any(|key| env::var(key).is_ok_and(|value| value.eq_ignore_ascii_case("arm64")))
            {
                WindowsArm64
            } else {
                WindowsX64
            }
        }
        ("windows", "aarch64") => WindowsArm64,
        ("linux", "x86_64") => LinuxX64,
        ("linux", "aarch64") => LinuxArm64,
        ("macos", "x86_64") => MacosX64,
        ("macos", "aarch64") => MacosArm64,
        _ => return None,
    })
}

fn absolute(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::path::Prefix;
        let Some(Component::Prefix(prefix)) = path.components().next() else {
            return false;
        };
        if !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)) {
            return false;
        }
    }
    path.is_absolute() && !path.components().any(|part| part == Component::ParentDir)
}

fn location(key: &str) -> Option<PathBuf> {
    env::var_os(key)
        .map(PathBuf::from)
        .filter(|path| absolute(path))
}

fn linked(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Junctions and other reparse points can redirect a trusted installation path.
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    meta.is_symlink()
}

pub(crate) fn plain_file(path: &Path) -> bool {
    absolute(path)
        && path.ancestors().enumerate().all(|(index, part)| {
            fs::symlink_metadata(part).is_ok_and(|meta| {
                !linked(&meta)
                    && if index == 0 {
                        meta.is_file()
                    } else {
                        meta.is_dir()
                    }
            })
        })
}

/// Independent of Birchpad and its settings, including when Hub runs from a ZIP.
pub fn data_dir() -> Result<PathBuf> {
    let dir = match env::consts::OS {
        "windows" => location("LOCALAPPDATA").map(|d| d.join("BirchHub/profile")),
        "macos" => location("HOME").map(|d| d.join("Library/Application Support/BirchHub")),
        _ => location("XDG_DATA_HOME")
            .or_else(|| location("HOME").map(|d| d.join(".local/share")))
            .map(|d| d.join("birch-hub")),
    }
    .context("no absolute Birch Hub profile directory")?;
    Ok(dir)
}

#[cfg(any(target_os = "linux", target_os = "macos", test))]
fn unix_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        plain_file(path) && fs::metadata(path).is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    plain_file(path)
}

pub fn detect() -> Option<Installation> {
    #[cfg(windows)]
    {
        windows::detect()
    }
    #[cfg(target_os = "macos")]
    {
        location("HOME")
            .map(|d| d.join("Applications"))
            .into_iter()
            .chain([PathBuf::from("/Applications")])
            .find_map(|dir| metadata::mac_app(&dir))
    }
    #[cfg(target_os = "linux")]
    {
        // Linux ZIPs can be extracted anywhere. Only check fixed, user-selected
        // installation locations, never PATH or the current working directory.
        location("HOME")
            .map(|d| d.join(".local/bin/birchpad"))
            .into_iter()
            .chain(
                [
                    "/usr/local/bin/birchpad",
                    "/usr/bin/birchpad",
                    "/opt/birchpad/birchpad",
                ]
                .map(PathBuf::from),
            )
            .find(|path| unix_executable(path))
            .map(|path| Installation {
                path,
                version: None,
            })
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    None
}

fn spawn(mut cmd: Command) -> Result<()> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    // A detached child still needs reaping on Unix.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

fn launch_with(
    install: Option<Installation>,
    start: impl FnOnce(&Path) -> Result<()>,
) -> Result<()> {
    let app = install.context("Birchpad installation not found")?;
    ensure!(plain_file(&app.path), "invalid Birchpad path");
    start(&app.path)
}

pub fn launch() -> Result<()> {
    launch_with(detect(), |path| {
        #[cfg(windows)]
        windows::check_updater(path)?;
        let mut command = Command::new(path);
        command.current_dir(path.parent().context("missing application directory")?);
        spawn(command)
    })
}

/// Called only after consent and final size and hash verification by the download worker.
pub fn run_setup(path: &Path) -> Result<()> {
    #[cfg(windows)]
    {
        windows::run_setup(path)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        anyhow::bail!("automatic installation requires Windows x64")
    }
}

fn open_with(page: &str, start: impl FnOnce(&str) -> Result<()>) -> Result<()> {
    // Exact strings also exclude userinfo, query, fragment, extra paths and encoded separators.
    let allowed = page
        .strip_prefix("https://github.com/SecurityTrip/")
        .and_then(|s| s.split_once('/'))
        .is_some_and(|(repo, action)| {
            let known = repo == "Birchpad"
                || (repo.starts_with("birch-")
                    && repo.len() > 6
                    && repo.len() <= 48
                    && repo
                        .bytes()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-'));
            known
                && (action == "releases"
                    || action
                        .strip_prefix("releases/tag/v")
                        .is_some_and(|tag| Version::parse(tag).is_ok()))
        });
    ensure!(allowed, "unexpected release page");
    start(page)
}

pub fn open_page(url: &str) -> Result<()> {
    open_with(url, |page| {
        let opener = match env::consts::OS {
            "windows" => location("SystemRoot")
                .context("missing Windows directory")?
                .join("explorer.exe"),
            "macos" => PathBuf::from("/usr/bin/open"),
            "linux" => PathBuf::from("/usr/bin/xdg-open"),
            _ => anyhow::bail!("unsupported platform"),
        };
        let mut command = Command::new(opener);
        command.arg(page);
        spawn(command)
    })
}
