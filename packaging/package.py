"""Build local test packages from explicit Cargo release targets (Python 3.11+)."""

import argparse
import hashlib
from pathlib import Path
import plistlib
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib
import zipfile

ROOT = Path(__file__).resolve().parent.parent
TARGET = ROOT / "target"
OUTPUT = TARGET / "hub-packages"
VERSION = tomllib.loads((ROOT / "Cargo.toml").read_text("utf-8"))["package"]["version"]
PREFIX = f"birch-hub-{VERSION}-"
SUMS = PREFIX + "SHA256SUMS.txt"
BUNDLE_ID = "io.github.securitytrip.birchhub"
TRIPLES = {
    "windows-x64": "x86_64-pc-windows-msvc",
    "linux-x64": "x86_64-unknown-linux-gnu",
    "macos-arm64": "aarch64-apple-darwin",
    "macos-x64": "x86_64-apple-darwin",
}
SUFFIXES = {
    "windows-x64": ["-setup.exe", ".zip", "-full.nupkg"],
    "linux-x64": [".zip"],
    "macos-arm64": [".dmg", ".zip"],
    "macos-x64": [".dmg", ".zip"],
}


def require(condition, message):
    if not condition:
        raise SystemExit(message)


def digest(path, algorithm="sha256"):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, algorithm).hexdigest()


def checksums(folder, names):
    lines = []
    for name in sorted(names):
        path = folder / name
        require(path.is_file() and not path.is_symlink() and path.stat().st_size,
                f"Missing, empty or unsafe package: {name}")
        lines.append(f"{digest(path)}  {name}\n")
    return "".join(lines).encode("ascii")


def licenses(folder):
    for name in ("LICENSE-MIT", "LICENSE-APACHE"):
        shutil.copyfile(ROOT / name, folder / name)


def check_zip(path, executable):
    with zipfile.ZipFile(path) as archive:
        require(archive.testzip() is None, f"Invalid ZIP checksum: {path}")
        require(archive.getinfo(executable).file_size > 0, f"Empty executable: {path}")


def package_windows(payload, work, out, name, vpk):
    expected = (ROOT / "packaging/velopack-version").read_text("ascii").strip()
    packages = tomllib.loads((ROOT / "Cargo.lock").read_text("utf-8"))["package"]
    versions = [p["version"] for p in packages if p["name"] == "velopack"]
    require(versions == [expected], "Update the vpk pin and the Rust SDK together")
    generated = work / "velopack"
    generated.mkdir()
    subprocess.run([
        vpk, "pack", "--packId", "BirchHub", "--packTitle", "Birch Hub",
        "--packAuthors", "The Birch Hub Contributors", "--packVersion", VERSION,
        "--packDir", payload, "--mainExe", "birch-hub.exe", "--runtime", "win-x64",
        "--channel", "windows-x64-stable", "--delta", "None", "--noPortable",
        "--outputDir", generated,
    ], check=True)
    for source, suffix in [("*-Setup.exe", "-setup.exe"), ("*-full.nupkg", "-full.nupkg")]:
        matches = list(generated.glob(source))
        require(len(matches) == 1, f"Expected a single Velopack output matching {source}")
        shutil.copyfile(matches[0], out / (name + suffix))
    full = out / (name + "-full.nupkg")
    with zipfile.ZipFile(full) as archive:
        require(archive.testzip() is None and
                any(n.endswith("/birch-hub.exe") for n in archive.namelist()),
                "Invalid Birch Hub full update package")


def package_desktop(binary, work, out, name, vpk):
    payload = work / name
    payload.mkdir()
    licenses(payload)
    shutil.copy2(binary, payload / binary.name)
    with binary.open("rb") as stream:
        if sys.platform == "win32":
            require(stream.read(2) == b"MZ", "Expected a Windows executable")
            stream.seek(60)
            stream.seek(int.from_bytes(stream.read(4), "little"))
            require(stream.read(6) == b"PE\0\0\x64\x86", "Expected Windows x64")
        else:
            header = stream.read(20)
            require(header[:6] == b"\x7fELF\x02\x01" and header[18:] == b"\x3e\0",
                    "Expected Linux x64")
            (payload / f"{BUNDLE_ID}.desktop").write_text(
                "[Desktop Entry]\nType=Application\nName=Birch Hub\nExec=birch-hub\n"
                f"Terminal=false\nCategories=Development;Utility;\nStartupWMClass={BUNDLE_ID}\n",
                encoding="utf-8",
            )
    archive = out / (name + ".zip")
    with zipfile.ZipFile(archive, "x", compression=zipfile.ZIP_DEFLATED) as zipped:
        for file in sorted(payload.iterdir()):
            info = zipfile.ZipInfo.from_file(file, f"{name}/{file.name}")
            info.compress_type = zipfile.ZIP_DEFLATED
            if sys.platform == "linux":
                info.create_system = 3
                info.external_attr = (0o100755 if file.name == binary.name else 0o100644) << 16
            with file.open("rb") as src, zipped.open(info, "w") as dst:
                shutil.copyfileobj(src, dst)
    check_zip(archive, f"{name}/{binary.name}")
    if sys.platform == "win32":
        package_windows(payload, work, out, name, vpk)


