"""Create or verify the stable Windows self-update feed. No network or publication."""
import argparse
import base64
import binascii
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import re
import stat
import sys
import tempfile
import time
import tomllib
import xml.etree.ElementTree as ET
import zipfile

from cryptography.exceptions import InvalidSignature
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey, Ed25519PublicKey

ROOT = Path(__file__).resolve().parent.parent
RELEASES = "https://github.com/SecurityTrip/birch-hub/releases"
PRODUCT = "birch-hub"
PLATFORM = "windows-x64"
MAX_ENVELOPE = 1024 * 1024
MAX_PACKAGE = 1024 * 1024 * 1024
MAX_TIME = 2**63 - 1


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def stable(version):
    require(isinstance(version, str) and len(version) < 64
            and re.fullmatch(r"(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)", version),
            "Expected a stable major.minor.patch version")
    parts = tuple(int(n) for n in version.split("."))
    require(max(parts) <= MAX_TIME, "Version outside the server's range")
    return parts


def read_bounded(path, limit):
    require(path.is_file() and not path.is_symlink(), f"Expected a regular file: {path.name}")
    with path.open("rb") as stream:
        data = stream.read(limit + 1)
    require(0 < len(data) <= limit, f"Empty or oversized file: {path.name}")
    return data


def verify_metadata(raw, version):
    text = raw.decode("utf-8-sig")
    require("<!" not in text, "Unexpected declarations in package XML")
    xml = ET.fromstring(text)
    require(xml.tag.split("}")[-1] == "package", "Invalid package XML root")
    metadata = xml.findall("{*}metadata")
    require(len(metadata) == 1, "Missing or ambiguous package metadata")
    for key, expected in {
        "id": "BirchHub", "mainExe": "birch-hub.exe", "version": version,
        "os": "win", "rid": "win-x64", "machineArchitecture": "x64",
        "channel": "windows-x64-stable",
    }.items():
        fields = metadata[0].findall("{*}" + key)
        require(len(fields) == 1 and not len(fields[0]) and fields[0].text == expected,
                f"Unexpected or duplicate {key} in package metadata")


def inspect_bundle(stream, version):
    with zipfile.ZipFile(stream) as archive:
        items = archive.infolist()
        require(len(items) <= 4096 and sum(i.file_size for i in items) <= 2 * MAX_PACKAGE,
                "Package exceeds archive limits")
        seen = set()
        for item in items:
            name = item.filename
            require(name.casefold() not in seen and "\\" not in name and ":" not in name
                    and not name.startswith("/") and ".." not in PurePosixPath(name).parts
                    and not stat.S_ISLNK(item.external_attr >> 16), "Unsafe or duplicate package entry")
            seen.add(name.casefold())
        require([i.filename for i in items if i.filename.lower().endswith(".nuspec")]
                == ["BirchHub.nuspec"], "Expected exactly one BirchHub.nuspec")
        for name in ("BirchHub.nuspec", "lib/app/sq.version"):
            require(archive.getinfo(name).file_size <= 128 * 1024, "Oversized package metadata")
            verify_metadata(archive.read(name), version)
        require(archive.getinfo("lib/app/Squirrel.exe").file_size > 0, "Missing Velopack updater")
        with archive.open("lib/app/birch-hub.exe") as exe:
            header = exe.read(64)
            require(len(header) == 64 and header.startswith(b"MZ"), "Missing Windows executable")
            offset = int.from_bytes(header[60:], "little")
            require(64 <= offset <= MAX_ENVELOPE, "Invalid PE header offset")
            exe.seek(offset)
            require(exe.read(6) == b"PE\0\0\x64\x86", "Expected a Windows x64 executable")
        require(archive.testzip() is None, "Package CRC mismatch")


def package_name(version):
    return f"{PRODUCT}-{version}-{PLATFORM}-full.nupkg"


def release(version, size, sha256, sha1):
    stable(version)
    require(type(size) is int and 0 < size <= MAX_PACKAGE, "Invalid package size")
    require(isinstance(sha256, str) and re.fullmatch("[0-9a-f]{64}", sha256)
            and isinstance(sha1, str) and re.fullmatch("[0-9a-f]{40}", sha1), "Invalid package digest")
    name = package_name(version)
    return {
        "version": version, "page": f"{RELEASES}/tag/v{version}",
        "packages": [{
            "platform": PLATFORM, "file": name, "url": f"{RELEASES}/download/v{version}/{name}",
            "size": size, "sha256": sha256, "sha1": sha1,
        }],
    }


