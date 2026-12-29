//! Both manual installs and startup updates require a verified staged file.
use std::fs::{self, File};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::{
    library::{Library, Mode, Task},
    network::Fetch,
    platform, self_update,
};
use anyhow::{Context, Result, ensure};
use tempfile::TempDir;

const MAX_PACKAGE: u64 = 1024 * 1024 * 1024;

#[derive(Default)]
pub struct Progress {
    pub bytes: AtomicU64,
    pub cancelled: AtomicBool,
}

impl Progress {
    pub fn check(&self) -> Result<()> {
        ensure!(!self.cancelled.load(Ordering::Relaxed), "cancelled");
        Ok(())
    }
}

pub struct Staged {
    pub task: Task,
    path: PathBuf,
    _temporary: TempDir,
    _guard: File,
}

fn stage_inner(
    task: Task,
    profile: &Path,
    client: &impl Fetch,
    progress: &Progress,
    current: impl Fn() -> Result<Library>,
) -> Result<Staged> {
    fs::create_dir_all(profile)?;
    let guard = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(profile.join("transfer.lock"))?;
    guard
        .try_lock()
        .context("another transfer is in progress")?;
    current()?.check_match(&task)?;
    progress.check()?;
    let package = task.download();
    ensure!(
        (1..=MAX_PACKAGE).contains(&package.size),
        "package too large"
    );
    let dir = tempfile::Builder::new().prefix("birch-hub-").tempdir()?;
    let path = dir.path().join(&package.file);
    {
        let mut output = File::create_new(&path)?;
        let mut input = client.open(&package.url)?.take(package.size + 1);
        let mut buffer = [0; 64 * 1024];
        let mut total = 0;
        loop {
            progress.check()?;
            let n = match input.read(&mut buffer) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) => return Err(e.into()),
            };
            total += n as u64;
            ensure!(total <= package.size, "response too long");
            output.write_all(&buffer[..n])?;
            progress.bytes.store(total, Ordering::Relaxed);
        }
        ensure!(total == package.size, "response too short");
        output.sync_all()?;
    }
    progress.check()?;
    package.verify(File::open(&path)?, MAX_PACKAGE)?;
    progress.check()?;
    current()?.check_match(&task)?;
    Ok(Staged {
        task,
        path,
        _temporary: dir,
        _guard: guard,
    })
}

fn eligible(profile: &Path) -> Result<Library> {
    let state = Library::load(Some(profile), Mode::Offline);
    ensure!(
        state.platform == Some(birch_feed::Platform::WindowsX64),
        "unsupported host"
    );
    Ok(state)
}