def package_macos(binary, work, out, name):
    arch = "arm64" if name.endswith("-arm64") else "x86_64"
    require(subprocess.check_output(["lipo", "-archs", binary], text=True).strip() == arch,
            f"Expected a single {arch} executable")
    volume = work / "volume"
    app = volume / "Birch Hub.app"
    contents = app / "Contents"
    (contents / "MacOS").mkdir(parents=True)
    (contents / "Resources").mkdir()
    licenses(contents / "Resources")
    shutil.copy2(binary, contents / "MacOS" / "birch-hub")
    (contents / "Info.plist").write_bytes(plistlib.dumps({
        "CFBundleIdentifier": BUNDLE_ID,
        "CFBundleExecutable": "birch-hub",
        "CFBundleName": "Birch Hub",
        "CFBundleDisplayName": "Birch Hub",
        "CFBundleShortVersionString": VERSION,
        "CFBundleVersion": VERSION,
        "CFBundlePackageType": "APPL",
        "CFBundleInfoDictionaryVersion": "6.0",
        "LSApplicationCategoryType": "public.app-category.developer-tools",
        "NSHighResolutionCapable": True,
    }))
    subprocess.run(["plutil", "-lint", contents / "Info.plist"], check=True)
    subprocess.run(["codesign", "--force", "--sign", "-", app], check=True)
    subprocess.run(["codesign", "--verify", "--strict", app], check=True)
    archive = out / (name + ".zip")
    subprocess.run(["ditto", "-c", "-k", "--keepParent", app, archive], check=True)
    check_zip(archive, "Birch Hub.app/Contents/MacOS/birch-hub")
    (volume / "Applications").symlink_to("/Applications")
    image = out / (name + ".dmg")
    subprocess.run(["hdiutil", "create", "-volname", "Birch Hub", "-srcfolder", volume,
                    "-fs", "HFS+", "-format", "UDZO", image], check=True)
    subprocess.run(["hdiutil", "verify", image], check=True)


def names_for(platform):
    return [PREFIX + platform + suffix for suffix in SUFFIXES[platform]]


def build(platform, work, vpk):
    destination = OUTPUT / platform
    require(not destination.exists(), f"Output already exists: {destination}")
    host = {"win32": "windows", "darwin": "macos", "linux": "linux"}.get(sys.platform)
    require(host == platform.split("-")[0], f"Run this step on {platform}")
    executable = "birch-hub.exe" if host == "windows" else "birch-hub"
    binary = TARGET / TRIPLES[platform] / "release" / executable
    require(binary.is_file(), f"Build with --target {TRIPLES[platform]} first")
    out = work / "out"
    out.mkdir()
    if host == "macos":
        package_macos(binary, work, out, PREFIX + platform)
    else:
        package_desktop(binary, work, out, PREFIX + platform, vpk)
    (out / SUMS).write_bytes(checksums(out, names_for(platform)))
    out.rename(destination)
    print(destination)


def collect(work):
    groups = {"combined": [], "macos-qa": []}
    for group in groups:
        require(not (OUTPUT / group).exists(), f"Output already exists: {group}")
        (work / group).mkdir()
    for platform in TRIPLES:
        source = OUTPUT / platform
        names = names_for(platform)
        require((source / SUMS).read_bytes() == checksums(source, names),
                f"Checksum mismatch for {platform}")
        for name in names:
            # Registry currently rejects macOS ZIPs even as ancillary release assets.
            qa = platform.startswith("macos-") and name.endswith(".zip")
            group = "macos-qa" if qa else "combined"
            groups[group].append(name)
            shutil.copyfile(source / name, work / group / name)
    for group, names in groups.items():
        folder = work / group
        (folder / SUMS).write_bytes(checksums(folder, names))
        folder.rename(OUTPUT / group)
        print(OUTPUT / group)
    update = OUTPUT / "combined" / (PREFIX + "windows-x64-full.nupkg")
    print(f"{update.name}: size={update.stat().st_size} sha1={digest(update, 'sha1')}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=[*TRIPLES, "collect"])
    parser.add_argument("--vpk", default="vpk", help="Windows path to the pinned vpk CLI")
    args = parser.parse_args()
    require(re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", VERSION), "Only stable versions are supported")
    OUTPUT.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=OUTPUT) as temp:
        if args.action == "collect":
            collect(Path(temp))
        else:
            build(args.action, Path(temp), args.vpk)


if __name__ == "__main__":
    main()
