#!/usr/bin/env python3
"""Fail closed unless the Ladybird checkout contains the reviewed Git objects."""
import argparse
import hashlib
import os
from pathlib import Path
import stat
import subprocess
import sys

SUBMODULE = "tools/ladybird/ladybird"
ROOT = Path(__file__).resolve().parents[3]


def git(root, *args):
    # Ignore replacement objects and index shortcuts; verify the committed
    # blobs, not a replacement tree or cached working-tree status.
    result = subprocess.run(
        ["git", "--no-replace-objects", "-c", "core.fsmonitor=false", "-c", "core.untrackedCache=false",
         "-C", str(root), *args],
        check=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
    )
    return result.stdout


def entries(raw):
    for line in raw.split(b"\0"):
        if line:
            meta, path = line.split(b"\t", 1)
            yield meta.split(), os.fsdecode(path)


def same_blob(path, mode, oid, checkout):
    # The path itself may be a committed symlink; parent symlinks must
    # never redirect a path outside the reviewed source tree.
    if path.parent.resolve() != path.parent:
        raise ValueError(f"symlinked source parent: {path.relative_to(checkout)}")
    details = path.lstat()
    if mode == b"120000" and stat.S_ISLNK(details.st_mode):
        if not path.resolve().is_relative_to(checkout):
            raise ValueError(f"source symlink escapes checkout: {path.relative_to(checkout)}")
        data = os.fsencode(os.readlink(path))
        digest = hashlib.new("sha1" if len(oid) == 40 else "sha256")
        digest.update(f"blob {len(data)}\0".encode())
        digest.update(data)
    elif mode in (b"100644", b"100755") and stat.S_ISREG(details.st_mode):
        if bool(details.st_mode & stat.S_IXUSR) != (mode == b"100755"):
            raise ValueError(f"pinned source mode differs: {path.relative_to(checkout)}")
        digest = hashlib.new("sha1" if len(oid) == 40 else "sha256")
        digest.update(f"blob {details.st_size}\0".encode())
        with path.open("rb") as stream:
            for data in iter(lambda: stream.read(1 << 20), b""):
                digest.update(data)
    else:
        raise ValueError(f"pinned source type differs: {path.relative_to(checkout)}")
    if digest.hexdigest().encode() != oid:
        raise ValueError(f"pinned source bytes differ: {path.relative_to(checkout)}")


def verify_tree(checkout, pin, tree):
    """Check every committed blob in a source-only tree before overlays."""
    tree = tree.resolve()
    for meta, relative in entries(git(checkout, "ls-tree", "-r", "-z", pin)):
        mode, kind, oid = meta
        if kind != b"blob":
            raise ValueError(f"unsupported nested gitlink: {relative}")
        same_blob(tree / relative, mode, oid, tree)


def checked_source(root=ROOT):
    """Return the exact committed pin and pristine source checkout.

    Reject staged/unmerged gitlink changes, uninitialized checkout, arbitrary
    alternate HEAD, tracked/untracked/ignored changes, and stat-cache-hidden
    changes. No checkout, fetch, or mutation is performed.
    """
    root = root.resolve()
    if Path(os.fsdecode(git(root, "rev-parse", "--show-toplevel").strip())).resolve() != root:
        raise ValueError("source verification must start at the r9 repository root")
    head = list(entries(git(root, "ls-tree", "-z", "HEAD", "--", SUBMODULE)))
    if len(head) != 1 or head[0][1] != SUBMODULE or head[0][0][:2] != [b"160000", b"commit"]:
        raise ValueError("Ladybird path is not a committed gitlink")
    pin = head[0][0][2]
    staged = list(entries(git(root, "ls-files", "--stage", "-z", "--", SUBMODULE)))
    if staged != [([b"160000", pin, b"0"], SUBMODULE)]:
        raise ValueError("Ladybird gitlink differs from HEAD or is unmerged; commit the reviewed pin first")
    checkout = root / SUBMODULE
    if checkout.resolve() != checkout or not (checkout / ".git").exists():
        raise ValueError("Ladybird submodule not checked out; run git submodule update --init tools/ladybird/ladybird")
    if Path(os.fsdecode(git(checkout, "rev-parse", "--show-toplevel").strip())).resolve() != checkout:
        raise ValueError("Ladybird submodule resolves to a different repository")
    if git(checkout, "rev-parse", "HEAD").strip() != pin:
        raise ValueError(f"Ladybird checkout is not pinned gitlink {pin.decode()}")
    status = git(checkout, "status", "--porcelain=v1", "-z", "--untracked-files=all",
                 "--ignored=matching", "--ignore-submodules=none")
    if status:
        raise ValueError("Ladybird checkout is not pristine (tracked, untracked or ignored changes)")
    # Git status may trust assume-unchanged or an exact-mtime stat cache.
    # Hash every committed blob with the Git blob header; no reliance on
    # the working-tree index's cached stat, attributes or clean filters.
    verify_tree(checkout, pin.decode(), checkout)
    if not (checkout / "AK/Forward.h").is_file():
        raise ValueError("Ladybird source lacks pinned AK/Forward.h")
    return pin.decode(), checkout


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=ROOT)
    parser.add_argument("--archive", type=Path, help="write a tar of Git objects, not working-tree files")
    parser.add_argument("--archive-format", choices=("tar", "tar.gz"), default="tar")
    parser.add_argument("--archive-prefix", default="", help="optional archive member prefix")
    parser.add_argument("--extracted", type=Path, help="verify an extracted Git tree before overlays")
    args = parser.parse_args()
    try:
        pin, checkout = checked_source(args.root)
        if args.archive:
            # A caller-owned temp file. Avoid a shell pipeline masking archive errors.
            with args.archive.open("xb") as output:
                subprocess.run(["git", "--no-replace-objects", "-C", str(checkout), "archive",
                                "--format=" + args.archive_format,
                                "--prefix=" + args.archive_prefix, pin],
                               check=True, stdout=output)
        if args.extracted:
            verify_tree(checkout, pin, args.extracted)
        print(pin)
    except (ValueError, OSError, subprocess.CalledProcessError) as error:
        print(f"Ladybird source verification failed: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
