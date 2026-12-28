//! Local installation state and independent, verified public metadata.
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, ensure};
use birch_feed::{
    Catalog, Channel, Download, Installer, Package, Platform, Release, UpdateManifest, Version,
};

use crate::{
    feeds::{self, Loaded, Origin},
    network,
    platform::{self, Installation},
    self_update,
};

pub const HUB: &str = "birch-hub";
pub const PAD: &str = "birchpad";
pub const PAD_PAGE: &str = "https://github.com/SecurityTrip/Birchpad/releases";
pub const HUB_PAGE: &str = "https://github.com/SecurityTrip/birch-hub/releases";

const CATALOG_KEYS: &str = match option_env!("BIRCH_REGISTRY_TRUSTED_KEYS") {
    Some(keys) => keys,
    None => "",
};
const UPDATE_KEYS: &str = match option_env!("BIRCH_HUB_TRUSTED_KEYS") {
    Some(keys) => keys,
    None => "",
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Offline,
    Demo,
}

#[derive(Clone)]
pub struct Library {
    pub catalog: Loaded<Catalog>,
    pub updates: Loaded<UpdateManifest>,
    pub editor: Option<Installation>,
    pub managed: bool,
    pub platform: Option<Platform>,
}

#[derive(Clone, Debug)]
pub enum Task {
    Install(Version, Installer),
    Update(Version, Package),
}

impl Task {
    pub fn download(&self) -> &Download {
        match self {
            Self::Install(_, i) => &i.download,
            Self::Update(_, p) => &p.download,
        }
    }
    pub fn version(&self) -> &Version {
        match self {
            Self::Install(v, _) | Self::Update(v, _) => v,
        }
    }
    pub fn is_update(&self) -> bool {
        matches!(self, Self::Update(..))
    }
    pub fn id(&self) -> &'static str {
        if self.is_update() { HUB } else { PAD }
    }
    pub fn validate_source(&self) -> Result<()> {
        let version = self.version();
        let (repo, file) = match self {
            Self::Install(_, i) => {
                ensure!(
                    i.supports_setup(Platform::WindowsX64),
                    "not a Windows x64 setup"
                );
                (
                    "Birchpad",
                    format!("birchpad-{version}-windows-x64-setup.exe"),
                )
            }
            Self::Update(_, _) => (
                "birch-hub",
                format!("birch-hub-{version}-windows-x64-full.nupkg"),
            ),
        };
        let download = self.download();
        ensure!(
            download.platform == Platform::WindowsX64
                && download.file == file
                && download.url
                    == format!(
                        "https://github.com/SecurityTrip/{repo}/releases/download/v{version}/{file}"
                    )
                && version.pre.is_empty(),
            "unexpected installer identity"
        );
        download.allowed_url(&["github.com"])?;
        Ok(())
    }
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}
pub fn version() -> Version {
    Version::parse(env!("CARGO_PKG_VERSION")).expect("Cargo version")
}

fn absent<T>(origin: Origin) -> Loaded<T> {
    Loaded {
        origin,
        document: None,
    }
}

fn load_with_fallback<T>(
    mode: Mode,
    main: &str,
    github: Option<&str>,
    repo: &str,
    mut read: impl FnMut(&str) -> Loaded<T>,
) -> Loaded<T> {
    let first = read(main);
    if mode == Mode::Normal
        && matches!(first.origin, Origin::Cached | Origin::Unavailable)
        && let Some(url) = github
        && url.starts_with(&format!(
            "https://github.com/SecurityTrip/{repo}/releases/download/"
        ))
    {
        return read(url);
    }
    first
}

impl Library {
    pub fn empty() -> Self {
        Self {
            catalog: absent(Origin::Disabled),
            updates: absent(Origin::Disabled),
            editor: None,
            managed: false,
            platform: platform::host(),
        }
    }

    pub fn load(dir: Option<&Path>, mode: Mode) -> Self {
        if mode == Mode::Demo {
            #[cfg(any(test, debug_assertions))]
            return Self::demo();
            #[cfg(not(any(test, debug_assertions)))]
            return Self::empty();
        }
        let mut state = Self {
            editor: platform::detect(),
            managed: self_update::installed(),
            ..Self::empty()
        };
        let Some(dir) = dir else { return state };
        let get = |url: &str| {
            ensure!(mode == Mode::Normal, "offline");
            network::envelope(url)
        };
        state.catalog = load_with_fallback(
            mode,
            network::CATALOG_URL,
            option_env!("BIRCH_REGISTRY_FALLBACK"),
            "birch-registry",
            |url| feeds::catalog(dir, CATALOG_KEYS, now(), || get(url)),
        );
        state.updates = load_with_fallback(
            mode,
            network::UPDATE_URL,
            option_env!("BIRCH_HUB_FALLBACK"),
            HUB,
            |url| feeds::updates(dir, UPDATE_KEYS, now(), || get(url)),
        );
        state
    }

