"""Run only in an ephemeral Windows Actions runner. No production keys, feeds or releases."""
import base64
from hashlib import file_digest
import json
import os
from pathlib import Path
import platform
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.request
from xml.etree import ElementTree
import zipfile

from package import OUTPUT, ROOT, SUMS, TRIPLES, VERSION, checksums, names_for

PLATFORM = "windows-x64"
FIRST, SECOND = "0.1.0", "0.1.1"
PAD_NAME = "birchpad-0.9.7-windows-x64-setup.exe"
PAD_URL = "https://github.com/SecurityTrip/Birchpad/releases/download/v0.9.7/" + PAD_NAME
PAD_HASH = "600b9717bba5859233e1745c0a86cd3b95b94223bbd0cd18896b7c811bbe953f"
PASSED = []


def require(value, reason):
    if not value:
        raise RuntimeError(reason)


def passed(text):
    print(f"PASS: {text}", flush=True)
    PASSED.append(text)
    with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf8") as summary:
        print("- " + text, file=summary)


def sha(path, algorithm="sha256"):
    with path.open("rb") as stream:
        return file_digest(stream, algorithm).hexdigest()


def run(*args, **kw):
    subprocess.run(args, check=True, timeout=kw.pop("timeout", 120), **kw)


def wait_until(predicate, label, seconds=90):
    start = time.monotonic()
    while not predicate():
        if time.monotonic() - start > seconds:
            raise RuntimeError("Timeout waiting for " + label)
        time.sleep(0.4)


def status(exe, version, pad, *, candidate=None):
    output = subprocess.check_output([exe, "--offline", "--status"], timeout=30, text=True)
    require(f"Birch Hub {version} | Some(WindowsX64)" in output, f"unexpected status {output!r}")
    if candidate is not None:
        expected = f"Birch Hub {version} | Some(WindowsX64) | catalog Unavailable | updates Unavailable"
        require(output.partition("\n")[0] == expected, f"Unexpected candidate status {output!r}")
    require(("Birchpad: detected (0.9.7)" in output) == pad, f"unexpected editor state {output!r}")
    print(output.strip())


def installed(root, exe, app_id, version):
    binary = root / "current" / exe
    wait_until(lambda: binary.is_file() and (root / "current/sq.version").is_file(), app_id)
    manifest = ElementTree.parse(root / "current/sq.version")
    fields = {e.tag.split("}")[-1]: e.text for e in manifest.iter()}
    require((fields.get("id"), fields.get("mainExe"), fields.get("version")) ==
            (app_id, exe, version), f"unexpected manifest for {app_id}")
    require((root / "Update.exe").is_file(), "updater missing")
    return binary


def setup(path, root):
    require(not (root / "current").exists() and not (root / "Update.exe").exists(),
            "an existing installation must never be overwritten")
    print(f"Installing {path.name} {sha(path)}")
    run(path, "--silent")


def uninstall(root, exe):
    run(root / "Update.exe", "uninstall", "--silent")
    wait_until(lambda: not (root / "current" / exe).exists(), "application removal")
    wait_until(lambda: not (root / "Update.exe").exists(), "updater removal")


def sign_feed(work, key, public):
    package = work / "package.nupkg"
    name = f"birch-hub-{SECOND}-windows-x64-full.nupkg"
    base = "https://github.com/SecurityTrip/birch-hub/releases"
    now = int(time.time())
    manifest = dict(schema=1, product="birch-hub", timestamp=now - 5, expires=now + 3600,
                    releases=[dict(version=SECOND, page=f"{base}/tag/v{SECOND}", packages=[
                        dict(platform=PLATFORM, file=name, size=package.stat().st_size,
                             url=f"{base}/download/v{SECOND}/{name}",
                             sha256=sha(package), sha1=sha(package, "sha1"))])])
    payload = json.dumps(manifest, separators=(",", ":"))
    raw = work / "manifest.json"
    raw.write_bytes(payload.encode("utf8"))
    signature = subprocess.check_output(["openssl", "pkeyutl", "-sign", "-rawin",
                                         "-inkey", key, "-in", raw], timeout=15)
    require(len(signature) == 64, "unexpected Ed25519 signature")
    signed = dict(manifest=payload, signatures=[dict(key=public, signature=base64.b64encode(signature).decode())])
    (work / "feed.json").write_bytes(json.dumps(signed).encode("utf8"))


