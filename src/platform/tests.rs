use super::*;

#[test]
fn release_pages_are_exact_and_dispatched_as_one_value() {
    for page in [
        "https://github.com/SecurityTrip/Birchpad/releases/tag/v0.9.7",
        "https://github.com/SecurityTrip/birch-hub/releases",
        "https://github.com/SecurityTrip/birch-logs/releases/tag/v1.0.0",
        "https://github.com/SecurityTrip/birch-hub/releases/tag/v1.0.0-rc.1",
    ] {
        let mut opened = None;
        open_with(page, |value| {
            opened = Some(value.to_owned());
            Ok(())
        })
        .unwrap();
        assert_eq!(opened.as_deref(), Some(page));
    }
    for invalid in [
        "http://github.com/SecurityTrip/Birchpad/releases",
        "https://github.com@other.org/SecurityTrip/Birchpad/releases",
        "https://github.com/SecurityTrip/Birchpad/releases/tag/v1.2.3?x=1",
        "https://github.com/SecurityTrip/Birchpad/releases/tag/v1.2.3#link",
        "https://github.com/SecurityTrip/Birchpad/releases/tag/v1.2.3/other",
        "https://github.com/SecurityTrip/Birchpad/releases/tag/v1.2.3 & calc",
        "https://github.com/SecurityTrip/Birchpad/releases/download/v1.2.3/file.exe",
        "file:///bin/example",
        "https://github.com/SecurityTrip/not-birch/releases",
        "https://github.com/Example/birch-api/releases",
    ] {
        assert!(open_with(invalid, |_| panic!("untrusted page")).is_err());
    }
}

#[test]
fn launch_uses_the_detected_file_and_checks_again_before_starting() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().canonicalize().unwrap().join("a file");
    let app = Installation {
        path: path.clone(),
        version: None,
    };
    fs::write(&path, "test only").unwrap();
    launch_with(Some(app.clone()), |program| {
        assert_eq!(program, path);
        Ok(())
    })
    .unwrap();
    fs::remove_file(&path).unwrap();
    assert!(launch_with(Some(app), |_| panic!("missing file")).is_err());
    assert!(launch_with(None, |_| panic!("not installed")).is_err());
    assert!(!plain_file(Path::new("birchpad.exe")));
}

#[test]
fn mac_application_identity_and_versions_come_from_local_metadata() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let contents = root.join("Birchpad.app/Contents");
    let bin = contents.join("MacOS/birchpad");
    fs::create_dir_all(bin.parent().unwrap()).unwrap();
    fs::write(&bin, b"test only").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let plist = r#"<?xml version="1.0"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist><dict>
<key>CFBundleIdentifier</key><string>io.github.securitytrip.birchpad</string>
<key>CFBundleExecutable</key><string>birchpad</string>
<key>CFBundleShortVersionString</key><string>1.0.0</string>
</dict></plist>"#;
    fs::write(contents.join("Info.plist"), plist).unwrap();
    let app = metadata::mac_app(&root).unwrap();
    assert_eq!(app.path, bin);
    assert_eq!(app.version, Some(Version::new(1, 0, 0)));
    fs::write(contents.join("MacOS/sq.version"), "<package><metadata><id>Birchpad</id><mainExe>birchpad</mainExe><version>1.0.0-beta.1</version></metadata></package>").unwrap();
    assert_eq!(
        metadata::mac_app(&root)
            .unwrap()
            .version
            .unwrap()
            .to_string(),
        "1.0.0-beta.1"
    );
    fs::write(
        contents.join("Info.plist"),
        plist.replace("securitytrip", "other"),
    )
    .unwrap();
    assert!(metadata::mac_app(&root).is_none());
}

#[cfg(unix)]
#[test]
fn rejects_symlinks_and_non_executable_files() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().canonicalize().unwrap();
    let file = dir.join("birchpad");
    fs::write(&file, []).unwrap();
    assert!(!unix_executable(&file));
    let alias = dir.join("alias");
    std::os::unix::fs::symlink(&file, &alias).unwrap();
    assert!(!plain_file(&alias));
    let redirect = dir.join("redirect");
    std::os::unix::fs::symlink(&dir, &redirect).unwrap();
    assert!(!plain_file(&redirect.join("birchpad")));
}