def local_release(folder, version):
    stable(version)
    name = package_name(version)
    sums = read_bounded(folder / f"{PRODUCT}-{version}-SHA256SUMS.txt", MAX_ENVELOPE)
    entries = {}
    for line in sums.decode("ascii").splitlines():
        match = re.fullmatch(r"([0-9a-fA-F]{64}) [ *]([a-zA-Z0-9._+-]+)", line)
        require(match and match[2] not in entries, "Malformed or duplicate SHA256SUMS entry")
        entries[match[2]] = match[1].lower()
    require(name in entries, "Missing full package in SHA256SUMS")
    path = folder / name
    require(path.is_file() and not path.is_symlink() and 0 < path.stat().st_size <= MAX_PACKAGE,
            "Missing or oversized full package")
    size, sha256, sha1 = 0, hashlib.sha256(), hashlib.sha1(usedforsecurity=False)
    with path.open("rb") as stream:
        while block := stream.read(256 * 1024):
            size += len(block)
            require(size <= MAX_PACKAGE, "Oversized package")
            sha256.update(block)
            sha1.update(block)
        require(sha256.hexdigest() == entries[name], "SHA-256 does not match SHA256SUMS")
        stream.seek(0)
        inspect_bundle(stream, version)
    return release(version, size, sha256.hexdigest(), sha1.hexdigest())


def b64(raw):
    return base64.b64encode(raw).decode("ascii")


def decode(value, size):
    try:
        raw = base64.b64decode(value, validate=True)
    except (ValueError, TypeError, binascii.Error):
        raise ValueError("Invalid Base64 data") from None
    require(len(raw) == size and b64(raw) == value, "Invalid Base64 length or padding")
    return raw


def pinned_keys():
    keys = {}
    for line in os.getenv("BIRCH_HUB_TRUSTED_KEYS", "").splitlines():
        for item in line.partition("#")[0].replace(",", " ").split():
            keys[item] = Ed25519PublicKey.from_public_bytes(decode(item, 32))
    require(keys, "BIRCH_HUB_TRUSTED_KEYS must contain trusted public keys")
    return keys


def read_signers(stream, pins):
    require(not stream.isatty(), "Use a protected pipe for signing input")
    data = stream.read(257)
    require(len(data) <= 256, "Signing input too long")
    seeds = [line.strip() for line in data.decode("ascii").splitlines() if line.strip()]
    require(1 <= len(seeds) <= 2, "Expected one or two signing keys")
    result = {}
    for seed in seeds:
        key = Ed25519PrivateKey.from_private_bytes(decode(seed, 32))
        pub = b64(key.public_key().public_bytes_raw())
        require(pub in pins and pub not in result, "Untrusted or duplicate signer")
        result[pub] = key
    return result


def encode(value):
    return json.dumps(value, sort_keys=True, separators=(",", ":"), allow_nan=False).encode("utf8")


def unique(items):
    result = {}
    for key, value in items:
        require(key not in result, "Duplicate JSON field")
        result[key] = value
    return result


def sign(document, keys):
    payload = encode(document)
    data = encode({"manifest": payload.decode(), "signatures": [
        {"key": key, "signature": b64(keys[key].sign(payload))} for key in sorted(keys)
    ]})
    require(len(data) <= MAX_ENVELOPE, "Envelope too large")
    return data