def instrument(work, public):
    # Compile only a test copy, preserving the checkout and production binary.
    # Supply local response bytes, leave production selection, verification and apply code intact.
    source = work / "app"
    for folder in ["assets", "src", "compat", "packaging"]:
        shutil.copytree(ROOT / folder, source / folder)
    for file in ["Cargo.lock", "Cargo.toml", "build.rs", "rust-toolchain.toml",
                 "LICENSE-APACHE", "LICENSE-MIT"]:
        shutil.copyfile(ROOT / file, source / file)
    main = source / "src/main.rs"
    text = main.read_text(encoding="utf8")
    marker = "    let mode = if demo {"
    require(text.count(marker) == 1, "unexpected Hub entry point")
    text = text.replace("fn main() {", """fn main() {
    let qa_restarted = std::env::var_os("VELOPACK_RESTART").is_some();""")
    text = text.replace(marker, """    if !status {
        if let Err(err) = transfer::probe(qa_restarted) {
            let _ = std::fs::write(std::path::Path::new(env!("QA_DIR")).join("error.txt"), format!("{err:#}"));
            std::process::exit(1);
        }
        return;
    }
""" + marker)
    main.write_text(text, encoding="utf8")
    with (source / "src/transfer.rs").open("a", encoding="utf8") as stream:
        stream.write('\n#[path = "../packaging/qa_driver.rs"] mod qa_driver;\npub(crate) use qa_driver::probe;\n')
    env = dict(os.environ, QA_DIR=str(work), BIRCH_HUB_TRUSTED_KEYS=public,
               CARGO_TARGET_DIR=str(ROOT / "target"))
    for version in [FIRST, SECOND]:
        if version != FIRST:
            for filename, match in [("Cargo.toml", '[package]'), ("Cargo.lock", '[[package]]')]:
                file = source / filename
                text = file.read_text(encoding="utf8")
                before = f'{match}\nname = "birch-hub"\nversion = "{FIRST}"'
                after = before.replace(FIRST, version)
                require(text.count(before) == 1, f"unexpected {filename}")
                file.write_text(text.replace(before, after), encoding="utf8")
        run("cargo", "build", "--release", "--locked", "--bin", "birch-hub",
            "--target", TRIPLES[PLATFORM], env=env, cwd=source, timeout=900)
        binary = ROOT / "target" / TRIPLES[PLATFORM] / "release/birch-hub.exe"
        destination = source / "target" / TRIPLES[PLATFORM] / "release/birch-hub.exe"
        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(binary, destination)
        tool = Path(os.environ["RUNNER_TEMP"]) / "hub-tools/vpk.exe"
        run(sys.executable, "packaging/package.py", PLATFORM, "--vpk", tool, cwd=source)
        outputs = source / "target/hub-packages/windows-x64"
        outputs.rename(work / version)
        shutil.copyfile(binary, work / version / "expected.exe")
    shutil.copyfile(work / SECOND / f"birch-hub-{SECOND}-windows-x64-full.nupkg", work / "package.nupkg")


def check_update(work, hub, editor_hash, editor, sentinel):
    key = work / "temporary-key.pem"
    run("openssl", "genpkey", "-algorithm", "Ed25519", "-out", key)
    public = base64.b64encode(subprocess.check_output(
        ["openssl", "pkey", "-in", key, "-pubout", "-outform", "DER"])[-32:]).decode()
    instrument(work, public)
    sign_feed(work, key, public)
    key.unlink()
    setup(work / FIRST / f"birch-hub-{FIRST}-windows-x64-setup.exe", hub)
    app = installed(hub, "birch-hub.exe", "BirchHub", FIRST)
    require(sha(app) == sha(work / FIRST / "expected.exe"), "installed test executable mismatch")
    status(app, FIRST, True)
    passed(f"Installed update test build {FIRST}. Full package SHA-256 {sha(work / 'package.nupkg')}")
    env = dict(os.environ, QA_DIR=str(work))
    error = work / "error.txt"
    package = work / "package.nupkg"
    with package.open("r+b") as stream:
        first = stream.read(1)
        stream.seek(0)
        stream.write(bytes([first[0] ^ 1]))
    result = subprocess.run([app, "--qa-apply"], env=env, timeout=90)
    require(result.returncode != 0 and error.is_file(), "tampered update accepted")
    reason = error.read_text(encoding="utf8")
    require("SHA-256" in reason, f"wrong rejection reason: {reason}")
    require(not (work / "requested.txt").exists() and not (work / "restarted.txt").exists(),
            "updater ran on corrupted bytes")
    error.unlink()
    with package.open("r+b") as stream:
        stream.write(first)
    passed("Rejected a modified package before handoff")
    before = subprocess.Popen([app, "--qa-apply"], env=env)
    code = before.wait(timeout=120)
    if code != 0:
        raise RuntimeError(error.read_text(encoding="utf8") if error.exists() else f"Hub failed: {code}")
    require((work / "requested.txt").read_text() == f"{FIRST} {before.pid}", "missing update handoff")
    passed("Verified signed feed, offline cache, transfer cancellation, retry and duplicate exclusion")
    wait_until(lambda: (work / "restarted.txt").is_file() or error.exists(), "Velopack restart")
    if error.exists():
        raise RuntimeError(error.read_text(encoding="utf8"))
    time.sleep(1)
    version, pid = (work / "restarted.txt").read_text().split()
    require(version == SECOND and int(pid) != before.pid, "missing new process after update")
    app = installed(hub, "birch-hub.exe", "BirchHub", SECOND)
    require(sha(app) == sha(work / SECOND / "expected.exe"), "wrong binary after restart")
    status(app, SECOND, True)
    passed(f"Velopack updated {FIRST} → {SECOND}, restarted in a new process and reopened. SHA-256 {sha(app)}")
    uninstall(hub, "birch-hub.exe")
    require(sha(editor) == editor_hash and sentinel.read_bytes() == b"preserve", "Birchpad changed")
    passed("Uninstalled updated Hub and preserved Birchpad and its profile marker")


