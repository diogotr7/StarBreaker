"""The link to the `starbreaker` program (character builder step X2a), without Blender.

A fake program (a Python script) stands in for `starbreaker character build`:
the tests check the argument list (no shell), the JSON result, the plain fault
messages, a usage error, a crash with no result, and Cancel.
"""

from __future__ import annotations

import json
import os
import re
import subprocess
import sys
import tempfile
import textwrap
import time
import unittest
from pathlib import Path
from unittest import mock

ADDON_ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ADDON_ROOT))

from starbreaker_addon.character import cli_command, cli_job, cli_result  # noqa: E402

SCHEMA = cli_result.RESULT_SCHEMA
_FAKE_DIRS: list[tempfile.TemporaryDirectory] = []


def tearDownModule() -> None:
    for directory in _FAKE_DIRS:
        directory.cleanup()


def _result(**overrides) -> dict:
    value = {
        "schema": SCHEMA, "version": cli_result.RESULT_VERSION, "ok": True, "export_root": "root", "package": "Me",
        "scene": "Packages/Me_LOD0_TEX0/scene.json", "created": True, "build": {},
        "files": {"written": ["a", "b"], "kept": []}, "worn": [], "attached": [],
        "not_worn": [], "errors": [],
    }
    value.update(overrides)
    return value


class FakeProgram:
    """Write a Python script whose body is `body`; `command` runs it.

    The command starts the interpreter itself, not the script: Windows cannot
    start a `#!` script, and it is still one process, so Cancel ends it.
    """

    def __init__(self, body: str) -> None:
        self.dir = tempfile.TemporaryDirectory()
        _FAKE_DIRS.append(self.dir)
        script = Path(self.dir.name) / "fake_starbreaker.py"
        script.write_text("import json, sys, time\n" + textwrap.dedent(body))
        self.path = str(script)
        self.command = [sys.executable, self.path]

    def run(self, args: list[str], timeout: float = 20.0) -> cli_result.BuildResult:
        job = cli_job.CliJob.start([*self.command, *args])
        deadline = time.monotonic() + timeout
        while (result := job.poll()) is None:
            if time.monotonic() > deadline:
                job.cancel()
                raise AssertionError("fake program did not end")
            time.sleep(0.02)
        return result


