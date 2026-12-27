"""Audit the temporary zbus 5 backport, including advisories for the registry crate."""

import argparse
from hashlib import sha256
from pathlib import Path
import tarfile
import tomllib


ROOT = Path(__file__).resolve().parents[1]
VENDOR = ROOT / "vendor" / "zbus"
CRATE = "zbus-5.18.0"
ARCHIVE_SHA256 = "fe18fb60dc696039e738717b76eaea21e7a4489bbb1885020b43c94236d7e98a"
# Path dependencies are outside cargo-deny's registry advisory matching. Fail
# closed on any new notice or revision until the affected version is reviewed.
REVIEWED = {
    "RUSTSEC-2026-0724.md": "e8ad6ff76c2637020aab6a2526ca3abc66d64e3ddd3eff1762083a9e1fa5e6bc",
}
# Only these files differ from the crate. See vendor/README.md for the changes.
BACKPORT = {
    "Cargo.toml": "3717d4d8644188d482cdec567c57b184f041292f454cb710f30ad7d2575d7d0f",
    "src/message/field_code.rs": "b0aa13c8bdc66f8d592b84bc52d2e24bc55267ac51c7b85379ef588cf54e8b92",
    "src/message/fields.rs": "54938e3e0dca935992431609c9f43cdf2b590b345d7fa3385635f1f8de547967",
    "src/message/header.rs": "d91abd0a794a520cf1159688ecf902a11bc12652133ebbf503e841a94267e8c0",
}


def changed(expected, actual):
    return sorted(k for k in expected.keys() | actual.keys() if expected.get(k) != actual.get(k))


def verify(crate: Path, advisories: Path):
    # Git may check out the advisory database with CRLF on Windows.
    notices = {
        p.name: sha256(p.read_bytes().replace(b"\r\n", b"\n")).hexdigest()
        for p in advisories.glob("*.md")
    }
    if changes := changed(REVIEWED, notices):
        raise SystemExit(f"Review changed zbus advisories: {changes}")

    if sha256(crate.read_bytes()).hexdigest() != ARCHIVE_SHA256:
        raise SystemExit("Expected the original zbus 5.18.0 archive from crates.io")
    expected = {}
    with tarfile.open(crate, "r:gz") as tar:
        for member in tar:
            name = member.name.removeprefix(CRATE + "/")
            keep = name.startswith("src/") or name in {"Cargo.toml", "LICENSE", "README.md"}
            if member.isfile() and keep:
                expected[name] = sha256(tar.extractfile(member).read()).hexdigest()
    expected.update(BACKPORT)
    files = {
        p.relative_to(VENDOR).as_posix(): sha256(p.read_bytes()).hexdigest()
        for p in VENDOR.rglob("*")
        if p.is_file()
    }
    if changes := changed(expected, files):
        raise SystemExit(f"Unexpected zbus source changes: {changes}")

    for lock in (ROOT / "Cargo.lock", ROOT / "fuzz" / "Cargo.lock"):
        with lock.open("rb") as stream:
            packages = tomllib.load(stream)["package"]
        versions = [
            (p["version"], p.get("source")) for p in packages if p["name"] == "zbus"
        ]
        if versions != [("5.18.0+rupora.1", None)]:
            raise SystemExit(f"{lock} should resolve only the reviewed zbus backport: {versions}")
    print(f"Verified {len(files)} zbus files, both lockfiles and {len(notices)} advisory record(s)")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("crate", type=Path, help="Original zbus-5.18.0.crate")
    parser.add_argument("advisories", type=Path, help="RustSec advisory-db/crates/zbus directory")
    args = parser.parse_args()
    verify(args.crate, args.advisories)
