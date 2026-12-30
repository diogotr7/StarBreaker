"""A kept `starbreaker character serve` process, and the calls it answers (WOR-2002).

bpy-free. A `character build` call loads `Data.p4k` and DataCore again each
time (about 2 s). `Server` keeps one `character serve` process, which loads
them once; it costs the memory of one call (~2 GB) while Blender runs, and
ends with Blender (stdin closes) or `close_server`. `server_for` gives the
server of a program and `Data.p4k`, and starts a new one when either changed
or the old one ended.

`ServedJob` has the interface of `cli_job.CliJob`. It sends its `character
build` argument list to the server first. The server answers only a call
that needs no export (contract, "Character serve"): an outfit change whose
assets exist, or a new character whose package exists (WOR-2045); when the answer is
`needs_export`, or the server cannot answer (it did not start, or it ended),
the job starts a `character build` process (`CliJob`) with the same arguments,
so the result is the one `character build` gives. A cancel before the answer
drops the answer (a served request takes about 1 s); a cancel of the process
ends it, as before.
"""

from __future__ import annotations

import collections
import itertools
import json
import os
import subprocess
import threading
import time
from typing import Any, Callable

from .cli_job import KILL_AFTER_SECONDS, STDERR_TAIL_LINES, CliJob, popen_options
from .cli_result import BuildResult, cancelled_result, parse_result

NEEDS_EXPORT = "needs_export"  # the server's error code: run `character build`


class Server:
    """One `character serve` process. `send` a request; read its `answer`."""

    def __init__(self, program: str, data_p4k: str = "", popen: Callable[..., Any] = subprocess.Popen) -> None:
        self.key = (program, data_p4k)
        args = [program, "character", "serve"] + ([f"--p4k={data_p4k}"] if data_p4k else [])
        options = dict(popen_options(), stdin=subprocess.PIPE, cwd=os.path.dirname(program) or None)
        self._process = popen(args, **options)
        self._ids = itertools.count(1)
        self._answers: dict[int, dict] = {}
        self._lock = threading.Lock()
        self._stderr: collections.deque[str] = collections.deque(maxlen=STDERR_TAIL_LINES)
        self.ended = False  # stdout closed: no more answers
        for target in (self._read_stdout, self._read_stderr):
            threading.Thread(target=target, daemon=True).start()

    def _read_stdout(self) -> None:
        for raw in iter(self._process.stdout.readline, b""):
            try:
                answer = json.loads(raw.decode("utf-8", errors="replace"))
            except ValueError:
                continue
            if isinstance(answer, dict) and isinstance(answer.get("id"), int):
                with self._lock:
                    self._answers[answer["id"]] = answer
        self._process.stdout.close()
        self.ended = True

    def _read_stderr(self) -> None:
        for raw in iter(self._process.stderr.readline, b""):
            line = raw.decode("utf-8", errors="replace").rstrip()
            if line:
                self._stderr.append(line)
        self._process.stderr.close()

    @property
    def alive(self) -> bool:
        return not self.ended and self._process.poll() is None

    @property
    def last_log_line(self) -> str:
        return self._stderr[-1] if self._stderr else ""

    @property
    def log(self) -> str:
        return "\n".join(self._stderr)

    def send(self, build_args: list[str]) -> int:
        """Send one request (`build_args`: from `build` on); return its id.
        Raises `OSError` when the process does not take it."""
        request_id = next(self._ids)
        line = json.dumps({"id": request_id, "args": build_args}) + "\n"
        self._process.stdin.write(line.encode("utf-8"))
        self._process.stdin.flush()
        return request_id

    def answer(self, request_id: int) -> dict | None:
        """The answer to `request_id` once it came (and forget it), else None."""
        with self._lock:
            return self._answers.pop(request_id, None)

    def close(self) -> None:
        """End the process: closing stdin ends its request loop; terminate it too."""
        try:
            self._process.stdin.close()
        except OSError:
            pass
        if self._process.poll() is None:
            self._process.terminate()
        try:
            self._process.wait(timeout=KILL_AFTER_SECONDS)
        except subprocess.TimeoutExpired:
            self._process.kill()
            self._process.wait()


_server: Server | None = None


def server_for(program: str, data_p4k: str = "", popen: Callable[..., Any] = subprocess.Popen) -> Server:
    """The kept server of `program` and `data_p4k` (a new one when they changed or it ended).
    Raises `OSError` when the program cannot start."""
    global _server
    if _server is not None and (_server.key != (program, data_p4k) or not _server.alive):
        _server.close()
        _server = None
    if _server is None:
        _server = Server(program, data_p4k, popen)
    return _server


def close_server() -> None:
    global _server
    if _server is not None:
        _server.close()
        _server = None


class ServedJob:
    """A `character build` call answered by the server, else by its own process."""

    def __init__(self, args: list[str], server: Server | None,
                 start_cli: Callable[[list[str]], CliJob] = CliJob.start) -> None:
        if args[1:3] != ["character", "build"]:
            raise ValueError("a served call is a `character build` argument list")
        self.args = args
        self.started = time.monotonic()
        self.result: BuildResult | None = None
        self._server = server
        self._start_cli = start_cli
        self._cli: CliJob | None = None
        self._cancelled = False
        self._id: int | None = None
        if server is not None:
            try:
                self._id = server.send(args[2:])
            except OSError:
                self._id = None
        if self._id is None:
            self._cli = start_cli(args)

    @classmethod
    def start(cls, args: list[str], data_p4k: str = "") -> "ServedJob":
        """Start the call on the kept server of `args[0]` (a process when it cannot start)."""
        try:
            server = server_for(args[0], data_p4k)
        except OSError:
            server = None
        return cls(args, server)

    @property
    def served(self) -> bool:
        """The server answers this call (no `character build` process)."""
        return self._cli is None

    @property
    def elapsed(self) -> float:
        return time.monotonic() - self.started

    @property
    def last_log_line(self) -> str:
        if self._cli is not None:
            return self._cli.last_log_line
        return self._server.last_log_line if self._server is not None else ""

    @property
    def log(self) -> str:
        if self._cli is not None:
            return self._cli.log
        return self._server.log if self._server is not None else ""

    @property
    def cancelling(self) -> bool:
        return self._cli.cancelling if self._cli is not None else self._cancelled

    def cancel(self) -> None:
        if self.result is not None:
            return
        if self._cli is not None:
            self._cli.cancel()
        else:
            self._cancelled = True

    def poll(self) -> BuildResult | None:
        """The result once it is there; else None. Never waits."""
        if self.result is not None:
            return self.result
        if self._cli is not None:
            self.result = self._cli.poll()
            return self.result
        answer = self._server.answer(self._id)
        if answer is None:
            if self._server.alive:
                return None
            # The server ended with no answer: one last read, then the process.
            answer = self._server.answer(self._id)
            if answer is None:
                return self._fall_back()
        if self._cancelled:
            self.result = cancelled_result()
        elif any(e.get("code") == NEEDS_EXPORT for e in answer.get("errors") or [] if isinstance(e, dict)):
            return self._fall_back()
        else:
            self.result = parse_result(json.dumps(answer), 0 if answer.get("ok") is True else 1, self._server.log)
        return self.result

    def _fall_back(self) -> BuildResult | None:
        if self._cancelled:
            self.result = cancelled_result()
            return self.result
        try:
            self._cli = self._start_cli(self.args)
        except OSError as exc:
            self.result = BuildResult(ok=False, message=f"The StarBreaker program could not start: {exc.strerror or exc}.")
            return self.result
        return None
