//! Offline-capable feeds. Each file commits the original signed bytes and its
//! rollback checkpoint together. No transport errors or URLs reach the UI.
use std::fs::{self, File};
use std::io::{ErrorKind, Read, Write};
use std::path::Path;

use anyhow::{Result, ensure};
use birch_feed::{
    Catalog, CatalogVerifier, Checkpoint, MAX_ENVELOPE_BYTES, UpdateManifest, UpdateVerifier,
    Verified,
};
use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Origin {
    Live,
    Cached,
    Unavailable,
    Disabled,
}

#[derive(Clone, Debug)]
pub struct Loaded<T> {
    pub origin: Origin,
    pub document: Option<T>,
}

impl<T> Loaded<T> {
    fn absent(origin: Origin) -> Self {
        Self {
            origin,
            document: None,
        }
    }
}

const CATALOG: &str = "catalog.cache.json";
const UPDATES: &str = "hub-updates.cache.json";

pub fn catalog(
    dir: &Path,
    keys: &str,
    now: u64,
    fetch: impl FnOnce() -> Result<Vec<u8>>,
) -> Loaded<Catalog> {
    let Ok(verifier) = CatalogVerifier::new(keys) else {
        return Loaded::absent(Origin::Disabled);
    };
    load(dir, CATALOG, fetch().ok(), |bytes, last| {
        verifier.verify(bytes, now, last)
    })
    .unwrap_or_else(|_| Loaded::absent(Origin::Unavailable))
}

pub fn updates(
    dir: &Path,
    keys: &str,
    now: u64,
    fetch: impl FnOnce() -> Result<Vec<u8>>,
) -> Loaded<UpdateManifest> {
    let Ok(verifier) = UpdateVerifier::new("birch-hub", keys) else {
        return Loaded::absent(Origin::Disabled);
    };
    load(dir, UPDATES, fetch().ok(), |bytes, last| {
        verifier.verify(bytes, now, last)
    })
    .unwrap_or_else(|_| Loaded::absent(Origin::Unavailable))
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    checkpoint: Checkpoint,
    envelope: String,
}

impl Snapshot {
    fn read(path: &Path) -> Result<Option<Self>> {
        // Only a genuinely absent file means first use. Never discard a broken
        // checkpoint and silently start again with an older remote response.
        match fs::symlink_metadata(path) {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
            Ok(meta) => ensure!(meta.is_file()),
        }
        // JSON escaping can double the size of the UTF-8 envelope.
        const LIMIT: usize = 2 * MAX_ENVELOPE_BYTES + 4096;
        let mut bytes = Vec::new();
        File::open(path)?
            .take(LIMIT as u64 + 1)
            .read_to_end(&mut bytes)?;
        ensure!(bytes.len() <= LIMIT);
        let snapshot: Self = serde_json::from_slice(&bytes)?;
        ensure!(snapshot.envelope.len() <= MAX_ENVELOPE_BYTES);
        Ok(Some(snapshot))
    }

    fn save(&self, dir: &Path, path: &Path) -> Result<()> {
        let mut temp = NamedTempFile::new_in(dir)?;
        temp.write_all(&serde_json::to_vec(self)?)?;
        temp.as_file().sync_all()?;
        temp.persist(path)?;
        #[cfg(unix)]
        File::open(dir)?.sync_all()?;
        Ok(())
    }
}

