"""Check pinned AppImage inputs locally, or populate one Linux runner's cache."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile


TARGETS = {
    "x86_64-unknown-linux-gnu": "x86_64",
    "aarch64-unknown-linux-gnu": "aarch64",
}
TAURI = "https://github.com/tauri-apps/binary-releases/releases/download"
PLUGIN = "https://github.com/linuxdeploy/linuxdeploy-plugin-appimage/releases/download"
TOOLS = (
    ("APPRUN", f"{TAURI}/apprun-old/AppRun-{{arch}}", "AppRun-{arch}"),
    ("LINUXDEPLOY", f"{TAURI}/linuxdeploy/linuxdeploy-{{arch}}.AppImage", "linuxdeploy-{arch}.AppImage"),
    ("PLUGIN", f"{PLUGIN}/continuous/linuxdeploy-plugin-appimage-{{arch}}.AppImage", "linuxdeploy-plugin-appimage.AppImage"),
)


def download(url, destination):
    subprocess.run(
        [
            "curl", "--disable", "--fail", "--location", "--silent", "--show-error",
            "--proto", "=https", "--proto-redir", "=https", "--tlsv1.2",
            "--connect-timeout", "30", "--max-time", "600", "--retry", "2",
            "--output", str(destination), url,
        ],
        check=True,
    )


def prepare(arch, pins, cache=None):
    """Never make a tool executable until all three downloads have passed."""
    if arch not in TARGETS.values():
        raise ValueError(f"Unsupported AppImage architecture: {arch}")
    inputs = []
    for kind, url, name in TOOLS:
        key = f"APPIMAGE_{kind}_{arch.upper()}_SHA256"
        digest = pins.get(key, "")
        if not re.fullmatch(r"[a-fA-F0-9]{64}", digest):
            raise ValueError(f"Missing or invalid SHA-256 for {key}")
        inputs.append((key, url.format(arch=arch), name.format(arch=arch), digest.lower()))

    if cache is not None:
        cache.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=cache) as stage:
        for key, url, name, expected in inputs:
            path = Path(stage) / name
            download(url, path)
            with path.open("rb") as data:
                actual = hashlib.file_digest(data, "sha256").hexdigest()
            if actual != expected:
                raise ValueError(f"{key} does not match {url} (downloaded SHA-256 {actual})")
            print(f"{key} verified", flush=True)
        if cache is not None:
            for _, _, name, _ in inputs:
                path = Path(stage) / name
                path.chmod(0o755)
                path.replace(cache / name)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--cache-target", choices=TARGETS,
        help="Use the runner's environment pins and cache this target under XDG_CACHE_HOME.",
    )
    args = parser.parse_args()
    if args.cache_target:
        cache = Path(os.environ["XDG_CACHE_HOME"]) / ".cargo-packager" / "AppImage"
        prepare(TARGETS[args.cache_target], os.environ, cache)
        return

    variables = subprocess.check_output(
        [
            "gh", "variable", "list", "--repo", "qinyin233/rupora",
            "--json", "name,value", "--jq", 'map(select(.name | startswith("APPIMAGE_")))',
        ]
    )
    pins = {v["name"]: v["value"] for v in json.loads(variables)}
    for arch in TARGETS.values():
        prepare(arch, pins)


if __name__ == "__main__":
    main()
