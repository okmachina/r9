"""Local Git fixture; requires no network, clone or actual upstream checkout."""
from pathlib import Path
import os
import subprocess
import sys
import tarfile
import tempfile
import unittest

from source_pin import SUBMODULE, checked_source, verify_tree

HELPER = Path(__file__).with_name("source_pin.py")


def git(root, *args):
    return subprocess.run(
        ["git", "-C", str(root), *args], check=True, stdout=subprocess.PIPE,
        stderr=subprocess.PIPE, text=True,
    ).stdout.strip()


def init(root):
    root.mkdir(parents=True)
    git(root, "init", "-q")
    git(root, "config", "user.name", "Source Pin Fixture")
    git(root, "config", "user.email", "fixture@example.invalid")


class SourcePinTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name) / "r9"
        init(self.root)
        self.checkout = self.root / SUBMODULE
        init(self.checkout)
        (self.checkout / "AK").mkdir()
        self.source = self.checkout / "AK/Forward.h"
        self.source.write_bytes(b"actual pinned source\n")
        (self.checkout / ".gitignore").write_text("ignored.txt\n")
        git(self.checkout, "add", ".")
        git(self.checkout, "commit", "-qm", "pinned fixture")
        self.pin = git(self.checkout, "rev-parse", "HEAD")
        git(self.root, "add", SUBMODULE)
        git(self.root, "commit", "-qm", "pin")
        self.assertEqual(checked_source(self.root), (self.pin, self.checkout))

    def test_clean_and_git_object_archive(self):
        archive = Path(self.tmp.name) / "pin.tar"
        result = subprocess.run(
            [sys.executable, "-B", str(HELPER), "--root", str(self.root),
             "--archive", str(archive)], check=True, capture_output=True, text=True,
        )
        self.assertEqual(result.stdout.strip(), self.pin)
        with tarfile.open(archive) as tar:
            self.assertEqual(tar.extractfile("AK/Forward.h").read(), self.source.read_bytes())
            self.assertNotIn(".git", tar.getnames())
            extracted = Path(self.tmp.name) / "extracted"
            tar.extractall(extracted, filter="data")
        verify_tree(self.checkout, self.pin, extracted)
        (extracted / "AK/Forward.h").write_text("tampered")
        with self.assertRaisesRegex(ValueError, "source bytes differ"):
            verify_tree(self.checkout, self.pin, extracted)

    def test_compressed_prefixed_archive(self):
        archive = Path(self.tmp.name) / "prefixed.tar.gz"
        subprocess.run(
            [sys.executable, "-B", str(HELPER), "--root", str(self.root),
             "--archive", str(archive), "--archive-format", "tar.gz",
             "--archive-prefix", "ladybird-pin/"], check=True, capture_output=True,
        )
        with tarfile.open(archive, "r:gz") as tar:
            self.assertEqual(tar.extractfile("ladybird-pin/AK/Forward.h").read(), self.source.read_bytes())

    def test_archive_transform_is_not_silently_accepted(self):
        # Git archive honors export-subst; a transformed tracked file must
        # not enter the native scratch tree under the original blob identity.
        (self.checkout / ".gitattributes").write_text("AK/Forward.h export-subst\n")
        self.source.write_bytes(b"$Format:%H$\n")
        git(self.checkout, "add", ".")
        git(self.checkout, "commit", "-qm", "archive transformation")
        git(self.root, "add", SUBMODULE)
        git(self.root, "commit", "-qm", "new pin")
        pin, checkout = checked_source(self.root)
        archive = Path(self.tmp.name) / "transformed.tar"
        subprocess.run([sys.executable, "-B", str(HELPER), "--root", str(self.root),
                        "--archive", str(archive)], check=True, capture_output=True)
        extracted = Path(self.tmp.name) / "transformed"
        with tarfile.open(archive) as tar:
            tar.extractall(extracted, filter="data")
        with self.assertRaisesRegex(ValueError, "source bytes differ"):
            verify_tree(checkout, pin, extracted)

    def test_modified_file(self):
        self.source.write_bytes(b"modified source\n")
        with self.assertRaisesRegex(ValueError, "not pristine"):
            checked_source(self.root)

    def test_assume_unchanged_does_not_hide_tamper(self):
        git(self.checkout, "update-index", "--assume-unchanged", "AK/Forward.h")
        self.source.write_bytes(b"altered pinned file\n")
        with self.assertRaisesRegex(ValueError, "source bytes differ"):
            checked_source(self.root)

    def test_untracked_file(self):
        (self.checkout / "untracked.txt").write_text("bad")
        with self.assertRaisesRegex(ValueError, "not pristine"):
            checked_source(self.root)

    def test_ignored_file(self):
        (self.checkout / "ignored.txt").write_text("bad")
        with self.assertRaisesRegex(ValueError, "not pristine"):
            checked_source(self.root)

    def test_replacement_commit_cannot_authorize_different_source(self):
        self.source.write_bytes(b"unreviewed replacement\n")
        git(self.checkout, "add", "AK/Forward.h")
        git(self.checkout, "commit", "-qm", "replacement")
        replacement = git(self.checkout, "rev-parse", "HEAD")
        git(self.checkout, "replace", self.pin, replacement)
        git(self.checkout, "checkout", "--detach", self.pin)
        self.assertEqual(git(self.checkout, "status", "--porcelain"), "")
        with self.assertRaisesRegex(ValueError, "not pristine|source bytes differ"):
            checked_source(self.root)

    def test_superproject_replacement_cannot_change_gitlink(self):
        root_pin = git(self.root, "rev-parse", "HEAD")
        git(self.checkout, "commit", "-qm", "different submodule pin", "--allow-empty")
        git(self.root, "add", SUBMODULE)
        git(self.root, "commit", "-qm", "replacement gitlink")
        replacement = git(self.root, "rev-parse", "HEAD")
        git(self.root, "replace", root_pin, replacement)
        git(self.root, "checkout", "--detach", root_pin)
        with self.assertRaisesRegex(ValueError, "gitlink differs from HEAD"):
            checked_source(self.root)

    def test_archive_ignores_replacement_commit(self):
        original = self.source.read_bytes()
        self.source.write_bytes(b"unreviewed replacement\n")
        git(self.checkout, "add", "AK/Forward.h")
        git(self.checkout, "commit", "-qm", "replacement")
        replacement = git(self.checkout, "rev-parse", "HEAD")
        git(self.checkout, "replace", self.pin, replacement)
        subprocess.run(["git", "--no-replace-objects", "-C", str(self.checkout),
                        "reset", "--hard", self.pin], check=True, capture_output=True)
        self.assertEqual(checked_source(self.root), (self.pin, self.checkout))
        archive = Path(self.tmp.name) / "original.tar"
        subprocess.run([sys.executable, "-B", str(HELPER), "--root", str(self.root),
                        "--archive", str(archive)], check=True, capture_output=True)
        with tarfile.open(archive) as tar:
            self.assertEqual(tar.extractfile("AK/Forward.h").read(), original)

    def test_wrong_head(self):
        git(self.checkout, "commit", "-qm", "wrong pin", "--allow-empty")
        with self.assertRaisesRegex(ValueError, "not pinned gitlink"):
            checked_source(self.root)

    def test_staged_gitlink_is_not_authorized_pin(self):
        git(self.checkout, "commit", "-qm", "wrong pin", "--allow-empty")
        git(self.root, "add", SUBMODULE)
        with self.assertRaisesRegex(ValueError, "gitlink differs from HEAD"):
            checked_source(self.root)

    def test_missing_checkout(self):
        self.checkout.rename(self.checkout.with_name("moved"))
        with self.assertRaisesRegex(ValueError, "not checked out"):
            checked_source(self.root)

    def test_symlinked_checkout(self):
        moved = self.checkout.with_name("moved")
        self.checkout.rename(moved)
        self.checkout.symlink_to(moved, target_is_directory=True)
        with self.assertRaisesRegex(ValueError, "not checked out"):
            checked_source(self.root)

    def test_executable_mode_hidden_by_index(self):
        git(self.checkout, "update-index", "--assume-unchanged", "AK/Forward.h")
        self.source.chmod(0o755)
        with self.assertRaisesRegex(ValueError, "source mode differs"):
            checked_source(self.root)


if __name__ == "__main__":
    unittest.main(verbosity=2)