def smoke(work, *, candidate=None):
    hub = Path(os.environ["LOCALAPPDATA"]) / "BirchHub"
    pad = hub.parent / "Birchpad"
    require(not hub.exists() and not pad.exists(), "requires a clean profile")
    original = candidate or OUTPUT / PLATFORM
    if candidate is None:
        require((original / SUMS).read_bytes() == checksums(original, names_for(PLATFORM)), "artifact hash mismatch")
    setup_file = original / f"birch-hub-{FIRST}-windows-x64-setup.exe"
    portable = original / f"birch-hub-{FIRST}-windows-x64.zip"
    with zipfile.ZipFile(portable) as archive:
        binary = archive.read(f"{portable.stem}/birch-hub.exe")
    portable_exe = work / "portable/birch-hub.exe"
    portable_exe.parent.mkdir()
    portable_exe.write_bytes(binary)
    status(portable_exe, FIRST, False, candidate=candidate)
    if candidate is not None:
        status(portable_exe, FIRST, False, candidate=candidate)
    passed(f"Clean ZIP launch {portable.name} SHA-256 {sha(portable)}")
    setup(setup_file, hub)
    app = installed(hub, "birch-hub.exe", "BirchHub", FIRST)
    require(sha(app) == sha(portable_exe), "Setup differs from ZIP")
    status(app, FIRST, False, candidate=candidate)
    status(app, FIRST, False, candidate=candidate)
    passed(f"Original Setup, clean first launch and repeat offline launch {setup_file.name} SHA-256 {sha(setup_file)}")
    pad_setup = work / PAD_NAME
    with urllib.request.urlopen(PAD_URL, timeout=90) as remote, pad_setup.open("xb") as f:
        shutil.copyfileobj(remote, f)
    require(sha(pad_setup) == PAD_HASH, "Birchpad installer digest mismatch")
    setup(pad_setup, pad)
    editor = installed(pad, "birchpad.exe", "Birchpad", "0.9.7")
    editor_hash = sha(editor)
    sentinel = pad / "hub-test-marker"
    with sentinel.open("xb") as f:
        f.write(b"preserve")
    if candidate is not None:
        settings = Path(os.environ["APPDATA"]) / "Birchpad" / "settings.toml"
        settings.parent.mkdir(parents=True, exist_ok=True)
        with settings.open("xb") as f:
            f.write(b"# Hub candidate profile marker")
    status(app, FIRST, True, candidate=candidate)
    passed("Hub detected the installed Birchpad 0.9.7")
    uninstall(hub, "birch-hub.exe")
    require(sha(editor) == editor_hash and sentinel.read_bytes() == b"preserve", "Birchpad changed")
    if candidate is not None:
        require(settings.read_bytes() == b"# Hub candidate profile marker", "Editor settings changed")
    passed("Removed original Hub without affecting Birchpad")
    if candidate is None:
        check_update(work, hub, editor_hash, editor, sentinel)


if __name__ == "__main__":
    require(sys.platform == "win32" and os.environ.get("CI") == "true"
            and os.environ.get("RUNNER_ENVIRONMENT") == "github-hosted"
            and os.environ.get("GITHUB_ACTIONS") == "true", "requires a disposable Actions runner")
    require(VERSION == FIRST, "choose the next explicit QA version before running")
    passed(f"Host: {platform.platform()} {platform.machine()}, commit {os.environ['GITHUB_SHA']}")
    with tempfile.TemporaryDirectory(dir=os.environ["RUNNER_TEMP"], prefix="hub-qa-", ignore_cleanup_errors=True) as tmp:
        smoke(Path(tmp))
