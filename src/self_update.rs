//! Windows x64 updates for the BirchHub Setup package.
//! Adapted from SecurityTrip/Birchpad, crates/update/src/install/velopack_installer.rs
//! (c) 2026 The Birchpad Contributors, MIT OR Apache-2.0.
//! Uses velopack/velopack 1.3.39-g8d2844f (MIT), manager.rs and locator.rs.
//! The caller selects and authorizes a signed release, holds the download open,
//! then exits only after apply returns success.

#[cfg(all(windows, target_arch = "x86_64"))]
pub use windows::{apply, installed};

#[cfg(not(all(windows, target_arch = "x86_64")))]
pub fn installed() -> bool {
    false
}

#[cfg(not(all(windows, target_arch = "x86_64")))]
pub fn apply(
    _version: &birch_feed::Version,
    _package: &birch_feed::Package,
    _file: &std::fs::File,
) -> anyhow::Result<()> {
    anyhow::bail!("Self-update requires the Windows x64 installation")
}

#[cfg(any(test, all(windows, target_arch = "x86_64")))]
mod checked {
    use std::fs::{self, File};
    use std::io::{self, Read, Seek};
    use std::path::Path;

    use anyhow::{Context, Result, ensure};
    use birch_feed::{Package, Platform, Version};
    use tempfile::NamedTempFile;

    pub(super) const LIMIT: u64 = 1 << 30;

    pub(super) fn release(installed: &Version, version: &Version, package: &Package) -> Result<()> {
        let asset = &package.download;
        ensure!(
            version.cmp_precedence(installed).is_gt(),
            "Expected a newer version"
        );
        ensure!(
            asset.platform == Platform::WindowsX64,
            "Wrong update platform"
        );
        ensure!((1..=LIMIT).contains(&asset.size), "Invalid package size");
        ensure!(
            asset.file == format!("birch-hub-{version}-windows-x64-full.nupkg"),
            "Unexpected Hub package name"
        );
        Ok(())
    }

    pub(super) fn from_start(file: &File) -> Result<File> {
        let mut reader = file.try_clone()?;
        reader.rewind()?;
        Ok(reader)
    }

    pub(super) fn stage(file: &File, package: &Package, partial: &Path) -> Result<NamedTempFile> {
        let download = &package.download;
        ensure!((1..=LIMIT).contains(&download.size));
        let mut src = from_start(file)?.take(download.size + 1);
        let mut temp =
            NamedTempFile::new_in(partial.parent().context("Missing package directory")?)?;
        ensure!(io::copy(&mut src, &mut temp)? == download.size);
        temp.as_file_mut().rewind()?;
        download.verify(temp.as_file(), LIMIT)?;
        temp.as_file().sync_all()?;
        Ok(temp)
    }

    pub(super) fn cache(path: &Path, package: &Package) -> Result<File> {
        let metadata = fs::symlink_metadata(path)?;
        ensure!(metadata.is_file(), "Unexpected package cache entry");
        let mut options = File::options();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
            ensure!(
                metadata.file_attributes() & 0x400 == 0,
                "Unexpected reparse point"
            );
            // FILE_SHARE_READ keeps the bytes in place through the updater handoff.
            options.share_mode(1);
        }
        let locked = options.open(path)?;
        package.download.verify(&locked, LIMIT)?;
        Ok(locked)
    }
}

#[cfg(all(windows, target_arch = "x86_64"))]
mod windows {
    use std::fs::File;
    use std::path::Path;
    use std::sync::mpsc::Sender;

    use anyhow::{Context, Result, ensure};
    use birch_feed::{Package, Version};
    use velopack::locator::{VelopackLocator, VelopackLocatorConfig, create_config_from_root_dir};
    use velopack::sources::UpdateSource;
    use velopack::{
        UpdateCheck, UpdateManager, UpdateOptions, VelopackAsset, VelopackAssetFeed, bundle,
    };

    use super::checked::{self, LIMIT};

    const ID: &str = "BirchHub";
    const EXE: &str = "birch-hub.exe";

