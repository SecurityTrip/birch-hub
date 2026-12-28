//! Included only in the disposable Windows runner build, after Velopack startup.
use std::cell::Cell;
use std::env;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, atomic::Ordering};

use anyhow::{Context, Result, ensure};

use super::{Applied, Progress, eligible, stage_inner};
use crate::{
    feeds::{self, Origin},
    library::{self, HUB, Library, Mode},
    network::Fetch,
    self_update,
};

const PACKAGE_URL: &str = "https://github.com/SecurityTrip/birch-hub/releases/download/v0.1.1/birch-hub-0.1.1-windows-x64-full.nupkg";

struct LocalPackage<'a> {
    path: &'a Path,
    opens: Cell<usize>,
    cancel: Option<Arc<Progress>>,
}

impl Fetch for LocalPackage<'_> {
    fn open(&self, url: &str) -> Result<Box<dyn Read>> {
        ensure!(url == PACKAGE_URL, "unexpected QA package URL");
        self.opens.set(self.opens.get() + 1);
        let file = File::open(self.path)?;
        match &self.cancel {
            Some(progress) => Ok(Box::new(CancelAfterRead(file, Arc::clone(progress)))),
            None => Ok(Box::new(file)),
        }
    }
}

struct CancelAfterRead(File, Arc<Progress>);

impl Read for CancelAfterRead {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let n = self.0.read(bytes)?;
        if n > 0 {
            self.1.cancelled.store(true, Ordering::Relaxed);
        }
        Ok(n)
    }
}

pub(crate) fn probe(restarted: bool) -> Result<()> {
    ensure!(
        env::var_os("CI").as_deref() == Some(OsStr::new("true"))
            && env::var_os("RUNNER_ENVIRONMENT").as_deref() == Some(OsStr::new("github-hosted")),
        "QA requires a GitHub-hosted Actions runner"
    );
    let mut args = env::args_os().skip(1);
    if !restarted
        && (args.next().as_deref() != Some(OsStr::new("--qa-apply")) || args.next().is_some())
    {
        // A Setup auto-start must never initiate an update.
        return Ok(());
    }

    let dir = PathBuf::from(
        env::var_os("QA_DIR")
            .or_else(|| option_env!("QA_DIR").map(Into::into))
            .context("QA_DIR missing")?,
    );
    ensure!(dir.is_absolute() && dir.is_dir(), "invalid QA directory");
    ensure!(
        self_update::installed(),
        "expected an installed BirchHub Setup"
    );
    let version = library::version().to_string();
    let marker = format!("{version} {}", std::process::id());
    if restarted {
        ensure!(version == "0.1.1", "wrong version after restart");
        fs::write(dir.join("restarted.txt"), marker)?;
        return Ok(());
    }

    ensure!(version == "0.1.0", "wrong starting version");
    let profile = dir.join("profile");
    let feed = feeds::updates(
        &profile,
        env!("BIRCH_HUB_TRUSTED_KEYS"),
        library::now(),
        || Ok(fs::read(dir.join("feed.json"))?),
    );
    ensure!(feed.origin == Origin::Live, "signed QA manifest rejected");
    let state = Library::load(Some(&profile), Mode::Offline);
    ensure!(
        state.updates.origin == Origin::Cached,
        "offline recheck failed"
    );
    let task = state.task(HUB).context("no eligible Hub update")?;
    ensure!(task.is_update() && task.version().to_string() == "0.1.1");
    let current = || eligible(&profile);
    let file = dir.join("package.nupkg");
    let cancelled = Arc::new(Progress::default());
    let mut local = LocalPackage {
        path: &file,
        opens: Cell::new(0),
        cancel: Some(Arc::clone(&cancelled)),
    };
    let failure = stage_inner(task.clone(), &profile, &local, &cancelled, current)
        .err()
        .context("cancelled transfer unexpectedly completed")?;
    ensure!(
        failure.to_string() == "cancelled" && cancelled.bytes.load(Ordering::Relaxed) > 0,
        "transfer did not stop after the first read"
    );

    local.cancel = None;
    let progress = Progress::default();
    let staged = stage_inner(task.clone(), &profile, &local, &progress, current)?;
    ensure!(progress.bytes.load(Ordering::Relaxed) == task.download().size);
    let overlap = stage_inner(task, &profile, &local, &Progress::default(), current)
        .err()
        .context("overlapping transfer unexpectedly completed")?;
    ensure!(
        overlap.to_string() == "another transfer is in progress" && local.opens.get() == 2,
        "second download was not blocked by the transfer lock"
    );
    ensure!(staged.apply(&profile, Mode::Normal)? == Applied::Restart);
    fs::write(dir.join("requested.txt"), marker)?;
    Ok(())
}