class ArgumentTests(unittest.TestCase):
    def test_argument_list_for_a_file(self) -> None:
        args = cli_command.build_arguments("sb", "/x/root", "Me", chf="/x/a b;rm -rf.chf", texture_mip=2)
        self.assertEqual(
            args,
            ["sb", "character", "build", "--package=Me", "--chf=/x/a b;rm -rf.chf",
             "--texture-mip=2", "--json", "--", "/x/root"],
        )

    def test_argument_list_for_a_gender_and_p4k(self) -> None:
        args = cli_command.build_arguments("sb", "-root", "Me_2", gender="female", data_p4k="/g/Data.p4k")
        self.assertEqual(args[3:], ["--package=Me_2", "--gender=female", "--texture-mip=0",
                                    "--p4k=/g/Data.p4k", "--json", "--", "-root"])

    def test_outfit_request_lists_each_piece(self) -> None:
        args = cli_command.build_arguments("sb", "/root", "Me", gender="male", wear=["suit", "-arms"], outfit=True)
        self.assertEqual(args[3:], ["--package=Me", "--gender=male", "--texture-mip=0",
                                    "--wear=suit", "--wear=-arms", "--outfit", "--json", "--", "/root"])

    def test_items_go_on_ports_with_attach(self) -> None:
        args = cli_command.build_arguments("sb", "/root", "Me", gender="male", wear=["suit"], outfit=True,
                                           attach=["back=rifle", "a/b/mag=-mag"])
        self.assertEqual(args[3:], ["--package=Me", "--gender=male", "--texture-mip=0", "--wear=suit",
                                    "--attach=back=rifle", "--attach=a/b/mag=-mag", "--outfit", "--json", "--", "/root"])
        with self.assertRaises(cli_command.InvalidRequest):
            cli_command.build_arguments("sb", "/root", "Me", gender="male", attach=["rifle"])

    def test_a_text_that_no_program_can_take_is_refused(self) -> None:
        def arguments(name: str) -> list[str]:
            return cli_command.build_arguments("sb", "/root", "Me", gender="male", wear=[name])

        with self.assertRaises(cli_command.InvalidRequest):
            arguments("a\0b")
        if sys.platform == "win32":  # an argument is UTF-16 there, and a file name can hold half a pair
            self.assertIn("--wear=\ud800", arguments("\ud800"))
        else:
            with self.assertRaises(cli_command.InvalidRequest):
                arguments("\ud800")

    def test_face_choices_go_with_choices_and_each_style(self) -> None:
        args = cli_command.build_arguments("sb", "/root", "Me", gender="male", choices="selected",
                                           styles=["style_a", "-style_b"])
        self.assertEqual(args[3:], ["--package=Me", "--gender=male", "--texture-mip=0", "--choices=selected",
                                    "--style=style_a", "--style=-style_b", "--json", "--", "/root"])
        args = cli_command.build_arguments("sb", "/root", "Me", gender="male", choices="all")
        self.assertIn("--choices=all", args)
        self.assertFalse(any(a.startswith("--style") for a in args))
        with self.assertRaises(cli_command.InvalidRequest):
            cli_command.build_arguments("sb", "/root", "Me", gender="male", choices="some")

    def test_the_choices_estimate_request(self) -> None:
        args = cli_command.choices_arguments("sb", chf="/x/Me.chf", data_p4k="/g/Data.p4k", choices="selected",
                                             styles=["style_a"])
        self.assertEqual(args, ["sb", "character", "choices", "--chf=/x/Me.chf", "--p4k=/g/Data.p4k",
                                "--choices=selected", "--style=style_a"])
        args = cli_command.choices_arguments("sb", gender="female", choices="all")
        self.assertEqual(args, ["sb", "character", "choices", "--gender=female", "--choices=all"])
        with self.assertRaises(cli_command.InvalidRequest):
            cli_command.choices_arguments("sb", choices="all")

    def test_the_style_list_is_comma_separated(self) -> None:
        self.assertEqual(cli_command.style_list(" style_a, ,style_b ,style_a"), ["style_a", "style_b"])
        self.assertEqual(cli_command.style_list(""), [])

    def test_refused_requests(self) -> None:
        for kwargs in (
            dict(package="Me Two", gender="male"),
            dict(package="Mé", gender="male"),
            dict(package="", gender="male"),
            dict(package="Me"),
            dict(package="Me", gender="male", chf="a.chf"),
            dict(package="Me", gender="other"),
        ):
            with self.subTest(kwargs=kwargs), self.assertRaises(cli_command.InvalidRequest):
                cli_command.build_arguments("sb", "/root", **kwargs)
        with self.assertRaises(cli_command.InvalidRequest):
            cli_command.build_arguments("sb", "", "Me", gender="male")


