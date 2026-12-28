"""Offline Hub self-update tests. All keys are ephemeral and all packages are local."""
from copy import deepcopy
from io import BytesIO
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import unittest
import zipfile

from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey

import update_feed as feed


def write_package(folder, version="0.1.0", *, xml_version=None, identity="BirchHub",
                  machine="x64", exe="birch-hub.exe", unsafe=False, corrupt=False):
    xml_version = xml_version or version
    xml = f"""<package><metadata><id>{identity}</id><version>{xml_version}</version>
        <channel>windows-x64-stable</channel><mainExe>{exe}</mainExe>
        <os>win</os><rid>win-x64</rid><machineArchitecture>{machine}</machineArchitecture>
        </metadata></package>"""
    stub = b"MZ" + bytes(58) + (64).to_bytes(4, "little") + b"PE\0\0\x64\x86"
    path = folder / feed.package_name(version)
    with zipfile.ZipFile(path, "w") as archive:
        archive.writestr("BirchHub.nuspec", xml)
        archive.writestr("lib/app/sq.version", xml)
        archive.writestr("lib/app/birch-hub.exe", b"incorrect" if corrupt else stub)
        archive.writestr("lib/app/Squirrel.exe", b"dummy updater")
        if unsafe:
            archive.writestr("../test.txt", b"not extracted")
    digest = hashlib.sha256(path.read_bytes()).hexdigest()
    sums = folder / f"birch-hub-{version}-SHA256SUMS.txt"
    sums.write_bytes(f"{digest}  {path.name}\n".encode())
    return path, sums


class HubFeedTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.folder = Path(temporary.name)
        self.package, self.sums = write_package(self.folder)
        self.signers = {}
        for _ in range(2):
            key = Ed25519PrivateKey.generate()
            self.signers[feed.b64(key.public_key().public_bytes_raw())] = key
        self.pins = {name: key.public_key() for name, key in self.signers.items()}
        self.first, self.second = self.signers
        self.doc = dict(schema=1, product="birch-hub", timestamp=100, expires=200,
                        releases=[feed.local_release(self.folder, "0.1.0")])

    def test_local_package_matches_exact_asset_and_digests(self):
        content = self.package.read_bytes()
        item = self.doc["releases"][0]["packages"][0]
        self.assertEqual(item["size"], len(content))
        self.assertEqual(item["sha256"], hashlib.sha256(content).hexdigest())
        self.assertEqual(item["sha1"], hashlib.sha1(content, usedforsecurity=False).hexdigest())
        self.assertEqual(item["url"], "https://github.com/SecurityTrip/birch-hub/releases/download/"
                         "v0.1.0/birch-hub-0.1.0-windows-x64-full.nupkg")
        self.assertEqual(item["platform"], "windows-x64")
        for name, kwargs in [("id", {"identity": "Birchpad"}), ("version", {"xml_version": "0.1.1"}),
                             ("architecture", {"machine": "arm64"}), ("exe", {"exe": "other.exe"}),
                             ("path", {"unsafe": True}), ("invalid PE", {"corrupt": True})]:
            with self.subTest(name=name), self.assertRaises(ValueError):
                write_package(self.folder, **kwargs)
                feed.local_release(self.folder, "0.1.0")

    def test_checksums_are_mandatory_and_unambiguous(self):
        line = self.sums.read_bytes()
        for bad in [b"", line + line, line.replace(b"0.1.0", b"0.1.1"), b"x" * 100]:
            with self.subTest(length=len(bad)), self.assertRaises(ValueError):
                self.sums.write_bytes(bad)
                feed.local_release(self.folder, "0.1.0")
        self.sums.write_bytes(line)
        with self.package.open("ab") as stream:
            stream.write(b"extra")
        with self.assertRaisesRegex(ValueError, "SHA-256"):
            feed.local_release(self.folder, "0.1.0")

    def test_limits_and_stable_versions(self):
        for invalid in ["1", "0.1", "v0.1.0", "1.02.3", "0.1.0-beta", "0.1.1+build", "0.1.0/"]:
            with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                feed.stable(invalid)
        self.assertGreater(feed.stable("0.10.0"), feed.stable("0.9.9"))
        for size in (0, True, feed.MAX_PACKAGE + 1):
            with self.assertRaises(ValueError):
                feed.release("0.1.0", size, "a" * 64, "b" * 40)
        for size in (1, feed.MAX_PACKAGE):
            feed.release("0.1.0", size, "a" * 64, "b" * 40)

    def test_signed_envelope_clock_and_rotation(self):
        signed = feed.sign(self.doc, self.signers)
        self.assertEqual(signed, feed.sign(self.doc, dict(reversed(list(self.signers.items())))))
        for name in self.pins:
            for now in (100, 199):
                self.assertEqual(feed.verify(signed, {name: self.pins[name]}, now), self.doc)
        for now in (99, 200, 201):
            with self.assertRaises(ValueError):
                feed.verify(signed, self.pins, now)
        self.assertEqual(feed.verify(signed, self.pins, 200, historical=True), self.doc)
        with self.assertRaises(ValueError):
            feed.verify(signed, {}, 100, historical=True)
        with self.assertRaises(ValueError):
            feed.verify(signed.replace(b"0.1.0", b"0.1.1"), self.pins, 100, historical=True)
        with self.assertRaises(ValueError):
            feed.verify(signed + b"{}", self.pins, 100)
        with self.assertRaises(ValueError):
            feed.verify(b'{"signatures":[],' + signed[1:], self.pins, 100)
        feed.verify(signed.ljust(feed.MAX_ENVELOPE), self.pins, 100)
        with self.assertRaises(ValueError):
            feed.verify(signed.ljust(feed.MAX_ENVELOPE + 1), self.pins, 100)

    def test_valid_signature_cannot_authorize_another_source_or_scope(self):
        changes = [("platform", "windows-arm64"), ("url", "https://example.org/fake"),
                   ("file", "setup.exe"), ("sha1", "a" * 39), ("size", 0)]
        for field, value in changes:
            doc = deepcopy(self.doc)
            doc["releases"][0]["packages"][0][field] = value
            with self.subTest(field=field), self.assertRaises(ValueError):
                feed.verify(feed.sign(doc, self.signers), self.pins, 100)
        for change in [dict(product="birchpad"), dict(releases=[]), dict(timestamp=0),
                       dict(schema=2), dict(schema=True), dict(expires=feed.MAX_TIME + 1)]:
            with self.subTest(change=change), self.assertRaises(ValueError):
                feed.verify(feed.sign(self.doc | change, self.signers), self.pins, 100)

    def test_monotonic_time_version_and_immutable_package(self):
        for timestamp in (99, 100):
            with self.assertRaises(ValueError):
                feed.advance(self.doc | dict(timestamp=timestamp), self.doc)
        renewed = self.doc | dict(timestamp=101, expires=300)
        feed.advance(renewed, self.doc)
        for version in ("0.0.9", "0.1.0"):
            changed = renewed | dict(releases=[feed.release(version, 2, "a"*64, "b"*40)])
            with self.assertRaises(ValueError):
                feed.advance(changed, self.doc)
        feed.advance(renewed | dict(releases=[feed.release("0.1.1", 2, "a"*64, "b"*40)]), self.doc)

    def test_signing_input_only_accepts_distinct_trusted_signers(self):
        old, new = [feed.b64(k.private_bytes_raw()).encode() for k in self.signers.values()]
        for invalid in (b"", b"bad", old + b"\n" + old, old + b"\n" + new + b"\n" + old, b"a"*257):
            with self.assertRaises(ValueError):
                feed.read_signers(BytesIO(invalid), self.pins)
        with self.assertRaises(ValueError):
            feed.read_signers(BytesIO(new), {self.first: self.pins[self.first]})
        keys = feed.read_signers(BytesIO(old+b"\r\n"+new+b"\r\n"), self.pins)
        self.assertEqual(list(keys), [self.first, self.second])

    def test_cli_refuses_unauthenticated_history_and_replacement(self):
        start = int(time.time()) - 5
        target = self.folder / "feed.json"
        previous = self.folder / "prior.json"
        cmd = [sys.executable, "-B", str(Path(feed.__file__).resolve()), "build",
               "--input", str(self.folder), "--version", "0.1.0", "--out", str(target),
               "--timestamp", str(start), "--expires", str(start + 3600)]
        env = dict(os.environ, BIRCH_HUB_TRUSTED_KEYS=self.first)
        seed = feed.b64(self.signers[self.first].private_bytes_raw())
        def run(*args):
            output = subprocess.run(cmd + list(args), input=seed, env=env, text=True,
                                    capture_output=True, timeout=20)
            self.assertNotIn(seed, output.stdout + output.stderr)
            return output.returncode
        self.assertNotEqual(run(), 0)
        previous.write_bytes(feed.sign(self.doc, {self.second: self.signers[self.second]}))
        self.assertNotEqual(run("--previous", str(previous)), 0)
        self.assertFalse(target.exists())
        previous.write_bytes(feed.sign(self.doc, self.signers))
        self.assertEqual(run("--previous", str(previous)), 0)
        before = target.read_bytes()
        self.assertNotEqual(run("--initial"), 0)
        self.assertEqual(target.read_bytes(), before)
        self.assertEqual(json.loads(json.loads(before)["manifest"])["timestamp"], start)


if __name__ == "__main__":
    unittest.main()
