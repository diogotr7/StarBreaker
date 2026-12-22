"""Sweep direct Cargo artifacts under a locked Linux debug target."""

import argparse
from collections import defaultdict
from contextlib import ExitStack
import fcntl
import json
import os
from pathlib import Path
import re
import stat
import subprocess
import sys


SB_LOCK = ".sb-cargo.lock"
# Pinned Cargo 1.97.1 takes these three flocks for a normal debug build.
CARGO_LOCKS = (".cargo-build-lock", ".cargo-lock", ".cargo-artifact-lock")
HASHED_NAME = re.compile(r"(.+?)-[0-9a-f]{16}(\..*)?", re.DOTALL)


class BusyTarget(Exception):
    pass


def fdinfo(fd):
    return Path(f"/proc/self/fdinfo/{fd}").read_text().splitlines()


def mount_id(fd):
    return next(line for line in fdinfo(fd) if line.startswith("mnt_id:"))


def open_directory(stack, name, parent=None, *, allow_missing=False):
    try:
        fd = os.open(name, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=parent)
    except FileNotFoundError:
        if allow_missing:
            return None
        raise
    stack.callback(os.close, fd)
    if parent is not None and mount_id(fd) != mount_id(parent):
        raise ValueError(f"unexpected mount at {name}")
    return fd


def verify_entry(parent, name, fd):
    current = os.stat(name, dir_fd=parent, follow_symlinks=False)
    if not os.path.samestat(current, os.fstat(fd)):
        raise ValueError(f"path changed during sweep: {name}")


def open_lock(stack, parent, name, inherited=None):
    fd = inherited
    if fd is None:
        fd = os.open(name, os.O_RDWR | os.O_CREAT | os.O_NOFOLLOW | os.O_NONBLOCK,
                     0o666, dir_fd=parent)
        stack.callback(os.close, fd)
    if not stat.S_ISREG(os.fstat(fd).st_mode):
        raise ValueError(f"expected a regular lock file: {name}")
    verify_entry(parent, name, fd)
    if inherited is None:
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError as error:
            raise BusyTarget(f"{name} is held") from error
    # Linux reports a flock only for the open file description that owns it.
    elif not any(line.split()[2:5] == ["FLOCK", "ADVISORY", "WRITE"]
                 for line in fdinfo(fd) if line.startswith("lock:")):
        raise ValueError(f"inherited fd {fd} does not hold {name} exclusively")
    return fd


def check_activity(target, main_root):
    result = subprocess.run(["pgrep", "-x", "cargo|rustc"], capture_output=True)
    if result.returncode not in (0, 1):
        result.check_returncode()
    main_target = (main_root / "target").resolve()
    for pid in result.stdout.split():
        process = Path("/proc") / pid.decode("ascii")
        try:
            cmdline = (process / "cmdline").read_bytes()
            if not cmdline:  # An exited process or zombie.
                continue
            cwd = (process / "cwd").readlink()
        except (FileNotFoundError, ProcessLookupError):
            continue
        if (cwd.is_relative_to(target) or os.fsencode(target) in cmdline
                or (target == main_target and cwd.is_relative_to(main_root))):
            raise BusyTarget(f"cargo/rustc is using the target (pid {process.name})")


def inventory(directory_fd):
    groups = defaultdict(list)
    with os.scandir(directory_fd) as entries:
        for entry in entries:
            match = HASHED_NAME.fullmatch(entry.name)
            if match is None:
                continue
            info = entry.stat(follow_symlinks=False)
            if stat.S_ISREG(info.st_mode):
                stem, suffix = match.groups()
                groups[stem, suffix or ""].append((entry.name, info))
    for _, artifacts in sorted(groups.items()):
        newest, *stale = sorted(artifacts, key=lambda item: (-item[1].st_mtime_ns, item[0]))
        for name, info in stale:
            yield name, info, newest