class FindProgramTests(unittest.TestCase):
    def test_configured_path_must_exist(self) -> None:
        with self.assertRaises(cli_command.ProgramNotFound) as ctx:
            cli_command.find_program("/no/such/starbreaker", "/usr/bin", is_program=lambda _p: True)
        self.assertIn("/no/such/starbreaker", str(ctx.exception))
        self.assertIn("Preferences", str(ctx.exception))

    def test_empty_preference_searches_path(self) -> None:
        with tempfile.TemporaryDirectory() as folder:
            windows = sys.platform == "win32"
            program = Path(folder) / ("starbreaker.exe" if windows else "starbreaker")
            program.write_text("synthetic")
            if not windows:  # Windows has no execute bit: there `.exe` makes it a program
                with self.assertRaises(cli_command.ProgramNotFound):  # not a program yet
                    cli_command.find_program("  ", folder)
                program.chmod(0o755)
            search_path = os.pathsep.join([str(Path(folder) / "none"), folder])
            self.assertEqual(cli_command.find_program("  ", search_path), str(program))
            with mock.patch.dict(os.environ, {"PATH": folder}):
                self.assertEqual(cli_command.find_program(""), str(program))

    def test_configured_file_is_used(self) -> None:
        with tempfile.NamedTemporaryFile() as f:
            self.assertEqual(cli_command.find_program(f.name, ""), f.name)

    def test_the_search_uses_only_full_paths(self) -> None:
        def search(path: str, windows: bool) -> list[str]:
            looked = []
            with self.assertRaises(cli_command.ProgramNotFound):
                cli_command.find_program("", path, windows=windows, is_program=looked.append)
            return looked

        self.assertEqual(search(r";.;bin;\bin;C:bin;C:\Good;\\nas\tools", True),
                         [r"C:\Good\starbreaker.exe", r"\\nas\tools\starbreaker.exe"])
        self.assertEqual(search("", True), [])
        self.assertEqual(search(":.:bin:/good", False), ["/good/starbreaker"])
        self.assertEqual(
            cli_command.find_program("", r".;C:\Good", windows=True, is_program=lambda _p: True), r"C:\Good\starbreaker.exe")

    def test_a_relative_path_is_not_used(self) -> None:
        with tempfile.TemporaryDirectory() as folder:
            (Path(folder) / "starbreaker").write_text("synthetic")
            (Path(folder) / "starbreaker").chmod(0o755)
            before = os.getcwd()
            os.chdir(folder)
            try:
                for configured in ("", "starbreaker", "./starbreaker", "//starbreaker", " //starbreaker"):
                    with self.assertRaises(cli_command.ProgramNotFound, msg=configured):
                        cli_command.find_program(configured, ":.")
            finally:
                os.chdir(before)

    def test_a_preference_must_be_a_full_path(self) -> None:
        for configured in ("//starbreaker.exe", "starbreaker.exe", r"\starbreaker.exe", "C:starbreaker.exe"):
            with self.assertRaises(cli_command.ProgramNotFound) as ctx:
                cli_command.find_program(configured, r"C:\Good", windows=True, is_program=lambda _p: True)
            self.assertIn("not a full path", str(ctx.exception))

    def test_each_caller_gives_the_preference_as_it_is_stored(self) -> None:
        calls = [line.strip() for path in (ADDON_ROOT / "starbreaker_addon").rglob("*.py")
                 for line in path.read_text(encoding="utf-8").splitlines() if "= find_program(" in line]
        self.assertEqual(len(calls), 4)
        self.assertEqual([line for line in calls if "abspath" in line], [])


class ShipAgainTests(unittest.TestCase):
    """`entity export-again` (WOR-4575)."""

    def test_arguments(self) -> None:
        args = cli_command.ship_again_arguments("sb", "/out", "Packages/A B/scene.json", data_p4k="/g/Data.p4k")
        self.assertEqual(args, ["sb", "entity", "export-again", "--p4k=/g/Data.p4k", "--", "/out", "Packages/A B/scene.json"])
        with self.assertRaises(cli_command.InvalidRequest):
            cli_command.ship_again_arguments("sb", "/out", "Packages/a\0b/scene.json")

    def test_result(self) -> None:
        data = {"schema": cli_result.SHIP_SCHEMA, "version": cli_result.SHIP_VERSION, "ok": True,
                "scene": "Packages/A/scene.json", "files": {"written": ["a", "b"]}, "errors": []}
        result = cli_result.parse_ship_result(json.dumps(data), 0)
        self.assertEqual((result.ok, result.scene), (True, "Packages/A/scene.json"))
        self.assertIn("2 files", result.message)
        self.assertFalse(cli_result.parse_ship_result(json.dumps(_result()), 0).ok, "the result of a character")

    def test_version_and_schema_are_the_programs(self) -> None:
        source = (ADDON_ROOT.parent / "cli" / "src" / "entity_export_again.rs").read_text(encoding="utf-8")
        self.assertIn(f"const RESULT_VERSION: u32 = {cli_result.SHIP_VERSION};", source)
        self.assertIn(f'"schema": "{cli_result.SHIP_SCHEMA}"', source)


