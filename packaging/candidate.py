"""Smoke-test the exact, pinned candidate without invoking the Hub build or update driver."""
import argparse
import os
import platform
from pathlib import Path
import sys
import tempfile

from package import OUTPUT, SUMS, TRIPLES, VERSION, checksums, digest, names_for, require

# SHA-256 of the original birch-hub-0.1.0-SHA256SUMS.txt in the reviewed combined artifact.
SUMS_SHA256 = "363db5de948296364ea0809c8fb01f1cda1acd2a6afa73ccc1115cbdd031ef75"


def verified_files(folder):
    names = [name for target in TRIPLES for name in names_for(target)
             if not (target.startswith("macos-") and name.endswith(".zip"))]
    require(VERSION == "0.1.0" and len(names) == 6, "Unexpected candidate layout")
    require(not folder.is_symlink() and {item.name for item in folder.iterdir()} == {*names, SUMS},
            "Candidate files are missing or unexpected")
    sums = folder / SUMS
    require(sums.is_file() and not sums.is_symlink() and digest(sums) == SUMS_SHA256,
            "Unpinned or unexpected candidate checksum list")
    require(checksums(folder, names) == sums.read_bytes(), "Candidate SHA-256 mismatch")
    for name in names:
        print(name, digest(folder / name))
    return folder


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("target", choices=TRIPLES)
    args = parser.parse_args()
    require(os.environ.get("GITHUB_ACTIONS") == "true" and os.environ.get("CI") == "true"
            and os.environ.get("RUNNER_ENVIRONMENT") == "github-hosted",
            "Only disposable GitHub-hosted CI runners are allowed")
    folder = verified_files(OUTPUT / "combined")
    source = f"Candidate run {os.environ['CANDIDATE_RUN']} at {os.environ['CANDIDATE_SHA']}"
    print(source)
    with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf8") as summary:
        print(f"### {source}\n\nBoth offline feeds must report Unavailable.\n", file=summary)
    if args.target == "windows-x64":
        require(sys.platform == "win32", "Expected a Windows runner")
        from smoke_windows import passed, smoke
        passed(f"Host: {platform.platform()} {platform.machine()}")
        with tempfile.TemporaryDirectory(dir=os.environ["RUNNER_TEMP"], prefix="hub-rc-",
                                         ignore_cleanup_errors=True) as tmp:
            smoke(Path(tmp), candidate=folder)
    else:
        from smoke_unix import smoke
        smoke(args.target, candidate=folder)


if __name__ == "__main__":
    main()
