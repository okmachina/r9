"""Test the exact inline publisher with dummy files and no write credentials."""

import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import textwrap
import unittest


WORKFLOW = Path(__file__).resolve().parents[2] / ".github/workflows/xtask.yml"
PR_URL = "https://github.com/example/r9/pull/1"
PR_HEAD = "a" * 40

# Model the service's artifact-name grammar and the pinned attachment limit.
# Record each report and attachment instead of uploading. Dummy files are not evidence.
PUBLISHER = """#!/usr/bin/env python3
import json
from pathlib import Path
import re
import sys

args = sys.argv[1:]
assert args[:2] == ["publish", "https://github.com/example/r9/pull/1"]
name = args[args.index("--name") + 1]
# The workflow names are ASCII; this is the ASCII subset of the API regex.
assert re.fullmatch(r"[A-Za-z0-9](?:[ ._-]*[A-Za-z0-9])*", name), "invalid artifact name"
head = args[args.index("--commit") + 1]
report = Path(args[args.index("--body-file") + 1]).read_text()
files = [args[i + 1] for i, arg in enumerate(args) if arg == "--attach"]
assert 0 < len(files) <= 50, "--attach accepts at most 50 values per command"
assert all(Path(file).is_file() for file in files)
with Path("calls.jsonl").open("a") as log:
    print(json.dumps([name, head, report, files]), file=log)
"""


def script_from_workflow():
    job = WORKFLOW.read_text().split("  publish-guest-screenshots:\n", 1)[1]
    script = textwrap.dedent(job.split("        run: |\n", 1)[1])
    # Leave all report generation, validation and publication logic intact.
    # Replace only the network download and checksum of the pinned binary.
    start = script.index('publisher="$RUNNER_TEMP/gh-pr-artifact"')
    end = script.index('chmod 0700 "$publisher"\n', start)
    end += len('chmod 0700 "$publisher"\n')
    return script[:start] + 'publisher="$RUNNER_TEMP/publisher"\n' + script[end:]


def names(script, declaration):
    match = re.search(rf"^{declaration}=\(\n(.*?)^\)$", script, re.M | re.S)
    assert match, declaration
    return match[1].split()


class PublisherTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        self.script = script_from_workflow()
        self.common = names(self.script, "common_images")
        self.seeded = names(self.script, "seeded_images")
        self.framebuffer = names(self.script, "framebuffer_images")
        publisher = self.root / "publisher"
        publisher.write_text(PUBLISHER)
        publisher.chmod(0o700)

    def prepare(self, extra=0):
        if extra:
            additions = [f"test-extra-{i}" for i in range(extra)]
            self.script = self.script.replace(
                "seeded_images=(\n",
                "seeded_images=(\n" + "".join(f"  {name}\n" for name in additions),
                1,
            )
            self.seeded = additions + self.seeded
        expected = []
        for lane, images in (
            ("aarch64-unseeded", self.common),
            ("aarch64-seeded", self.common + self.seeded),
            ("aarch64-framebuffer", self.framebuffer),
        ):
            folder = self.root / "screenshots" / lane
            folder.mkdir(parents=True)
            for image in images:
                path = folder / f"{image}.png"
                path.write_bytes(b"dummy")
                expected.append("./" + str(path.relative_to(self.root)))
        return expected

    def run_script(self):
        result = subprocess.run(
            ["bash", "-c", self.script],
            cwd=self.root,
            env={
                **os.environ,
                "RUNNER_TEMP": str(self.root),
                "PR_URL": PR_URL,
                "PR_HEAD": PR_HEAD,
                "GH_TOKEN": "",
            },
            capture_output=True,
            text=True,
        )
        log = self.root / "calls.jsonl"
        calls = (
            [json.loads(line) for line in log.read_text().splitlines()]
            if log.exists() else []
        )
        return result, calls

    def check_success(self, extra):
        expected = self.prepare(extra)
        result, calls = self.run_script()
        self.assertEqual(result.returncode, 0, result.stderr)
        expected_counts = []
        for count in (len(self.common), len(self.common + self.seeded), len(self.framebuffer)):
            expected_counts.extend([50] * (count // 50))
            if count % 50:
                expected_counts.append(count % 50)
        self.assertEqual([len(call[3]) for call in calls], expected_counts)
        self.assertEqual(len({call[0] for call in calls}), len(calls))
        files = []
        for _, head, report, batch in calls:
            self.assertEqual(head, PR_HEAD)
            self.assertIn(f"Commit: `{head}`", report)
            self.assertEqual(re.findall(r"\]\((\./screenshots/[^)]+)\)", report), batch)
            self.assertEqual(len({file.split("/")[2] for file in batch}), 1)
            files.extend(batch)
        self.assertEqual(files, expected)

    def test_current_archive(self):
        # Regression for the 52-file archive that exceeded the single-call cap.
        self.check_success(0)

    def test_seeded_lane_over_limit(self):
        # Exercise the actual 50/51 boundary independently of fixture count.
        seeded_count = len(self.common + self.seeded)
        extra = max(51 - seeded_count, 1)
        self.check_success(extra)

    def test_invalid_archive_publishes_nothing(self):
        self.prepare()
        # The error is in the second lane: even the valid first lane must
        # not be published until the entire archive has been checked.
        (self.root / "screenshots/aarch64-seeded" / f"{self.seeded[-1]}.png").unlink()
        result, calls = self.run_script()
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(calls, [])

    def test_missing_scanout_publishes_nothing(self):
        self.prepare()
        (self.root / "screenshots/aarch64-framebuffer" / f"{self.framebuffer[0]}.png").unlink()
        result, calls = self.run_script()
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(calls, [])

    def test_forbidden_unseeded_symlink_publishes_nothing(self):
        self.prepare()
        path = self.root / "screenshots/aarch64-unseeded" / f"{self.seeded[0]}.png"
        path.symlink_to("missing.png")
        result, calls = self.run_script()
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(calls, [])


if __name__ == "__main__":
    unittest.main()
