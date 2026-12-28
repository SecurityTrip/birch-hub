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

pub fn start(dir: &Path) -> Result<Start> {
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
    let request = dir.join("show-panel.request");
    if !claim(&owner)? {
        // create_new is atomic. Several launches before the next tray tick
        // coalesce without overwriting a pending request or passing arguments.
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
    /// Atomically consume a pending launch request.
    pub fn take_request(&self) -> bool {
        pending(&self.request).unwrap_or(false) && fs::remove_file(&self.request).is_ok()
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
            Ok(e) if e.paths.iter().any(|p| p.ends_with("show-panel.request")) => {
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
            if owner.take_request() {
                cx.update(|cx| crate::show(hub.clone(), None, cx));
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
        let Start::Primary(instance) = start(dir).unwrap() else {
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
                        start(&dir).unwrap()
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
        assert!(owners[0].take_request());
        assert!(!owners[0].take_request());
        assert!(matches!(start(&dir).unwrap(), Start::Forwarded));
        assert!(owners[0].take_request());
    }

    #[test]
    fn restart_reuses_the_lock_and_profiles_are_independent() {
        let tmp = tempfile::tempdir().unwrap();
        let a = tmp.path().join("a");
        let b = tmp.path().join("b");
        let first = primary(&a);
        let other = primary(&b);
        assert!(!first.take_request());
        assert!(matches!(start(&a).unwrap(), Start::Forwarded));
        assert!(!other.take_request());
        drop(first);

        let next = primary(&a);
        assert!(next.take_request());
        assert!(!next.take_request());
        drop(next);
        assert!(!primary(&a).take_request());
    }

    #[test]
    fn storage_errors_do_not_look_like_a_successful_launch() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("not-a-directory");
        fs::write(&path, b"unchanged").unwrap();
        assert!(start(&path).is_err());
        assert_eq!(fs::read(path).unwrap(), b"unchanged");

        let first = primary(tmp.path());
        fs::write(&first.request, b"unexpected contents").unwrap();
        assert!(start(tmp.path()).is_err());
        assert!(!first.take_request());
        assert_eq!(fs::read(&first.request).unwrap(), b"unexpected contents");
    }
}
