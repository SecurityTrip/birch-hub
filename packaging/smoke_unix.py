"""Smoke-test a staged Hub ZIP or DMG on a disposable GitHub-hosted runner."""

import argparse
import os
from pathlib import Path
import platform
import plistlib
import re
import shutil
import stat
import subprocess
import sys
import tempfile
import zipfile


def require(condition, message):
    if not condition:
        raise SystemExit(message)


def linux_zip(package, install, bundle_id):
    names = {"birch-hub", "LICENSE-MIT", "LICENSE-APACHE", bundle_id + ".desktop"}
    with zipfile.ZipFile(package) as archive:
        expected = {f"{package.stem}/{name}" for name in names}
        require(sorted(archive.namelist()) == sorted(expected), "Unexpected ZIP contents")
        for info in archive.infolist():
            mode = info.external_attr >> 16
            require(stat.S_ISREG(mode), "Expected only regular ZIP entries")
            target = install / Path(info.filename).name
            with archive.open(info) as src, target.open("xb") as dst:
                shutil.copyfileobj(src, dst)  # Reading to EOF checks the ZIP entry CRC.
            target.chmod(mode & 0o777)
    exe = install / "birch-hub"
    with exe.open("rb") as stream:
        header = stream.read(20)
    require(header[:6] == b"\x7fELF\x02\x01" and header[18:] == b"\x3e\0",
            "Expected a 64-bit x86 Linux executable")
    return exe


def macos_dmg(package, install, bundle_id, version, arch):
    subprocess.run(["hdiutil", "verify", package], check=True)
    # Keep the mount outside any recursively cleaned directory, even if detach fails.
    mount = Path(tempfile.mkdtemp(dir=os.environ["RUNNER_TEMP"], prefix="hub-mount-"))
    app = install / "Birch Hub.app"
    subprocess.run(["hdiutil", "attach", "-readonly", "-nobrowse", "-mountpoint",
                    mount, package], check=True)
    try:
        require((mount / "Applications").readlink() == Path("/Applications"),
                "Missing Applications shortcut")
        source = mount / app.name
        require(source.is_dir() and not source.is_symlink(), "Missing app bundle")
        subprocess.run(["ditto", source, app], check=True)
    finally:
        subprocess.run(["hdiutil", "detach", mount], check=True)
        if mount.exists():
            mount.rmdir()
    subprocess.run(["codesign", "--verify", "--strict", app], check=True)
    metadata = plistlib.loads((app / "Contents/Info.plist").read_bytes())
    require(metadata["CFBundleIdentifier"] == bundle_id
            and metadata["CFBundleExecutable"] == "birch-hub"
            and metadata["CFBundleVersion"] == metadata["CFBundleShortVersionString"] == version,
            "Invalid bundle identity or version")
    exe = app / "Contents/MacOS/birch-hub"
    require(subprocess.check_output(["lipo", "-archs", exe], text=True).strip() == arch,
            "Unexpected macOS architecture")
    return exe


def smoke(target, *, candidate=None):
    require(os.getenv("CI") == "true" and os.getenv("RUNNER_ENVIRONMENT") == "github-hosted",
            "Only disposable GitHub-hosted CI runners are allowed")
    from package import BUNDLE_ID, OUTPUT, PREFIX, SUMS, VERSION, checksums, names_for

    linux = target == "linux-x64"
    expected_platform = {"linux-x64": "LinuxX64", "macos-arm64": "MacosArm64",
                         "macos-x64": "MacosX64"}[target]
    folder = candidate or OUTPUT / target
    package = folder / (PREFIX + target + (".zip" if linux else ".dmg"))
    host = (platform.freedesktop_os_release()["PRETTY_NAME"] if sys.platform == "linux"
            else f"macOS {platform.mac_ver()[0]}")
    steps = []
    sha = os.environ["CANDIDATE_SHA" if candidate is not None else "GITHUB_SHA"]
    sentinel = b"# Birchpad profile sentinel\n"
    checksum, result = "—", "FAIL"
    try:
        require(sys.platform == ("linux" if linux else "darwin"), "Wrong runner OS")
        if candidate is None:
            require(checksums(folder, names_for(target)) == (folder / SUMS).read_bytes(),
                    "Staged SHA256SUMS mismatch")
        checksum = checksums(folder, [package.name])[:64].decode()
        steps.append("SHA-256")
        with tempfile.TemporaryDirectory(dir=os.environ["RUNNER_TEMP"], prefix="hub-home-") as tmp:
            home = Path(tmp).resolve()
            config, data = home / ".config", home / ".local/share"
            env = {"HOME": str(home), "CFFIXED_USER_HOME": str(home), "TMPDIR": str(home),
                   "PATH": os.defpath,
                   "XDG_CONFIG_HOME": str(config), "XDG_DATA_HOME": str(data),
                   "XDG_CACHE_HOME": str(home / ".cache")}
            profiles = ([config / "birchpad", data / "birchpad"] if linux
                        else [home / "Library/Application Support/Birchpad"])
            markers = [profiles[0] / "settings.toml", profiles[-1] / "state.toml"]
            for marker in markers:
                marker.parent.mkdir(parents=True, exist_ok=True)
                marker.write_bytes(sentinel)
            with tempfile.TemporaryDirectory(dir=home, prefix="hub-install-") as staged:
                install = Path(staged)
                if linux:
                    exe = linux_zip(package, install, BUNDLE_ID)
                    steps.append("ZIP CRC / ELF")
                else:
                    arch = "arm64" if target == "macos-arm64" else "x86_64"
                    exe = macos_dmg(package, install, BUNDLE_ID, VERSION, arch)
                    steps.append("DMG / codesign / Mach-O")
                require(exe.resolve().is_relative_to(install) and os.access(exe, os.X_OK),
                        "Missing or invalid staged executable")
                status = (rf"Birch Hub {re.escape(VERSION)} \| Some\({expected_platform}\) "
                          r"\| catalog (Disabled|Unavailable) \| updates (Disabled|Unavailable)")
                if candidate is not None:
                    status = (rf"Birch Hub {re.escape(VERSION)} \| Some\({expected_platform}\) "
                              r"\| catalog Unavailable \| updates Unavailable")
                for n in (1, 2):
                    output = subprocess.check_output([exe, "--offline", "--status"], cwd=home,
                                                     env=env, text=True, timeout=30)
                    require(re.fullmatch(status, output.partition("\n")[0]), "Unexpected status")
                    print(output.strip())
                    steps.append(f"offline #{n}")
            require(not install.exists(), "Temporary installation still present")
            require(all(m.read_bytes() == sentinel for m in markers),
                    "Birchpad profile changed")
            steps.append("removed / profile intact")
        result = "PASS"
    finally:
        with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as summary:
            print("\n| Host | Commit | Package | SHA-256 | Completed | Result |",
                  "|---|---|---|---|---|---|",
                  f"| {host} ({os.environ['RUNNER_ARCH']}) | {sha} | {package.name} | "
                  f"{checksum} | {', '.join(steps) or '—'} | {result} |",
                  "\nOffline CLI only. GUI, self-update and OS uninstall remain untested.\n",
                  sep="\n", file=summary)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("target", choices=["linux-x64", "macos-arm64", "macos-x64"])
    smoke(parser.parse_args().target)
