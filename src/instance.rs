//! One tray process per Hub profile. The only IPC message means "show the panel".
//! Keep the lock file in place. Windows releases its lock even after a crash.
use std::fs::{self, File, TryLockError};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

pub enum Start {
    Primary(Instance),
    Forwarded,
}

pub struct Instance {
    _owner: File,
    request: PathBuf,
}

fn claim(owner: &File) -> Result<bool> {
    match owner.try_lock() {
        Ok(()) => Ok(true),
        Err(TryLockError::WouldBlock) => Ok(false),
        Err(TryLockError::Error(error)) => Err(error).context("Cannot lock the Hub profile"),
    }
}

fn pending(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_file() && m.len() == 0 => Ok(true),
        Ok(_) => anyhow::bail!("Unexpected Hub request file"),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

const DEFAULT_REQUEST: &str = "show-panel.request";
const EXPLICIT_REQUEST: &str = "show-panel-explicit.request";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Launch {
    Regular,
    Explicit,
    Startup,
}

pub fn start(dir: &Path, launch: Launch) -> Result<Start> {
    fs::create_dir_all(dir)?;
    let mut options = File::options();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Allow other launches to open the same file, but never replace it.
        options.share_mode(0x1 | 0x2); // FILE_SHARE_READ | FILE_SHARE_WRITE
    }
    let owner = options.open(dir.join("instance.lock"))?;
    let request = dir.join(DEFAULT_REQUEST);
    if !claim(&owner)? {
        // Windows may run the login entry after the user has already opened Hub.
        if launch == Launch::Startup {
            return Ok(Start::Forwarded);
        }
        // create_new is atomic. Several launches before the next tray tick
        // coalesce without overwriting a pending request or passing arguments.
        let request = if launch == Launch::Explicit {
            dir.join(EXPLICIT_REQUEST)
        } else {
            request.clone()
        };
        match File::create_new(&request) {
            Ok(_) => {}
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                // The owner may already have consumed it between the two calls.
                pending(&request)?;
            }
            Err(e) => return Err(e).context("Cannot signal the running Hub"),
        }
        // The first process may have quit while we were posting the request.
        if !claim(&owner)? {
            return Ok(Start::Forwarded);
        }
    }

    // A request can arrive before the first window exists. Do not clear it
    // here or on drop, since the next owner can still satisfy it.
    Ok(Start::Primary(Instance {
        _owner: owner,
        request,
    }))
}

impl Instance {
    /// Coalesce launches, preserving an explicit --show but never treating
    /// a plain second launch or an offline process as a statistics event.
    fn take_request(&self) -> Option<bool> {
        let take = |path: &Path| pending(path).unwrap_or(false) && fs::remove_file(path).is_ok();
        let explicit = take(&self.request.with_file_name(EXPLICIT_REQUEST));
        (take(&self.request) || explicit).then_some(explicit)
    }
}

