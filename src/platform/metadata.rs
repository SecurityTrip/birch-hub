//! Read only metadata in known directories. The executable path is never derived from XML.
use std::fs::File;
use std::io::Read;
use std::path::Path;

use birch_feed::Version;
use roxmltree::{Document, Node, ParsingOptions};

fn text(path: &Path) -> Option<String> {
    const LIMIT: u64 = 256 * 1024;
    if !super::plain_file(path) {
        return None;
    }
    let mut xml = String::new();
    let bytes = File::open(path)
        .ok()?
        .take(LIMIT + 1)
        .read_to_string(&mut xml)
        .ok()?;
    (bytes as u64 <= LIMIT).then_some(xml)
}

fn xml(input: &str) -> Option<Document<'_>> {
    Document::parse_with_options(
        input,
        ParsingOptions {
            nodes_limit: 4096,
            ..Default::default()
        },
    )
    .ok()
}

fn single<'a, 'doc>(root: Node<'a, 'doc>, name: &str) -> Option<Node<'a, 'doc>> {
    let mut iter = root
        .children()
        .filter(|node| node.is_element() && node.tag_name().name() == name);
    let child = iter.next()?;
    iter.next().is_none().then_some(child)
}

/// Velopack stores the full version, including the pre-release string, in sq.version.
pub(super) fn velopack(path: &Path, executable: &str) -> Option<Version> {
    let raw = text(path)?;
    let doc = xml(&raw)?;
    let package = doc.root_element();
    if package.tag_name().name() != "package" {
        return None;
    }
    let meta = single(package, "metadata")?;
    if single(meta, "id")?.text()?.trim() != "Birchpad"
        || single(meta, "mainExe")?.text()?.trim() != executable
    {
        return None;
    }
    Version::parse(single(meta, "version")?.text()?.trim()).ok()
}

#[cfg(any(target_os = "macos", test))]
pub(super) fn mac_app(applications: &Path) -> Option<super::Installation> {
    let dir = applications.join("Birchpad.app/Contents");
    let path = dir.join("MacOS/birchpad");
    if !super::unix_executable(&path) {
        return None;
    }
    // Remove exactly the declaration used by Birchpad's Info.plist. DTD processing stays off.
    let raw = text(&dir.join("Info.plist"))?.replace(
        r#"<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">"#, "");
    let doc = xml(&raw)?;
    let dict = single(doc.root_element(), "dict")?;
    let field = |name: &str| {
        let mut matches = dict
            .children()
            .filter(|node| node.has_tag_name("key") && node.text() == Some(name));
        let value = matches.next()?.next_sibling_element()?;
        if matches.next().is_some() || !value.has_tag_name("string") {
            return None;
        }
        value.text()
    };
    if field("CFBundleIdentifier")? != "io.github.securitytrip.birchpad"
        || field("CFBundleExecutable")? != "birchpad"
    {
        return None;
    }
    let version = ["MacOS/sq.version", "Resources/sq.version"]
        .into_iter()
        .find_map(|name| velopack(&dir.join(name), "birchpad"))
        .or_else(|| Version::parse(field("CFBundleShortVersionString")?).ok());
    Some(super::Installation { path, version })
}
