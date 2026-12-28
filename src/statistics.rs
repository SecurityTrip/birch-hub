//! Hub install activity is independent of catalog reads and of the editor's profile.
//! A stored UTC day is a reservation, including when delivery fails.
use std::fs::{self, File};
use std::io::{ErrorKind, Read};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Result, ensure};
use birch_feed::Platform;
use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;
use uuid::{Uuid, Variant};

use crate::{library::Mode, network::Http, platform};

mod conversion;
pub use conversion::{Conversions, Event};

const FILE: &str = "statistics.json";
pub const FIRST_DELAY: Duration = Duration::from_secs(30);
pub const POLL: Duration = Duration::from_secs(3600);

pub fn scheduled(mode: Mode) -> bool {
    !cfg!(any(test, debug_assertions)) && mode == Mode::Normal
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct State {
    enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    install_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    attempt_day: Option<u64>,
}

impl State {
    fn new(enabled: bool) -> Self {
        Self {
            enabled,
            install_id: None,
            attempt_day: None,
        }
    }

    fn read(dir: &Path) -> Result<Self> {
        let path = dir.join(FILE);
        match fs::symlink_metadata(&path) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Self::new(true)),
            Err(error) => return Err(error.into()),
            Ok(meta) => ensure!(meta.is_file() && meta.len() <= 1024),
        }
        let mut bytes = Vec::new();
        File::open(path)?.take(1025).read_to_end(&mut bytes)?;
        ensure!(bytes.len() <= 1024);
        Ok(serde_json::from_slice(&bytes)?)
    }

    fn save(&self, dir: &Path) -> Result<()> {
        let mut file = NamedTempFile::new_in(dir)?;
        serde_json::to_writer(&mut file, self)?;
        file.as_file().sync_all()?;
        file.persist(dir.join(FILE))?;
        Ok(())
    }
}

fn lock(dir: &Path) -> Result<File> {
    fs::create_dir_all(dir)?;
    let guard = File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(dir.join("statistics.lock"))?;
    guard.lock()?;
    Ok(guard)
}

pub fn enabled(dir: &Path) -> Result<bool> {
    if State::read(dir)?.enabled {
        return Ok(true);
    }
    // The editor may have started Setup again since an earlier Hub opt-out.
    let _guard = lock(dir)?;
    let enabled = State::read(dir)?.enabled;
    if !enabled {
        conversion::forget(dir)?;
    }
    Ok(enabled)
}

