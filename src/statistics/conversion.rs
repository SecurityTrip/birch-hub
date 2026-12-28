//! A short-lived Birchpad offer is the only attribution input. Never serialize
//! the marker itself, the Hub installation ID or the time of the event.
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};

use anyhow::{Result, ensure};
use birch_feed::{Platform, Version};
use serde::{Deserialize, Serialize};
use uuid::{Uuid, Variant};

use super::{State, lock};
use crate::{library, network::Http, platform};

#[cfg(test)]
mod tests;

const LIFETIME: u64 = 7 * 86_400;
const MAX_BYTES: u64 = 1024;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Event {
    Opened,
    EditorLaunched,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Source {
    Automatic,
    Help,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Marker {
    offer_id: String,
    source: Source,
    version: Version,
    platform: Platform,
    created_at: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Conversion {
    offer_id: String,
    source: Source,
    version: Version,
    platform: Platform,
    event: Event,
}

// Derive the fixed sibling path from the validated Hub profile. Never use
// paths from the marker or fall back to another user's profile.
fn marker_path(dir: &Path) -> Option<PathBuf> {
    if !dir.is_absolute() || !dir.ends_with("BirchHub/profile") {
        return None;
    }
    let path = dir.parent()?.parent()?.join("Birch/HubOffer/v1.json");
    platform::plain_file(&path).then_some(path)
}

// Birchpad uses the same advisory lock around replacement and removal. The
// marker directory must already exist and pass reparse checks before any I/O.
fn locked_marker(dir: &Path) -> Result<Option<(File, PathBuf)>> {
    let Some(path) = marker_path(dir) else {
        return Ok(None);
    };
    let mutex = path.with_file_name("v1.lock");
    match fs::symlink_metadata(&mutex) {
        Ok(_) => ensure!(platform::plain_file(&mutex)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let mut options = File::options();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x0020_0000).share_mode(1 | 2);
    }
    let guard = options.open(&mutex)?;
    ensure!(platform::plain_file(&mutex) && guard.metadata()?.len() == 0);
    guard.lock()?;
    Ok(platform::plain_file(&path).then_some((guard, path)))
}

pub(super) fn forget(dir: &Path) -> Result<()> {
    if let Some((_guard, path)) = locked_marker(dir)? {
        fs::remove_file(path)?;
    }
    Ok(())
}

fn read(path: &Path) -> Result<Marker> {
    let mut options = File::options();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Open the final component itself, never a newly substituted link.
        options.custom_flags(0x0020_0000).share_mode(1);
    }
    let file = options.open(path)?;
    let meta = file.metadata()?;
    ensure!(meta.is_file() && meta.len() <= MAX_BYTES && platform::plain_file(path));
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= MAX_BYTES);
    let marker: Marker = serde_json::from_slice(&bytes)?;
    let id = Uuid::try_parse(&marker.offer_id)?;
    ensure!(id.get_version_num() == 4 && id.get_variant() == Variant::RFC4122);
    ensure!(id.to_string() == marker.offer_id);
    ensure!(marker.platform == Platform::WindowsX64);
    ensure!(
        marker.version.major >= 1
            && marker.version.pre.is_empty()
            && marker.version.build.is_empty()
    );
    ensure!(marker.created_at > 0);
    Ok(marker)
}

/// At most two entries. Deduplication across restarts is handled by the server.
#[derive(Default)]
pub struct Conversions(Mutex<HashMap<Event, String>>);

impl Conversions {
    pub fn report(
        &self,
        dir: &Path,
        event: Event,
        occurred: u64,
        allowed: &AtomicBool,
    ) -> Result<()> {
        self.attempt(dir, event, occurred, library::now(), allowed, |bytes| {
            Http::new().post_conversion(bytes)
        })
    }

    fn attempt(
        &self,
        dir: &Path,
        event: Event,
        occurred: u64,
        now: u64,
        allowed: &AtomicBool,
        send: impl FnOnce(&[u8]) -> Result<()>,
    ) -> Result<()> {
        if occurred == 0 || occurred > now || !allowed.load(Ordering::Acquire) {
            return Ok(());
        }
        let conversion = {
            let _guard = lock(dir)?;
            if !State::read(dir)?.enabled || !allowed.load(Ordering::Acquire) {
                return Ok(());
            }
            let Some((_marker_guard, path)) = locked_marker(dir)? else {
                return Ok(());
            };
            let marker = read(&path)?;
            // A newer offer written during the grace period cannot own this event.
            if marker.created_at > occurred {
                return Ok(());
            }
            if now - marker.created_at >= LIFETIME {
                fs::remove_file(path)?;
                return Ok(());
            }
            Conversion {
                offer_id: marker.offer_id,
                source: marker.source,
                version: marker.version,
                platform: marker.platform,
                event,
            }
        };
        let body = serde_json::to_vec(&conversion)?;
        {
            let mut sent = self.0.lock().expect("conversion state");
            if sent.get(&event) == Some(&conversion.offer_id) || !allowed.load(Ordering::Acquire) {
                return Ok(());
            }
            sent.insert(event, conversion.offer_id.clone());
        }
        // Don't hold the profile or deduplication lock while waiting for HTTP.
        if let Err(error) = send(&body) {
            let mut sent = self.0.lock().expect("conversion state");
            if sent.get(&event) == Some(&conversion.offer_id) {
                sent.remove(&event);
            }
            return Err(error);
        }
        Ok(())
    }
}