class PopenOptionTests(unittest.TestCase):
    def test_no_shell_and_no_console_window_on_windows(self) -> None:
        windows = cli_job.popen_options("win32")
        self.assertFalse(windows["shell"])
        self.assertEqual(windows["creationflags"], 0x08000000)  # CREATE_NO_WINDOW
        self.assertIs(windows["stdin"], subprocess.DEVNULL)
        linux = cli_job.popen_options("linux")
        self.assertFalse(linux["shell"])
        self.assertNotIn("creationflags", linux)

    def test_the_program_runs_in_its_own_folder(self) -> None:
        # The interpreter is the program: Windows cannot start a `#!` script.
        folder = os.path.dirname(sys.executable)
        self.assertFalse(os.path.samefile(folder, os.getcwd()))
        job = cli_job.CliJob.start([sys.executable, "-c", "import os, sys; print(os.getcwd(), file=sys.stderr)"])
        while job.poll() is None:
            time.sleep(0.02)
        self.assertTrue(os.path.samefile(job.last_log_line, folder), job.last_log_line)

    def test_start_refuses_a_string(self) -> None:
        with self.assertRaises(TypeError):
            cli_job.CliJob.start("starbreaker character build")  # type: ignore[arg-type]


class ResultTests(unittest.TestCase):
    def test_success(self) -> None:
        r = cli_result.parse_result(json.dumps(_result()), 0)
        self.assertTrue(r.ok)
        self.assertEqual(r.scene, "Packages/Me_LOD0_TEX0/scene.json")
        self.assertIn("2 files", r.message)

    def test_error_gives_the_message_only(self) -> None:
        r = cli_result.parse_result(json.dumps(_result(
            ok=False, scene=None,
            errors=[{"code": "package_conflict", "message": "Package Me exists with other options (gender)."}],
        )), 1)
        self.assertFalse(r.ok)
        self.assertEqual(
            r.message, "The character exists with other options: Package Me exists with other options (gender)."
        )

    def test_unknown_code_keeps_the_message(self) -> None:
        r = cli_result.parse_result(json.dumps(_result(ok=False, errors=[{"code": "new", "message": "Odd."}])), 1)
        self.assertEqual(r.message, "Odd.")

    def test_other_version_is_refused(self) -> None:
        old = cli_result.RESULT_VERSION - 1
        r = cli_result.parse_result(json.dumps(_result(version=old)), 0)
        self.assertFalse(r.ok)
        self.assertIn(f"version {old}", r.message)

    def test_version_is_the_programs(self) -> None:
        """The add-on reads the result version that the CLI writes (cli/src/character.rs)."""
        source = (ADDON_ROOT.parent / "cli" / "src" / "character.rs").read_text(encoding="utf-8")
        match = re.search(r"const RESULT_VERSION: u32 = (\d+);", source)
        self.assertIsNotNone(match)
        self.assertEqual(cli_result.RESULT_VERSION, int(match.group(1)))

    def test_usage_error_names_the_clap_line(self) -> None:
        stderr = "error: unexpected argument '--wear' found\n\nUsage: starbreaker character build ...\n"
        r = cli_result.parse_result("", 2, stderr)
        self.assertFalse(r.ok)
        self.assertIn("unexpected argument '--wear'", r.message)

    def test_crash_shows_no_stack_trace(self) -> None:
        stderr = "thread 'main' panicked at src/x.rs:1:1:\nboom\nstack backtrace:\n  0: rust_begin_unwind\n"
        r = cli_result.parse_result("", 101, stderr)
        self.assertFalse(r.ok)
        self.assertIn("exit code 101", r.message)
        self.assertNotIn("panicked", r.message)
        self.assertNotIn("backtrace", r.message)