/// Write the opt-out and forget the previous identity and scheduler together.
/// Re-enabling is lazy: only an actual reporting attempt may create an ID.
pub fn set_enabled(dir: &Path, enabled: bool) -> Result<()> {
    let _guard = lock(dir)?;
    if enabled && State::read(dir).is_ok_and(|state| state.enabled) && dir.join(FILE).exists() {
        return Ok(());
    }
    if enabled {
        conversion::forget(dir)?;
    }
    let persisted = State::new(enabled).save(dir);
    if !enabled {
        conversion::forget(dir)?;
    }
    persisted
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Activity {
    install_id: String,
    version: &'static str,
    platform: Platform,
}

pub fn report(dir: &Path, now: u64, allowed: &AtomicBool) -> Result<()> {
    if let Some(host) = platform::host() {
        attempt(dir, now, host, allowed, |bytes| {
            Http::new().post_activity(bytes)
        })?;
    }
    Ok(())
}

fn attempt(
    dir: &Path,
    now: u64,
    host: Platform,
    allowed: &AtomicBool,
    send: impl FnOnce(&[u8]) -> Result<()>,
) -> Result<()> {
    if now == 0 || !allowed.load(Ordering::Acquire) {
        return Ok(());
    }
    let day = now / 86_400;
    let activity = {
        // Every process re-reads the preference under the same lock. Neither
        // a failed write nor a later network response can resurrect an old ID.
        let _guard = lock(dir)?;
        let mut state = State::read(dir)?;
        if !state.enabled
            || state.attempt_day.is_some_and(|last| last >= day)
            || !allowed.load(Ordering::Acquire)
        {
            return Ok(());
        }
        let id = state
            .install_id
            .as_deref()
            .and_then(|s| Uuid::try_parse(s).ok())
            .filter(|id| id.get_version_num() == 4 && id.get_variant() == Variant::RFC4122)
            .unwrap_or_else(Uuid::new_v4)
            .to_string();
        state.install_id = Some(id.clone());
        state.attempt_day = Some(day);
        state.save(dir)?;
        Activity {
            install_id: id,
            version: env!("CARGO_PKG_VERSION"),
            platform: host,
        }
    };
    let bytes = serde_json::to_vec(&activity)?;
    let current = State::read(dir)?;
    if current.enabled
        && current.install_id.as_ref() == Some(&activity.install_id)
        && current.attempt_day == Some(day)
        && allowed.load(Ordering::Acquire)
    {
        send(&bytes)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Barrier, atomic::AtomicUsize};

    const UTC_DAY: u64 = 86_400;

    #[test]
    fn one_attempt_per_utc_day_only_reports_the_current_hub() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let permit = AtomicBool::new(true);
        assert!(enabled(dir).unwrap());
        assert!(!dir.join(FILE).exists());
        let mut sent = Vec::new();
        for now in [
            0,
            UTC_DAY,
            UTC_DAY,
            UTC_DAY * 2 - 1,
            UTC_DAY * 2,
            UTC_DAY - 1,
        ] {
            attempt(dir, now, Platform::WindowsX64, &permit, |body| {
                sent.push(serde_json::from_slice::<serde_json::Value>(body)?);
                Ok(())
            })
            .unwrap();
        }
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[0], sent[1]);
        let id = sent[0]["installId"].as_str().unwrap();
        let uuid = Uuid::parse_str(id).unwrap();
        assert_eq!(uuid.get_version_num(), 4);
        assert_eq!(uuid.get_variant(), Variant::RFC4122);
        assert_eq!(
            sent[0],
            serde_json::json!({
                "installId": id, "version": env!("CARGO_PKG_VERSION"), "platform": "windows-x64"
            })
        );
    }

    #[test]
    fn failed_http_call_is_not_retried_until_a_new_day() {
        let root = tempfile::tempdir().unwrap();
        let permit = AtomicBool::new(true);
        let send = |now, ok| {
            attempt(root.path(), now, Platform::MacosArm64, &permit, |_| {
                ensure!(ok, "offline");
                Ok(())
            })
        };
        assert!(send(UTC_DAY, false).is_err());
        assert!(send(2 * UTC_DAY - 1, false).is_ok());
        assert!(send(2 * UTC_DAY, false).is_err());
    }

    #[test]
    fn disabling_clears_local_identity_and_scheduler_and_reenabling_rotates_id() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let permit = AtomicBool::new(true);
        let send = || attempt(dir, UTC_DAY, Platform::LinuxX64, &permit, |_| Ok(()));
        send().unwrap();
        let first = State::read(dir).unwrap().install_id.unwrap();
        set_enabled(dir, false).unwrap();
        assert!(!enabled(dir).unwrap());
        assert_eq!(
            fs::read_to_string(dir.join(FILE)).unwrap(),
            r#"{"enabled":false}"#
        );
        attempt(dir, UTC_DAY * 2, Platform::LinuxX64, &permit, |_| {
            panic!("disabled")
        })
        .unwrap();
        set_enabled(dir, true).unwrap();
        assert!(State::read(dir).unwrap().install_id.is_none());
        send().unwrap();
        assert_ne!(State::read(dir).unwrap().install_id.unwrap(), first);
    }

    #[test]
    fn active_opt_out_cannot_be_overwritten_by_an_inflight_report() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let permit = AtomicBool::new(true);
        attempt(dir, UTC_DAY, Platform::MacosX64, &permit, |_| {
            permit.store(false, Ordering::Release);
            set_enabled(dir, false)
        })
        .unwrap();
        assert_eq!(
            fs::read_to_string(dir.join(FILE)).unwrap(),
            r#"{"enabled":false}"#
        );
        set_enabled(dir, true).unwrap();
        attempt(dir, UTC_DAY * 2, Platform::MacosX64, &permit, |_| {
            panic!("old worker")
        })
        .unwrap();
        assert!(State::read(dir).unwrap().install_id.is_none());
    }

    #[test]
    fn denied_storage_malformed_state_and_unsupported_modes_do_not_report() {
        for mode in [Mode::Offline, Mode::Demo, Mode::Normal] {
            assert!(!scheduled(mode), "tests must not send real requests");
        }
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let permit = AtomicBool::new(true);
        let report = |dir: &Path| {
            attempt(dir, UTC_DAY, Platform::LinuxArm64, &permit, |_| {
                panic!("unpersisted report")
            })
        };
        let path = dir.join(FILE);
        fs::write(&path, "{}").unwrap();
        assert!(enabled(dir).is_err());
        assert!(report(dir).is_err());
        assert!(report(&path).is_err());
        assert!(set_enabled(&path, false).is_err());
        fs::write(&path, [0u8; 1025]).unwrap();
        assert!(report(dir).is_err());
        set_enabled(dir, false).unwrap();
        assert!(!enabled(dir).unwrap());
    }

    #[test]
    fn concurrent_launches_share_one_reserved_utc_day() {
        let root = tempfile::tempdir().unwrap();
        let count = AtomicUsize::new(0);
        let permit = AtomicBool::new(true);
        let barrier = Barrier::new(8);
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    barrier.wait();
                    attempt(
                        root.path(),
                        UTC_DAY,
                        Platform::WindowsArm64,
                        &permit,
                        |_| {
                            count.fetch_add(1, Ordering::Relaxed);
                            Ok(())
                        },
                    )
                    .unwrap();
                });
            }
        });
        assert_eq!(count.load(Ordering::Relaxed), 1);
    }
}