/// A directory event wakes the UI only when another launch posts a request.
/// If the volume cannot be watched, fall back to checking just the marker.
pub fn listen(owner: Instance, hub: gpui_kit::Entity<crate::ui::Hub>, cx: &mut gpui_kit::App) {
    use notify::Watcher;
    use std::time::Duration;

    let (tx, rx) = async_channel::bounded(1);
    let watch =
        notify::recommended_watcher(move |event: notify::Result<notify::Event>| match event {
            Ok(e)
                if e.paths
                    .iter()
                    .any(|p| p.ends_with(DEFAULT_REQUEST) || p.ends_with(EXPLICIT_REQUEST)) =>
            {
                let _ = tx.try_send(());
            }
            Err(_) => {
                tx.close();
            }
            _ => {}
        })
        .and_then(|mut watcher| {
            watcher.watch(
                owner.request.parent().expect("profile directory"),
                notify::RecursiveMode::NonRecursive,
            )?;
            Ok(watcher)
        })
        .ok();

    cx.spawn(async move |cx| {
        let mut watch = watch;
        loop {
            if let Some(explicit) = owner.take_request() {
                cx.update(|cx| crate::show(hub.clone(), None, explicit, cx));
            }
            if watch.is_some() {
                if rx.recv().await.is_err() {
                    watch = None;
                }
            } else {
                cx.background_executor().timer(Duration::from_secs(1)).await;
            }
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Barrier;
    use std::thread;

    fn primary(dir: &Path) -> Instance {
        let Start::Primary(instance) = start(dir, Launch::Regular).unwrap() else {
            panic!("expected ownership");
        };
        instance
    }

    #[test]
    fn simultaneous_launches_elect_one_owner_and_coalesce_requests() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("profile");
        let barrier = Barrier::new(8);
        let results = thread::scope(|scope| {
            let handles: Vec<_> = (0..8)
                .map(|_| {
                    scope.spawn(|| {
                        barrier.wait();
                        start(&dir, Launch::Regular).unwrap()
                    })
                })
                .collect();
            // Keep every returned handle alive until all launches have finished.
            handles
                .into_iter()
                .map(|h| h.join().unwrap())
                .collect::<Vec<_>>()
        });
        let owners: Vec<_> = results
            .iter()
            .filter_map(|result| match result {
                Start::Primary(instance) => Some(instance),
                Start::Forwarded => None,
            })
            .collect();
        assert_eq!(owners.len(), 1);
        assert_eq!(owners[0].take_request(), Some(false));
        assert_eq!(owners[0].take_request(), None);
        assert!(matches!(
            start(&dir, Launch::Regular).unwrap(),
            Start::Forwarded
        ));
        assert_eq!(owners[0].take_request(), Some(false));
    }

    #[test]
    fn explicit_and_implicit_requests_coalesce_without_leaking_into_later_launches() {
        let tmp = tempfile::tempdir().unwrap();
        let owner = primary(tmp.path());
        assert!(matches!(
            start(tmp.path(), Launch::Explicit).unwrap(),
            Start::Forwarded
        ));
        assert!(matches!(
            start(tmp.path(), Launch::Regular).unwrap(),
            Start::Forwarded
        ));
        assert_eq!(owner.take_request(), Some(true));
        assert_eq!(owner.take_request(), None);
        assert!(matches!(
            start(tmp.path(), Launch::Regular).unwrap(),
            Start::Forwarded
        ));
        assert_eq!(owner.take_request(), Some(false));
    }

    #[test]
    fn a_login_launch_never_requests_a_panel_or_consumes_an_explicit_request() {
        let tmp = tempfile::tempdir().unwrap();
        let login = || start(tmp.path(), Launch::Startup).unwrap();
        let Start::Primary(owner) = login() else {
            panic!("expected primary")
        };
        assert!(matches!(login(), Start::Forwarded));
        assert_eq!(owner.take_request(), None);
        assert!(matches!(
            start(tmp.path(), Launch::Explicit).unwrap(),
            Start::Forwarded
        ));
        assert!(matches!(login(), Start::Forwarded));
        assert_eq!(owner.take_request(), Some(true));
        assert_eq!(owner.take_request(), None);
    }

    #[test]
    fn restart_reuses_the_lock_and_profiles_are_independent() {
        let tmp = tempfile::tempdir().unwrap();
        let a = tmp.path().join("a");
        let b = tmp.path().join("b");
        let first = primary(&a);
        let other = primary(&b);
        assert_eq!(first.take_request(), None);
        assert!(matches!(
            start(&a, Launch::Regular).unwrap(),
            Start::Forwarded
        ));
        assert_eq!(other.take_request(), None);
        drop(first);

        let next = primary(&a);
        assert_eq!(next.take_request(), Some(false));
        assert_eq!(next.take_request(), None);
        drop(next);
        assert_eq!(primary(&a).take_request(), None);
    }

    #[test]
    fn storage_errors_do_not_look_like_a_successful_launch() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("not-a-directory");
        fs::write(&path, b"unchanged").unwrap();
        assert!(start(&path, Launch::Regular).is_err());
        assert_eq!(fs::read(path).unwrap(), b"unchanged");

        let first = primary(tmp.path());
        fs::write(&first.request, b"unexpected contents").unwrap();
        assert!(start(tmp.path(), Launch::Regular).is_err());
        assert_eq!(first.take_request(), None);
        assert_eq!(fs::read(&first.request).unwrap(), b"unexpected contents");
    }
}