class JobTests(unittest.TestCase):
    def test_round_trip_passes_arguments_verbatim(self) -> None:
        fake = FakeProgram(
            f"""
            print("loading Data.p4k", file=sys.stderr)
            print(json.dumps({{"schema": {SCHEMA!r}, "version": {cli_result.RESULT_VERSION}, "ok": True, "package": "Me",
                              "scene": "s", "created": True, "files": {{"written": sys.argv[1:]}},
                              "errors": []}}))
            """
        )
        args = cli_command.build_arguments(fake.path, "/r o;ot", "Me", chf="$(x) `y`.chf")
        job = cli_job.CliJob.start([sys.executable, *args])
        while (result := job.poll()) is None:
            time.sleep(0.02)
        self.assertTrue(result.ok, result.message)
        self.assertEqual(result.data["files"]["written"], args[1:])
        self.assertEqual(job.last_log_line, "loading Data.p4k")

    def test_large_output_does_not_block(self) -> None:
        # More than a pipe buffer on both streams before the result.
        fake = FakeProgram(
            f"""
            for i in range(20000):
                print("log line", i, file=sys.stderr)
            print(json.dumps({{"schema": {SCHEMA!r}, "version": {cli_result.RESULT_VERSION}, "ok": True, "package": "Me",
                              "files": {{"written": ["f" * 100] * 5000}}, "errors": []}}))
            """
        )
        result = fake.run([])
        self.assertTrue(result.ok, result.message)
        self.assertEqual(len(result.data["files"]["written"]), 5000)

    def test_error_result_and_exit_code_1(self) -> None:
        fake = FakeProgram(
            f"""
            print(json.dumps({{"schema": {SCHEMA!r}, "version": {cli_result.RESULT_VERSION}, "ok": False,
                              "errors": [{{"code": "game_data", "message": "Data.p4k was not found."}}]}}))
            sys.exit(1)
            """
        )
        result = fake.run([])
        self.assertFalse(result.ok)
        self.assertEqual(result.message, "StarBreaker could not read the game data: Data.p4k was not found.")

    def test_crash(self) -> None:
        fake = FakeProgram("print('Traceback (most recent call last):', file=sys.stderr); sys.exit(3)\n")
        result = fake.run([])
        self.assertFalse(result.ok)
        self.assertIn("exit code 3", result.message)
        self.assertNotIn("Traceback", result.message)

    def test_cancel_ends_the_process(self) -> None:
        fake = FakeProgram("print('working', file=sys.stderr, flush=True)\ntime.sleep(60)\n")
        job = cli_job.CliJob.start(fake.command)
        time.sleep(0.2)
        self.assertIsNone(job.poll())
        started = time.monotonic()
        job.cancel()
        while (result := job.poll()) is None:
            self.assertLess(time.monotonic() - started, 10)
            time.sleep(0.02)
        self.assertTrue(result.cancelled)
        self.assertFalse(result.ok)
        self.assertIsNotNone(job._process.returncode)

    def test_cancel_kills_a_process_that_ignores_terminate(self) -> None:
        if os.name == "nt":
            self.skipTest("terminate is already a kill on Windows")
        fake = FakeProgram(
            "import signal\nsignal.signal(signal.SIGTERM, signal.SIG_IGN)\n"
            "print('ready', file=sys.stderr, flush=True)\ntime.sleep(60)\n"
        )
        job = cli_job.CliJob.start(fake.command)
        while job.last_log_line != "ready":
            time.sleep(0.02)
        job.cancel()
        started = time.monotonic()
        while (result := job.poll()) is None:
            self.assertLess(time.monotonic() - started, cli_job.KILL_AFTER_SECONDS + 5)
            time.sleep(0.05)
        self.assertTrue(result.cancelled)


if __name__ == "__main__":
    unittest.main()