    fn identity(app: &bundle::Manifest, version: &Version) -> bool {
        app.id == ID && app.main_exe.eq_ignore_ascii_case(EXE) && app.version == *version
    }

    fn installation() -> Result<VelopackLocatorConfig> {
        let exe = std::env::current_exe()?;
        let root = exe
            .parent()
            .and_then(Path::parent)
            .context("Missing Setup root")?;
        let config = create_config_from_root_dir(root);
        ensure!(exe == config.CurrentBinaryDir.join(EXE));
        ensure!(config.UpdateExePath.is_file() && !config.IsPortable);
        ensure!(!root.join(".msi-installed").try_exists()?);
        let running = Version::parse(env!("CARGO_PKG_VERSION"))?;
        ensure!(
            identity(&config.load_manifest()?, &running),
            "Not a Hub installation"
        );
        Ok(config)
    }

    pub fn installed() -> bool {
        installation().is_ok()
    }

    fn check_bundle(path: &Path, version: &Version) -> Result<()> {
        let manifest = bundle::load_bundle_from_file(path)?.read_manifest()?;
        ensure!(
            identity(&manifest, version),
            "Unexpected bundled application"
        );
        Ok(())
    }

    struct HeldSource {
        package: Package,
        version: Version,
        file: File,
    }

    impl HeldSource {
        fn asset(&self) -> VelopackAsset {
            let download = &self.package.download;
            VelopackAsset {
                PackageId: ID.to_owned(),
                Version: self.version.to_string(),
                Type: "Full".to_owned(),
                FileName: download.file.clone(),
                Size: download.size,
                SHA256: download.sha256.clone(),
                SHA1: self.package.sha1.clone(),
                ..Default::default()
            }
        }

        fn stage(&self, asset: &VelopackAsset, path: &Path) -> Result<()> {
            let expected = self.asset();
            ensure!(
                asset.PackageId == expected.PackageId
                    && asset.Version == expected.Version
                    && asset.Type == expected.Type
                    && asset.FileName == expected.FileName
                    && asset.Size == expected.Size
                    && asset.SHA256 == expected.SHA256
                    && asset.SHA1 == expected.SHA1,
                "Unexpected Velopack request"
            );
            let temp = checked::stage(&self.file, &self.package, path)?;
            // The SDK extracts its own updater before download_updates returns.
            check_bundle(temp.path(), &self.version)?;
            temp.persist(path)?;
            Ok(())
        }
    }

    impl UpdateSource for HeldSource {
        fn get_release_feed(
            &self,
            _channel: &str,
            app: &bundle::Manifest,
            _staged_user_id: &str,
        ) -> Result<VelopackAssetFeed, velopack::Error> {
            if app.id != ID {
                return Err(velopack::Error::Other("Unexpected application".into()));
            }
            Ok(VelopackAssetFeed {
                Assets: vec![self.asset()],
            })
        }

        fn download_release_entry(
            &self,
            asset: &VelopackAsset,
            path: &Path,
            _progress: Option<Sender<i16>>,
        ) -> Result<(), velopack::Error> {
            self.stage(asset, path)
                .map_err(|_| velopack::Error::Other("Hub package verification failed".into()))
        }
    }

