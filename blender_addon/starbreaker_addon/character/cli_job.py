"""One running `starbreaker` child process that Blender polls from a timer.

bpy-free. `CliJob.start` launches the program with an argument list (no
shell, stdin closed, no console window on Windows). Two reader threads drain
stdout and stderr so the child never blocks on a full pipe; `CliJob.poll`
never waits. `CliJob.cancel` ends the process (terminate, then kill after
`KILL_AFTER_SECONDS`). The program writes each file to a temporary name and
renames it, and holds an OS lock that ends with the process, so a cancelled
call leaves no half-written package (contract, "Character build").
"""

from __future__ import annotations

import collections
import os
import subprocess
import sys
import threading
import time
from typing import Callable

from .cli_result import BuildResult, cancelled_result, parse_result

KILL_AFTER_SECONDS = 3.0
STDERR_TAIL_LINES = 200
# Win32 CREATE_NO_WINDOW; `subprocess` defines it only on Windows.
_CREATE_NO_WINDOW = getattr(subprocess, "CREATE_NO_WINDOW", 0x08000000)


def popen_options(platform: str = sys.platform) -> dict:
    """Keyword arguments for `subprocess.Popen` on `platform`."""
    options = {
        "shell": False,
        "stdin": subprocess.DEVNULL,
        "stdout": subprocess.PIPE,
        "stderr": subprocess.PIPE,
    }
    if platform == "win32":
        options["creationflags"] = _CREATE_NO_WINDOW
    return options


class CliJob:
    """A started call. Read `result` after `poll()` returns it."""

    def __init__(self, args: list[str], process: subprocess.Popen,
                 parse: Callable[[str, int, str], BuildResult] = parse_result) -> None:
        self.args = args
        self._parse = parse
        self.started = time.monotonic()
        self.result: BuildResult | None = None
        self._process = process
        self._stdout = bytearray()
        self._stderr: collections.deque[str] = collections.deque(maxlen=STDERR_TAIL_LINES)
        self._cancel_at: float | None = None
        self._readers = [
            threading.Thread(target=self._read_stdout, daemon=True),
            threading.Thread(target=self._read_stderr, daemon=True),
        ]
        for reader in self._readers:
            reader.start()

    @classmethod
    def start(cls, args: list[str], parse: Callable[[str, int, str], BuildResult] = parse_result) -> "CliJob":
        """Launch `args`; `parse` reads its stdout (default: a `character build` result).
        Raises `OSError` when the program cannot start."""
        if not isinstance(args, list) or not args:
            raise TypeError("args must be a non-empty list")
        return cls(args, subprocess.Popen(args, cwd=os.path.dirname(args[0]) or None, **popen_options()), parse)

    def _read_stdout(self) -> None:
        for chunk in iter(lambda: self._process.stdout.read(65536), b""):
            self._stdout.extend(chunk)
        self._process.stdout.close()

    def _read_stderr(self) -> None:
        for raw in iter(self._process.stderr.readline, b""):
            line = raw.decode("utf-8", errors="replace").rstrip()
            if line:
                self._stderr.append(line)
        self._process.stderr.close()

    @property
    def elapsed(self) -> float:
        return time.monotonic() - self.started

    @property
    def last_log_line(self) -> str:
        return self._stderr[-1] if self._stderr else ""

    @property
    def log(self) -> str:
        return "\n".join(self._stderr)

    @property
    def cancelling(self) -> bool:
        return self._cancel_at is not None

    def cancel(self) -> None:
        if self.result is not None or self._cancel_at is not None:
            return
        self._cancel_at = time.monotonic()
        self._process.terminate()

    def poll(self) -> BuildResult | None:
        """The result once the process ended and its output is read; else None."""
        if self.result is not None:
            return self.result
        returncode = self._process.poll()
        if returncode is None:
            if self._cancel_at is not None and time.monotonic() - self._cancel_at > KILL_AFTER_SECONDS:
                self._process.kill()
            return None
        if any(reader.is_alive() for reader in self._readers):
            # The pipes close just after the exit; read them to the end first.
            for reader in self._readers:
                reader.join(timeout=0.05)
            if any(reader.is_alive() for reader in self._readers):
                return None
        if self._cancel_at is not None:
            self.result = cancelled_result()
        else:
            stdout = self._stdout.decode("utf-8", errors="replace")
            self.result = self._parse(stdout, returncode, self.log)
        return self.result