def save_manifest(path, target, candidates, dry_run):
    parent = path.parent.resolve(strict=True)
    if parent.is_relative_to(target):
        raise ValueError("manifest must be outside the target")
    record = {
        "target": str(target),
        "dry_run": dry_run,
        "candidates": [
            {"path": f"debug/{directory}/{name}", "keep": f"debug/{directory}/{keep}",
             "mtime_ns": info.st_mtime_ns, "size_bytes": info.st_size,
             "inode": info.st_ino, "device": info.st_dev,
             "keep_identity": {
                 "inode": keep_info.st_ino, "device": keep_info.st_dev,
                 "mtime_ns": keep_info.st_mtime_ns, "size_bytes": keep_info.st_size,
             }}
            for directory, name, info, (keep, keep_info) in candidates
        ],
    }
    with ExitStack() as stack:
        parent_fd = open_directory(stack, parent)
        fd = os.open(path.name, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600, dir_fd=parent_fd)
        with os.fdopen(fd, "w", encoding="utf-8") as output:
            json.dump(record, output, indent=2)
            output.write("\n")
            output.flush()
            os.fsync(output.fileno())
        os.fsync(parent_fd)


def verify_artifact(fd, name, expected):
    actual = os.stat(name, dir_fd=fd, follow_symlinks=False)
    if (not os.path.samestat(actual, expected) or actual.st_mode != expected.st_mode
            or actual.st_mtime_ns != expected.st_mtime_ns or actual.st_size != expected.st_size):
        raise ValueError(f"artifact changed during sweep: {name}")


def sweep(args):
    check_activity(args.target, args.main_root)
    with ExitStack() as stack:
        target = open_directory(stack, args.target)
        sb_lock = open_lock(stack, target, SB_LOCK, args.sb_cargo_lock_fd)
        debug = open_directory(stack, "debug", target)
        directories = {"deps": open_directory(stack, "deps", debug)}
        examples = open_directory(stack, "examples", debug, allow_missing=True)
        if examples is not None:
            directories["examples"] = examples
        native_locks = {name: open_lock(stack, debug, name) for name in CARGO_LOCKS}
        check_activity(args.target, args.main_root)

        candidates = [(directory, *entry) for directory, fd in directories.items()
                      for entry in inventory(fd)]
        if args.manifest is not None:
            save_manifest(args.manifest, args.target, candidates, args.dry_run)

        def verify_bindings():
            verify_entry(None, args.target, target)
            verify_entry(target, SB_LOCK, sb_lock)
            verify_entry(target, "debug", debug)
            for name, fd in (directories | native_locks).items():
                verify_entry(debug, name, fd)
            if examples is None:
                try:
                    os.stat("examples", dir_fd=debug, follow_symlinks=False)
                except FileNotFoundError:
                    return
                raise ValueError("path changed during sweep: examples")

        # Check all paths and both sides of each deletion before the first unlink.
        check_activity(args.target, args.main_root)
        verify_bindings()
        for directory, name, info, (keep, keep_info) in candidates:
            fd = directories[directory]
            verify_artifact(fd, name, info)
            verify_artifact(fd, keep, keep_info)

        for directory, name, info, (keep, keep_info) in candidates:
            if args.dry_run:
                print(f"would delete {args.target / 'debug' / directory / name}")
            else:
                fd = directories[directory]
                verify_artifact(fd, name, info)
                verify_artifact(fd, keep, keep_info)
                # An open descriptor follows a directory if it is renamed.
                verify_bindings()
                os.unlink(name, dir_fd=fd)

        total = sum(info.st_size for _, _, info, _ in candidates if info.st_nlink == 1)
        action = "would delete" if args.dry_run else "deleted"
        print(f"sweep_stale_deps: {action} {len(candidates)} files "
              f"({total} bytes with a single link) in {args.target}")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("target", type=Path)
    parser.add_argument("main_root", type=Path)
    parser.add_argument("--dry-run", action="store_true")
    parser.add_argument("--manifest", type=Path)
    parser.add_argument("--sb-cargo-lock-fd", type=int)
    args = parser.parse_args()
    if not args.dry_run and args.manifest is None:
        parser.error("debug-only deletion requires --manifest")
    try:
        sweep(args)
    except BusyTarget as error:
        print(f"sweep_stale_deps: {error}; nothing done", file=sys.stderr)
        return 75
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        print(f"sweep_stale_deps: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