    #[cfg(any(test, debug_assertions))]
    pub fn demo() -> Self {
        let verifier =
            birch_feed::CatalogVerifier::new(include_str!("../tests/fixtures/catalog.pub"))
                .expect("demo public key");
        let verified = verifier
            .verify(
                include_bytes!("../tests/fixtures/catalog.json"),
                1_800_000_001,
                None,
            )
            .expect("signed demonstration catalog");
        Self {
            catalog: Loaded {
                origin: Origin::Cached,
                document: Some(verified.document),
            },
            ..Self::empty()
        }
    }

    pub fn latest(&self, id: &str) -> Option<&Release> {
        self.catalog
            .document
            .as_ref()?
            .product(id)?
            .releases
            .iter()
            .filter(|r| r.channel == Channel::Stable)
            .max_by(|a, b| a.version.cmp_precedence(&b.version))
    }

    pub fn compatible(&self, platform: Platform) -> bool {
        self.platform == Some(platform)
            || (platform == Platform::Macos
                && matches!(
                    self.platform,
                    Some(Platform::MacosArm64 | Platform::MacosX64)
                ))
    }

    pub fn task(&self, id: &str) -> Option<Task> {
        if self.platform != Some(Platform::WindowsX64) {
            return None;
        }
        let task = match id {
            PAD if self.editor.is_none() => {
                let r = self.latest(PAD)?;
                let setup = r
                    .installers
                    .iter()
                    .find(|i| i.supports_setup(Platform::WindowsX64))?;
                Task::Install(r.version.clone(), setup.clone())
            }
            HUB if self.managed => {
                let r = self
                    .updates
                    .document
                    .as_ref()?
                    .newer(&version(), Channel::Stable)?;
                Task::Update(r.version.clone(), r.package(Platform::WindowsX64)?.clone())
            }
            _ => return None,
        };
        task.validate_source().ok()?;
        Some(task)
    }

    pub fn check_match(&self, requested: &Task) -> Result<()> {
        let approved = self
            .task(requested.id())
            .context("package no longer eligible")?;
        let a = approved.download();
        let b = requested.download();
        ensure!(
            approved.version() == requested.version()
                && a.sha256 == b.sha256
                && a.size == b.size
                && a.url == b.url
                && a.file == b.file,
            "changed package"
        );
        if let (Task::Update(_, a), Task::Update(_, b)) = (&approved, requested) {
            ensure!(a.sha1 == b.sha1, "changed package");
        }
        requested.validate_source()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn two_products_eight_files_and_one_eligible_setup() {
        let mut lib = Library::load(None, Mode::Demo);
        assert_eq!(lib.catalog.document.as_ref().unwrap().products.len(), 2);
        assert_eq!(lib.latest(PAD).unwrap().installers.len(), 8);
        assert!(lib.latest(HUB).is_none());
        lib.platform = Some(Platform::WindowsX64);
        let task = lib.task(PAD).unwrap();
        lib.check_match(&task).unwrap();
        lib.platform = Some(Platform::WindowsArm64);
        assert!(lib.task(PAD).is_none());
        lib.platform = Some(Platform::MacosArm64);
        assert!(lib.compatible(Platform::Macos));
        lib.platform = Some(Platform::WindowsX64);
        lib.editor = Some(Installation {
            path: "example".into(),
            version: None,
        });
        assert!(lib.task(PAD).is_none());
    }
    #[test]
    fn cached_release_must_still_match_the_user_selection() {
        let mut lib = Library::demo();
        lib.platform = Some(Platform::WindowsX64);
        let task = lib.task(PAD).unwrap();
        lib.catalog.document.as_mut().unwrap().products.clear();
        assert!(lib.check_match(&task).is_err());
    }
    #[test]
    fn fallback_requires_online_mode_and_a_release_in_the_right_repo() {
        let mut calls = 0;
        for (mode, url) in [
            (
                Mode::Offline,
                "https://github.com/SecurityTrip/birch-hub/releases/download/test",
            ),
            (Mode::Normal, "https://example.org/"),
        ] {
            let _ = load_with_fallback(mode, network::UPDATE_URL, Some(url), HUB, |_| {
                calls += 1;
                absent::<UpdateManifest>(Origin::Unavailable)
            });
        }
        assert_eq!(calls, 2);
    }
}