    pub fn apply(version: &Version, package: &Package, file: &File) -> Result<()> {
        let config = installation()?;
        let locator = VelopackLocator::new(&config)?;
        checked::release(&locator.get_manifest_version(), version, package)?;
        package.download.verify(checked::from_start(file)?, LIMIT)?;
        let source = HeldSource {
            package: package.clone(),
            version: version.clone(),
            file: file.try_clone()?,
        };
        let options = UpdateOptions {
            AllowVersionDowngrade: false,
            ExplicitChannel: None,
            MaximumDeltasBeforeFallback: -1,
        };
        let manager = UpdateManager::new(source, Some(options), Some(config))?;
        ensure!(manager.get_app_id() == ID && !manager.get_is_portable());
        checked::release(&manager.get_current_version(), version, package)?;
        let UpdateCheck::UpdateAvailable(update) = manager.check_for_updates()? else {
            anyhow::bail!("No newer Hub package available")
        };
        let asset = &update.TargetFullRelease;
        ensure!(
            !update.IsDowngrade
                && asset.PackageId == ID
                && asset.Version == version.to_string()
                && asset.FileName == package.download.file
        );
        manager.download_updates(&update, None)?;

        // Velopack 1.3.39 returns Ok without calling our source or hashing the
        // file when this exact asset already exists in the packages directory.
        let _lock = locator.try_get_exclusive_lock()?;
        let path = locator.get_packages_dir().join(&asset.FileName);
        let _held = checked::cache(&path, package)?;
        check_bundle(&path, version)?;
        manager.wait_exit_then_apply_updates(asset, true, true, Vec::<String>::new())?;
        Ok(())
    }

    #[test]
    fn package_identity_includes_id_executable_and_exact_version() {
        let version = Version::new(1, 2, 3);
        let mut manifest = bundle::Manifest {
            id: ID.into(),
            version: version.clone(),
            main_exe: EXE.into(),
            ..Default::default()
        };
        assert!(identity(&manifest, &version));
        assert!(!identity(&manifest, &Version::new(1, 2, 4)));
        manifest.id = "Birchpad".into();
        assert!(!identity(&manifest, &version));
        manifest.id = ID.into();
        manifest.main_exe = "birchpad.exe".into();
        assert!(!identity(&manifest, &version));
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::Write;

    use birch_feed::{Package, Platform, UpdateVerifier, Version};

    use super::checked::{LIMIT, cache, release, stage};

    fn fixture() -> (Version, Package) {
        let mut update =
            UpdateVerifier::new("birch-hub", include_str!("../tests/fixtures/hub.pub"))
                .unwrap()
                .verify(
                    include_bytes!("../tests/fixtures/hub.json"),
                    1_700_000_001,
                    None,
                )
                .unwrap()
                .document;
        let mut entry = update.releases.remove(0);
        (entry.version, entry.packages.remove(0))
    }

    #[test]
    fn rejects_downgrades_lateral_moves_wrong_files_and_size_over_limit() {
        let (version, mut package) = fixture();
        let installed = Version::new(0, 0, 1);
        assert!(release(&installed, &version, &package).is_ok());
        assert!(release(&version, &version, &package).is_err());
        assert!(release(&Version::new(2, 0, 0), &version, &package).is_err());
        let build = Version::parse(&format!("{version}+build")).unwrap();
        assert!(release(&build, &version, &package).is_err());
        package.download.platform = Platform::WindowsArm64;
        assert!(release(&installed, &version, &package).is_err());
        package.download.platform = Platform::WindowsX64;
        for size in [0, LIMIT + 1] {
            package.download.size = size;
            assert!(release(&installed, &version, &package).is_err());
        }
        package.download.size = LIMIT;
        assert!(release(&installed, &version, &package).is_ok());
        package.download.file = "../another-full.nupkg".into();
        assert!(release(&installed, &version, &package).is_err());
    }

    #[test]
    fn restarts_at_zero_and_checks_existing_cache_even_without_a_download() {
        let (_, package) = fixture();
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join(&package.download.file);
        let mut source = tempfile::tempfile().unwrap();
        source.write_all(b"abc").unwrap();
        let temp = stage(&source, &package, &path).unwrap();
        drop(temp.persist(&path).unwrap());
        assert_eq!(fs::read(&path).unwrap(), b"abc");
        assert!(cache(&path, &package).is_ok());
        for bad in [b"ab".as_slice(), b"abd", b"abcd"] {
            fs::write(&path, bad).unwrap();
            assert!(cache(&path, &package).is_err());
            let mut wrong = tempfile::tempfile().unwrap();
            wrong.write_all(bad).unwrap();
            assert!(stage(&wrong, &package, &path).is_err());
            assert_eq!(fs::read(&path).unwrap(), bad);
        }
    }
}