def verify(data, pins, now, *, historical=False):
    require(len(data) <= MAX_ENVELOPE, "Envelope too large")
    envelope = json.loads(data.decode("utf8"), object_pairs_hook=unique)
    require(isinstance(envelope, dict) and set(envelope) == {"manifest", "signatures"}
            and isinstance(envelope["manifest"], str) and isinstance(envelope["signatures"], list),
            "Invalid signed envelope")
    payload = envelope["manifest"].encode("utf8")
    valid = False
    for sig in envelope["signatures"]:
        require(isinstance(sig, dict) and set(sig) == {"key", "signature"}
                and isinstance(sig["key"], str) and isinstance(sig["signature"], str), "Invalid signature entry")
        if key := pins.get(sig["key"]):
            try:
                key.verify(decode(sig["signature"], 64), payload)
                valid = True
            except (InvalidSignature, ValueError):
                pass
    require(valid, "No valid signature from a trusted Hub publisher")
    doc = json.loads(payload, object_pairs_hook=unique)
    require(isinstance(doc, dict) and set(doc) == {"schema", "product", "timestamp", "expires", "releases"}
            and type(doc["schema"]) is int and doc["schema"] == 1 and doc["product"] == PRODUCT,
            "Unexpected schema or product")
    timestamp, expires = doc["timestamp"], doc["expires"]
    require(type(timestamp) is int and type(expires) is int and 0 < timestamp < expires <= MAX_TIME
            and timestamp <= now and (historical or now < expires), "Invalid or expired time window")
    releases = doc["releases"]
    require(isinstance(releases, list) and len(releases) == 1, "Expected one stable release")
    entry = releases[0]
    require(isinstance(entry, dict) and isinstance(entry.get("packages"), list)
            and len(entry["packages"]) == 1 and isinstance(entry["packages"][0], dict),
            "Expected one full update package")
    package = entry["packages"][0]
    expected = release(entry.get("version"), package.get("size"), package.get("sha256"), package.get("sha1"))
    require(entry == expected, "Unexpected Hub package or source")
    return doc


def advance(document, old):
    require(document["timestamp"] > old["timestamp"], "Signing timestamp did not advance")
    current, previous = document["releases"][0], old["releases"][0]
    require(stable(current["version"]) >= stable(previous["version"]), "Version rollback")
    if current["version"] == previous["version"]:
        require(current == previous, "Package changed without a version bump")


def save_new(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    # Publish complete bytes at a new path, never replace the old signed envelope.
    temp = tempfile.NamedTemporaryFile(dir=path.parent, delete=False)
    temporary = Path(temp.name)
    try:
        with temp:
            temp.write(data)
            temp.flush()
            os.fsync(temp.fileno())
        if os.name == "nt":
            temporary.rename(path)  # Windows refuses to replace an existing target.
        else:
            os.link(temporary, path)
    finally:
        temporary.unlink(missing_ok=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)
    build, check = sub.add_parser("build"), sub.add_parser("verify")
    for command in (build, check):
        command.add_argument("--input", type=Path, required=True, help="Directory with SHA256SUMS and full nupkg")
        command.add_argument("--version", help="Stable SemVer, default from Cargo.toml")
    build.add_argument("--timestamp", type=int, required=True)
    build.add_argument("--expires", type=int, required=True)
    build.add_argument("--out", type=Path, required=True)
    floor = build.add_mutually_exclusive_group(required=True)
    floor.add_argument("--previous", type=Path)
    floor.add_argument("--initial", action="store_true")
    check.add_argument("--feed", type=Path, required=True)
    check.add_argument("--previous", type=Path)
    check.add_argument("--now", type=int, help="Override UTC clock for offline tests")
    args = parser.parse_args()
    version = args.version or tomllib.loads((ROOT / "Cargo.toml").read_text("utf8"))["package"]["version"]
    now = int(time.time()) if args.command == "build" or args.now is None else args.now
    pins = pinned_keys()
    old = (verify(read_bounded(args.previous, MAX_ENVELOPE), pins, now, historical=True)
           if args.previous else None)
    local = local_release(args.input, version)
    if args.command == "build":
        doc = dict(schema=1, product=PRODUCT, timestamp=args.timestamp, expires=args.expires, releases=[local])
        if old:
            advance(doc, old)
        data = sign(doc, read_signers(sys.stdin.buffer, pins))
        require(verify(data, pins, now) == doc, "Generated envelope mismatch")
        save_new(args.out, data)
    else:
        doc = verify(read_bounded(args.feed, MAX_ENVELOPE), pins, now)
        require(doc["releases"] == [local], "The release files do not match this feed")
        if old:
            advance(doc, old)
    print(f"Verified {PRODUCT} {version} ({PLATFORM}), signed {doc['timestamp']}, expires {doc['expires']}")


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError, KeyError, RuntimeError, zipfile.BadZipFile, ET.ParseError) as error:
        raise SystemExit(f"Hub feed failed: {error}") from None