pub fn stage(task: Task, profile: &Path, mode: Mode, progress: &Progress) -> Result<Staged> {
    ensure!(mode == Mode::Normal, "transfers disabled");
    stage_inner(
        task,
        profile,
        &crate::network::Http::new(),
        progress,
        || eligible(profile),
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Applied {
    Editor,
    Restart,
}

impl Staged {
    fn apply_with(
        self,
        current: impl FnOnce() -> Result<Library>,
        run: impl FnOnce(&Task, &Path, &File) -> Result<Applied>,
    ) -> Result<Applied> {
        let mut options = File::options();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.share_mode(1); // keep the file read-only until the launcher returns
        }
        let file = options.open(&self.path)?;
        self.task.download().verify(&file, MAX_PACKAGE)?;
        current()?.check_match(&self.task)?;
        run(&self.task, &self.path, &file)
    }

    pub fn apply(self, profile: &Path, mode: Mode) -> Result<Applied> {
        ensure!(mode == Mode::Normal, "launch disabled");
        self.apply_with(
            || eligible(profile),
            |task, path, file| match task {
                Task::Install(_, _) => {
                    platform::run_setup(path)?;
                    Ok(Applied::Editor)
                }
                Task::Update(version, package) => {
                    self_update::apply(version, package, file)?;
                    Ok(Applied::Restart)
                }
            },
        )
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::library::{HUB, HUB_PAGE, PAD};
    use std::io::Cursor;

    struct Fake(&'static [u8]);
    impl Fetch for Fake {
        fn open(&self, _: &str) -> Result<Box<dyn Read>> {
            Ok(Box::new(Cursor::new(self.0)))
        }
    }

    fn sample() -> Library {
        let mut lib = Library::demo();
        lib.platform = Some(birch_feed::Platform::WindowsX64);
        let pad = lib
            .catalog
            .document
            .as_mut()
            .unwrap()
            .products
            .iter_mut()
            .find(|p| p.id == PAD)
            .unwrap();
        let installer = pad.releases[0]
            .installers
            .iter_mut()
            .find(|f| f.supports_setup(birch_feed::Platform::WindowsX64))
            .unwrap();
        installer.download.size = 3;
        installer.download.sha256 =
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into();
        lib
    }

    // Keep the original signed fixture intact. Model a future stable package after
    // feed validation, using the same three test bytes as the fixture.
    pub(crate) fn with_update() -> Library {
        let mut next = crate::library::version();
        next.patch += 1;
        with_version(next)
    }

    fn with_version(next: birch_feed::Version) -> Library {
        let mut lib = sample();
        let mut updates = crate::feeds::updates(
            tempfile::tempdir().unwrap().path(),
            include_str!("../tests/fixtures/hub.pub"),
            1_700_000_001,
            || Ok(include_bytes!("../tests/fixtures/hub.json").to_vec()),
        );
        let release = &mut updates.document.as_mut().unwrap().releases[0];
        release.page = format!("{HUB_PAGE}/tag/v{next}");
        let download = &mut release.packages[0].download;
        download.file = format!("birch-hub-{next}-windows-x64-full.nupkg");
        download.url = format!("{HUB_PAGE}/download/v{next}/{}", download.file);
        release.version = next;
        lib.managed = true;
        lib.updates = updates;
        lib
    }

    #[test]
    fn only_a_newer_stable_hub_package_from_the_expected_source_is_eligible() {
        let current = crate::library::version();
        for version in [
            birch_feed::Version::new(0, 0, 1),
            current.clone(),
            format!("{current}+build").parse().unwrap(),
            format!(
                "{}.{}.{}-beta.1",
                current.major,
                current.minor,
                current.patch + 1
            )
            .parse()
            .unwrap(),
        ] {
            assert!(with_version(version).task(HUB).is_none());
        }
        let mut lib = with_update();
        assert!(matches!(lib.task(HUB), Some(Task::Update(..))));
        let package = &mut lib.updates.document.as_mut().unwrap().releases[0].packages[0];
        package.download.url = format!("https://example.org/{}", package.download.file);
        assert!(lib.task(HUB).is_none());
        lib.updates.document.as_mut().unwrap().releases[0]
            .packages
            .clear();
        assert!(lib.task(HUB).is_none());
    }

    pub(crate) fn staged(lib: &Library, id: &str, dir: &Path) -> Staged {
        stage_inner(
            lib.task(id).unwrap(),
            dir,
            &Fake(b"abc"),
            &Progress::default(),
            || Ok(lib.clone()),
        )
        .unwrap()
    }

    #[test]
    fn a_hub_update_only_restarts_after_final_package_and_manifest_checks() {
        let dir = tempfile::tempdir().unwrap();
        let lib = with_update();
        let ready = || staged(&lib, HUB, dir.path());
        let outcome = ready()
            .apply_with(
                || Ok(lib.clone()),
                |task, path, _| {
                    assert!(task.is_update());
                    assert_eq!(fs::read(path)?, b"abc");
                    Ok(Applied::Restart)
                },
            )
            .unwrap();
        assert_eq!(outcome, Applied::Restart);
        let mut changed = lib.clone();
        changed.updates.document.as_mut().unwrap().releases[0].packages[0].sha1 = "0".repeat(40);
        assert!(
            ready()
                .apply_with(|| Ok(changed), |_, _, _| panic!("changed update"))
                .is_err()
        );
        let file = ready();
        fs::write(&file.path, b"xyz").unwrap();
        assert!(
            file.apply_with(|| Ok(lib), |_, _, _| panic!("replaced file"))
                .is_err()
        );
    }

    #[test]
    fn checked_file_requires_a_second_action_and_blocks_overlapping_jobs() {
        let dir = tempfile::tempdir().unwrap();
        let progress = Progress::default();
        let prepare = || {
            stage_inner(
                sample().task(PAD).unwrap(),
                dir.path(),
                &Fake(b"abc"),
                &progress,
                || Ok(sample()),
            )
        };
        let staged = prepare().unwrap();
        assert_eq!(progress.bytes.load(Ordering::Relaxed), 3);
        assert!(prepare().is_err());
        let path = staged.path.clone();
        let applied = staged
            .apply_with(
                || Ok(sample()),
                |_, path, _| {
                    assert_eq!(fs::read(path)?, b"abc");
                    Ok(Applied::Editor)
                },
            )
            .unwrap();
        assert_eq!(applied, Applied::Editor);
        assert!(!path.exists());
        assert!(prepare().is_ok());
    }

    #[test]
    fn bad_sizes_digest_cancellation_and_changed_selection_never_run() {
        let dir = tempfile::tempdir().unwrap();
        let progress = Progress::default();
        let prepare = |data| {
            stage_inner(
                sample().task(PAD).unwrap(),
                dir.path(),
                &Fake(data),
                &progress,
                || Ok(sample()),
            )
        };
        for data in [b"".as_slice(), b"ab", b"abd", b"abcd"] {
            assert!(prepare(data).is_err());
        }
        let staged = prepare(b"abc").unwrap();
        fs::write(&staged.path, b"bad").unwrap();
        assert!(
            staged
                .apply_with(
                    || Ok(sample()),
                    |_, _, _| panic!("invalid package executed")
                )
                .is_err()
        );
        let staged = prepare(b"abc").unwrap();
        assert!(
            staged
                .apply_with(
                    || Ok(Library::empty()),
                    |_, _, _| panic!("withdrawn package executed")
                )
                .is_err()
        );
        progress.cancelled.store(true, Ordering::Relaxed);
        assert!(prepare(b"abc").is_err());
        assert!(
            stage(
                sample().task(PAD).unwrap(),
                dir.path(),
                Mode::Demo,
                &Progress::default()
            )
            .is_err()
        );
    }
}
