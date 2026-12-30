"""The kept `character serve` process (WOR-2002), without Blender.

A fake server (a Python script run by a `popen` stand-in) answers each request
line as the contract says ("Character serve"): with the request's `id`, the
`character build` result, or `needs_export`. A fake `start_cli` records the
`character build` calls the job falls back to.
"""

from __future__ import annotations

import json
import subprocess
import sys
import tempfile
import textwrap
import time
import unittest
from pathlib import Path

ADDON_ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ADDON_ROOT))

from starbreaker_addon.character import cli_result, cli_server  # noqa: E402

# Answers: a request with `--wear=new` needs an export; `--wear=slow` waits;
# `--wear=die` ends the server with no answer; any other answers ok.
FAKE_SERVER = textwrap.dedent(
    """
    import json, sys, time
    assert sys.argv[1:3] == ["character", "serve"], sys.argv
    print("character serve: ready", file=sys.stderr, flush=True)
    for line in sys.stdin:
        request = json.loads(line)
        args = request["args"]
        if "--wear=die" in args:
            sys.exit(3)
        if "--wear=slow" in args:
            time.sleep(0.5)
        result = {"schema": "starbreaker.character_build", "version": VERSION, "id": request["id"],
                  "package": "Me", "scene": "Packages/Me/scene.json", "created": False,
                  "files": {"written": [], "kept": []}, "args": args}
        if "--wear=new" in args:
            result.update(ok=False, errors=[{"code": "needs_export", "message": "export"}])
        else:
            result.update(ok=True, errors=[])
        print(json.dumps(result), flush=True)
    """
).replace("VERSION", str(cli_result.RESULT_VERSION))


class FakeCli:
    """Stands in for `CliJob`: records its arguments, gives an ok result at once."""

    def __init__(self, args: list[str]) -> None:
        self.args = args
        self.cancelled = False
        self.last_log_line = "cli"
        self.log = "cli"
        self.cancelling = False

    def cancel(self) -> None:
        self.cancelled = True

    def poll(self):
        if self.cancelled:
            return cli_result.cancelled_result()
        return cli_result.BuildResult(ok=True, message="built", data={"from": "cli"})


def _args(*wear: str) -> list[str]:
    return ["starbreaker", "character", "build", "--package=Me", "--gender=male", *[f"--wear={w}" for w in wear],
            "--outfit", "--json", "--", "root"]


def _wait(job, seconds: float = 10.0):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        result = job.poll()
        if result is not None:
            return result
        time.sleep(0.02)
    raise AssertionError("no result")


class ServerTests(unittest.TestCase):
    def setUp(self) -> None:
        self._dir = tempfile.TemporaryDirectory()
        self.script = Path(self._dir.name) / "fake_serve.py"
        self.script.write_text(FAKE_SERVER, encoding="utf-8")
        self.started: list[list[str]] = []
        self.folders: list[str | None] = []
        self.cli: list[FakeCli] = []

    def tearDown(self) -> None:
        cli_server.close_server()
        self._dir.cleanup()

    def popen(self, args, **options):
        self.started.append(list(args))
        self.folders.append(options.pop("cwd"))
        return subprocess.Popen([sys.executable, str(self.script), *args[1:]], **options)

    def start_cli(self, args):
        job = FakeCli(args)
        self.cli.append(job)
        return job

    def server(self, data_p4k: str = "") -> cli_server.Server:
        return cli_server.server_for("starbreaker", data_p4k, self.popen)

    def test_the_server_answers_with_the_build_result(self) -> None:
        job = cli_server.ServedJob(_args("a"), self.server("D.p4k"), self.start_cli)
        result = _wait(job)
        self.assertTrue(result.ok, result.message)
        self.assertTrue(job.served)
        self.assertEqual(self.cli, [])
        # The request is the `character build` argument list from `build` on.
        self.assertEqual(result.data["args"], _args("a")[2:])
        self.assertEqual(self.started, [["starbreaker", "character", "serve", "--p4k=D.p4k"]])

    def test_the_server_runs_in_the_folder_of_the_program(self) -> None:
        cli_server.server_for("/some/folder/starbreaker", "", self.popen)
        self.assertEqual(self.folders, ["/some/folder"])

    def test_one_server_answers_many_calls(self) -> None:
        jobs = [cli_server.ServedJob(_args(w), self.server(), self.start_cli) for w in ("slow", "a", "b")]
        results = [_wait(job) for job in jobs]
        self.assertTrue(all(r.ok for r in results))
        self.assertEqual([r.data["args"] for r in results], [_args(w)[2:] for w in ("slow", "a", "b")])
        self.assertEqual(len(self.started), 1, "the server stays loaded")

    def test_a_request_that_needs_an_export_runs_character_build(self) -> None:
        job = cli_server.ServedJob(_args("new"), self.server(), self.start_cli)
        result = _wait(job)
        self.assertEqual(result.data, {"from": "cli"})
        self.assertFalse(job.served)
        self.assertEqual([c.args for c in self.cli], [_args("new")], "the same arguments, the program included")

    def test_a_cancel_before_the_answer_drops_it(self) -> None:
        job = cli_server.ServedJob(_args("slow"), self.server(), self.start_cli)
        job.cancel()
        self.assertTrue(job.cancelling)
        self.assertTrue(_wait(job).cancelled)
        # A cancelled call that would need an export starts no process.
        job = cli_server.ServedJob(_args("new"), self.server(), self.start_cli)
        job.cancel()
        self.assertTrue(_wait(job).cancelled)
        self.assertEqual(self.cli, [])

    def test_a_cancel_after_the_fall_back_ends_the_process(self) -> None:
        job = cli_server.ServedJob(_args("new"), self.server(), self.start_cli)
        end = time.monotonic() + 10
        while job.served and time.monotonic() < end:
            self.assertIsNone(job.poll())
            time.sleep(0.02)
        job.cancel()
        self.assertTrue(self.cli[0].cancelled)

    def test_a_server_that_ends_falls_back_and_is_started_again(self) -> None:
        job = cli_server.ServedJob(_args("die"), self.server(), self.start_cli)
        self.assertEqual(_wait(job).data, {"from": "cli"})
        result = _wait(cli_server.ServedJob(_args("a"), self.server(), self.start_cli))
        self.assertTrue(result.ok)
        self.assertEqual(len(self.started), 2)

    def test_other_data_starts_another_server(self) -> None:
        first = self.server("A.p4k")
        self.assertIs(self.server("A.p4k"), first)
        self.assertIsNot(self.server("B.p4k"), first)

    def test_no_server_runs_character_build(self) -> None:
        job = cli_server.ServedJob(_args("a"), None, self.start_cli)
        self.assertEqual(_wait(job).data, {"from": "cli"})

    def test_only_build_calls_are_served(self) -> None:
        with self.assertRaises(ValueError):
            cli_server.ServedJob(["starbreaker", "character", "choices", "--gender=male"], None, self.start_cli)


if __name__ == "__main__":
    unittest.main()
