"""Exercise the release guard with the same exit-code handling as Actions pwsh."""

import os
from pathlib import Path
import subprocess
import tempfile
import textwrap
import unittest


ROOT = Path(__file__).resolve().parent.parent
WORKFLOW = ROOT / ".github/workflows/native-release.yml"


def run_guard(status, response):
    workflow = WORKFLOW.read_text(encoding="utf-8")
    step = workflow.split(
        "      - name: Refuse to mutate an existing published release\n", 1
    )[1].split("      - name:", 1)[0]
    body = textwrap.dedent(step.split("        run: |\n", 1)[1])
    script = """$ErrorActionPreference = 'Stop'
function gh {
    $global:LASTEXITCODE = [int]$env:RELEASE_GUARD_STATUS
    Write-Output $env:RELEASE_GUARD_RESPONSE
}
""" + body + """
# GitHub Actions appends this to its PowerShell scripts.
if (Test-Path -LiteralPath variable:\\LASTEXITCODE) { exit $LASTEXITCODE }
"""
    with tempfile.TemporaryDirectory(prefix="rupora-release-guard-") as directory:
        path = Path(directory) / "guard.ps1"
        path.write_text(script, encoding="utf-8")
        return subprocess.run(
            ["pwsh", "-NoProfile", "-NonInteractive", "-File", str(path)],
            env={
                **os.environ,
                "RELEASE_TAG": "v2.0.0-alpha.1",
                "GITHUB_REPOSITORY": "qinyin233/rupora",
                "RELEASE_GUARD_STATUS": str(status),
                "RELEASE_GUARD_RESPONSE": response,
            },
            capture_output=True,
            text=True,
            encoding="utf-8",
            timeout=60,
        )


class ReleaseGuardTests(unittest.TestCase):
    def test_new_release_can_be_published(self):
        result = run_guard(1, 'gh: Not Found (HTTP 404)')
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_existing_draft_can_be_completed(self):
        result = run_guard(0, '{"draft": true}')
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_published_release_cannot_be_replaced(self):
        result = run_guard(0, '{"draft": false}')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("already published", result.stderr)

    def test_api_failure_still_blocks_publication(self):
        result = run_guard(1, 'gh: Internal Server Error (HTTP 500)')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("Could not check existing release", result.stderr)


class ReleaseNotesTests(unittest.TestCase):
    def render(self, document=None):
        workflow = WORKFLOW.read_text(encoding="utf-8")
        step = workflow.split(
            "      - name: Read release notes from the tagged commit\n", 1
        )[1].split("  package:\n", 1)[0]
        body = textwrap.dedent(step.split("        run: |\n", 1)[1])
        with tempfile.TemporaryDirectory(prefix="rupora-release-notes-") as temp:
            root = Path(temp)
            if document is not None:
                notes = root / "docs" / "releases" / "2.0.0-alpha.5.md"
                notes.parent.mkdir(parents=True)
                notes.write_text(document, encoding="utf-8")
            output = root / "output.txt"
            output.touch()
            script = root / "read.ps1"
            script.write_text("$ErrorActionPreference = 'Stop'\n" + body, encoding="utf-8")
            result = subprocess.run(
                ["pwsh", "-NoProfile", "-NonInteractive", "-File", str(script)],
                cwd=root,
                env={
                    **os.environ,
                    "RELEASE_VERSION": "2.0.0-alpha.5",
                    "GITHUB_OUTPUT": str(output),
                },
                capture_output=True,
                text=True,
                encoding="utf-8",
                timeout=60,
            )
            return result, output.read_text(encoding="utf-8")

    def test_notes_are_preserved_as_one_multiline_output(self):
        notes = "## 新版\n\n- 按 `Ctrl + P`\nEOF\nprerelease=false"
        result, output = self.render(notes + "\n")
        self.assertEqual(result.returncode, 0, result.stderr)
        header, _, contents = output.partition("\n")
        self.assertTrue(header.startswith("notes<<"))
        self.assertEqual(contents, notes + "\n" + header.removeprefix("notes<<") + "\n")

    def test_missing_notes_use_generated_notes(self):
        result, output = self.render()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(output, "")

    def test_empty_notes_are_rejected(self):
        result, _ = self.render("  \n")
        self.assertNotEqual(result.returncode, 0)


if __name__ == "__main__":
    unittest.main()