fn load<T>(
    dir: &Path,
    name: &str,
    response: Option<Vec<u8>>,
    verify: impl Fn(&[u8], Option<&Checkpoint>) -> Result<Verified<T>, birch_feed::Error>,
) -> Result<Loaded<T>> {
    // Fetching takes place outside the lock. A second process may have advanced
    // this feed during the request, so read the checkpoint only after locking.
    fs::create_dir_all(dir)?;
    let lock = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join(format!("{name}.lock")))?;
    lock.lock()?;
    let path = dir.join(name);
    let saved = Snapshot::read(&path)?;
    let previous = saved.as_ref().map(|state| &state.checkpoint);
    let mut cached = None;
    // Recheck time and current pinned keys even when offline. An expired or
    // untrusted envelope still leaves its rollback floor in force.
    if let Some(state) = &saved
        && let Ok(valid) = verify(state.envelope.as_bytes(), None)
    {
        ensure!(valid.checkpoint == state.checkpoint);
        cached = Some(valid.document);
    }
    if let Some(bytes) = response
        && let Ok(valid) = verify(&bytes, previous)
    {
        if saved
            .as_ref()
            .is_none_or(|s| s.envelope.as_bytes() != bytes.as_slice())
        {
            // Do not expose a fresh installation until its checkpoint is durable.
            Snapshot {
                checkpoint: valid.checkpoint,
                envelope: String::from_utf8(bytes)?,
            }
            .save(dir, &path)?;
        }
        return Ok(Loaded {
            origin: Origin::Live,
            document: Some(valid.document),
        });
    }

    Ok(Loaded {
        origin: if cached.is_some() {
            Origin::Cached
        } else {
            Origin::Unavailable
        },
        document: cached,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const CAT: &[u8] = include_bytes!("../tests/fixtures/catalog.json");
    const CAT_KEY: &str = include_str!("../tests/fixtures/catalog.pub");
    const CAT_NOW: u64 = 1_800_000_001;
    const HUB: &[u8] = include_bytes!("../tests/fixtures/hub.json");
    const HUB_KEY: &str = include_str!("../tests/fixtures/hub.pub");
    const HUB_NOW: u64 = 1_700_000_001;

    fn offline() -> Result<Vec<u8>> {
        anyhow::bail!("transport offline")
    }

    #[test]
    fn invalid_keys_disable_both_feeds_before_fetch_or_disk_access() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("never-created");
        for keys in ["", "  # no public key", "invalid"] {
            let cat = catalog(&path, keys, CAT_NOW, || {
                panic!("unexpected network request")
            });
            let hub = updates(&path, keys, HUB_NOW, || {
                panic!("unexpected network request")
            });
            assert_eq!(cat.origin, Origin::Disabled);
            assert_eq!(hub.origin, Origin::Disabled);
            assert!(cat.document.is_none() && hub.document.is_none());
        }
        assert!(!path.exists());
    }

    #[test]
    fn first_launch_offline_and_invalid_responses_leave_no_snapshot() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        for bytes in [Vec::new(), HUB.to_vec(), vec![b' '; MAX_ENVELOPE_BYTES + 1]] {
            let load = catalog(dir, CAT_KEY, CAT_NOW, || Ok(bytes));
            assert_eq!(load.origin, Origin::Unavailable);
            assert!(load.document.is_none());
        }
        assert_eq!(
            catalog(dir, CAT_KEY, CAT_NOW, offline).origin,
            Origin::Unavailable
        );
        assert!(!dir.join(CATALOG).exists());
    }

    #[test]
    fn distinct_caches_recheck_current_trust_and_expiry() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let cat = catalog(dir, CAT_KEY, CAT_NOW, || Ok(CAT.to_vec()));
        let hub = updates(dir, HUB_KEY, HUB_NOW, || Ok(HUB.to_vec()));
        assert_eq!(cat.origin, Origin::Live);
        assert_eq!(hub.origin, Origin::Live);
        let cat = cat.document.unwrap();
        let hub = hub.document.unwrap();
        assert_eq!(cat.product, "birch-registry");
        assert_eq!(hub.product, "birch-hub");
        assert_eq!(
            catalog(dir, CAT_KEY, cat.expires - 1, offline).origin,
            Origin::Cached
        );
        assert_eq!(
            updates(dir, HUB_KEY, hub.expires - 1, offline).origin,
            Origin::Cached
        );
        assert!(catalog(dir, HUB_KEY, CAT_NOW, offline).document.is_none());
        assert!(updates(dir, CAT_KEY, HUB_NOW, offline).document.is_none());
        assert!(
            catalog(dir, CAT_KEY, cat.timestamp - 1, offline)
                .document
                .is_none()
        );
        let expired = catalog(dir, CAT_KEY, cat.expires, || Ok(CAT.to_vec()));
        assert_eq!(expired.origin, Origin::Unavailable);
        assert!(expired.document.is_none());
        assert!(
            updates(dir, HUB_KEY, hub.expires, offline)
                .document
                .is_none()
        );
        assert!(dir.join(CATALOG).exists() && dir.join(UPDATES).exists());
    }

    #[test]
    fn corrupt_response_does_not_evict_verified_data_or_expose_transport_errors() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let mut exact = CAT.to_vec();
        exact.resize(MAX_ENVELOPE_BYTES, b' ');
        let loaded = catalog(dir, CAT_KEY, CAT_NOW, || Ok(exact.clone()));
        assert_eq!(loaded.origin, Origin::Live);
        let saved = fs::read(dir.join(CATALOG)).unwrap();
        exact.push(b' ');
        for bad in [exact, b"{}".to_vec(), HUB.to_vec()] {
            let cached = catalog(dir, CAT_KEY, CAT_NOW, || Ok(bad));
            assert_eq!(cached.origin, Origin::Cached);
            assert_eq!(cached.document.unwrap().product, "birch-registry");
            assert_eq!(fs::read(dir.join(CATALOG)).unwrap(), saved);
        }
    }

    #[test]
    fn broken_or_mismatched_checkpoint_is_not_a_first_run() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let path = dir.join(CATALOG);
        let refresh = || catalog(dir, CAT_KEY, CAT_NOW, || Ok(CAT.to_vec()));
        assert_eq!(refresh().origin, Origin::Live);
        let mut state: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        state["checkpoint"]["timestamp"] = 1.into();
        for bytes in [serde_json::to_vec(&state).unwrap(), b"{".to_vec()] {
            fs::write(&path, &bytes).unwrap();
            let result = refresh();
            assert_eq!(result.origin, Origin::Unavailable);
            assert!(result.document.is_none());
            assert_eq!(fs::read(&path).unwrap(), bytes);
        }
    }

    #[test]
    fn damaged_envelope_keeps_a_valid_rollback_floor() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let path = dir.join(CATALOG);
        let refresh = || catalog(dir, CAT_KEY, CAT_NOW, || Ok(CAT.to_vec()));
        let accepted = refresh().document.unwrap();
        let mut state: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        state["envelope"] = "corrupt".into();
        let broken = serde_json::to_vec(&state).unwrap();
        fs::write(&path, &broken).unwrap();
        assert!(catalog(dir, CAT_KEY, CAT_NOW, offline).document.is_none());
        // Model an earlier process having accepted a newer catalog.
        state["checkpoint"]["timestamp"] = (accepted.timestamp + 1).into();
        fs::write(&path, serde_json::to_vec(&state).unwrap()).unwrap();
        assert!(refresh().document.is_none());
        fs::write(&path, broken).unwrap();
        assert_eq!(refresh().origin, Origin::Live);
    }

    #[test]
    fn reads_latest_checkpoint_after_fetch_and_refuses_unusable_storage() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let second = catalog(dir, CAT_KEY, CAT_NOW, || {
            let first = catalog(dir, CAT_KEY, CAT_NOW, || Ok(CAT.to_vec()));
            assert_eq!(first.origin, Origin::Live);
            offline()
        });
        assert_eq!(second.origin, Origin::Cached);
        let invalid_dir = dir.join(CATALOG);
        let result = catalog(&invalid_dir, CAT_KEY, CAT_NOW, || Ok(CAT.to_vec()));
        assert_eq!(result.origin, Origin::Unavailable);
        assert!(result.document.is_none());
    }
}
