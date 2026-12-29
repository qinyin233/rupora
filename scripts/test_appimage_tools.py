"""Test the Linux release cache with synthetic files and no network access."""

import hashlib
from pathlib import Path
import stat
import sys
import tempfile
import unittest
from unittest.mock import patch


sys.path.insert(0, str(Path(__file__).resolve().parent))
import prepare_appimage as tools


class AppImageTests(unittest.TestCase):
    @staticmethod
    def pins(arch):
        return {
            f"APPIMAGE_{kind}_{arch.upper()}_SHA256":
                hashlib.sha256(url.format(arch=arch).encode()).hexdigest().upper()
            for kind, url, _ in tools.TOOLS
        }

    @staticmethod
    def fetch(url, path):
        if not url.startswith("https://github.com/"):
            raise AssertionError(url)
        path.write_bytes(url.encode())

    @patch.object(tools, "download")
    def test_invalid_target_and_missing_pins_never_download(self, download):
        for arch, pins in (
            ("arm64", self.pins("aarch64")),
            ("x86_64", self.pins("aarch64")),
            ("x86_64", {**self.pins("x86_64"), "APPIMAGE_PLUGIN_X86_64_SHA256": "z" * 64}),
        ):
            with self.assertRaises(ValueError):
                tools.prepare(arch, pins)
        download.assert_not_called()

    @patch.object(tools, "download")
    def test_mismatch_cannot_replace_the_runner_cache(self, download):
        download.side_effect = self.fetch
        pins = self.pins("x86_64")
        pins["APPIMAGE_PLUGIN_X86_64_SHA256"] = "0" * 64
        with tempfile.TemporaryDirectory() as root:
            cache = Path(root)
            previous = cache / "AppRun-x86_64"
            previous.write_bytes(b"prior")
            with self.assertRaisesRegex(ValueError, "APPIMAGE_PLUGIN_X86_64_SHA256"):
                tools.prepare("x86_64", pins, cache)
            self.assertEqual(list(cache.iterdir()), [previous])
            self.assertEqual(previous.read_bytes(), b"prior")

    @patch.object(tools, "download")
    def test_both_architectures_use_packager_cache_names(self, download):
        download.side_effect = self.fetch
        for arch in ("x86_64", "aarch64"):
            with tempfile.TemporaryDirectory() as root:
                cache = Path(root) / "AppImage"
                tools.prepare(arch, self.pins(arch), cache)
                self.assertEqual(
                    {p.name for p in cache.iterdir()},
                    {f"AppRun-{arch}", f"linuxdeploy-{arch}.AppImage",
                     "linuxdeploy-plugin-appimage.AppImage"},
                )
                for path in cache.iterdir():
                    self.assertIn(arch, path.read_text())
                    if sys.platform != "win32":
                        self.assertEqual(stat.S_IMODE(path.stat().st_mode), 0o755)

    @patch.object(tools, "download")
    def test_local_check_leaves_no_downloads(self, download):
        download.side_effect = self.fetch
        tools.prepare("aarch64", self.pins("aarch64"))
        self.assertEqual(download.call_count, 3)
        for call in download.call_args_list:
            self.assertFalse(call.args[1].exists())


if __name__ == "__main__":
    unittest.main()
