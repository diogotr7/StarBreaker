"""The launcher of the window probes hides the GPU, gives a display and leaves no process (WOR-4565). No Blender: a stand-in program."""

from __future__ import annotations

import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
from unittest import mock

TESTS = Path(__file__).resolve().parent
sys.path.insert(0, str(TESTS))
import window_probe  # noqa: E402

WINDOW = re.compile(r"redraw_timer|event_simulate\(")

STAND_IN = """#!/usr/bin/env python3
import os, socket, subprocess, sys, time
sys.path.insert(0, {tests!r})
import window_probe
window_probe.require_no_gpu()
with socket.socket(socket.AF_UNIX) as s:
    s.connect("/tmp/.X11-unix/X" + os.environ["DISPLAY"][1:])
assert os.environ["BLENDER_USER_CONFIG"] and not os.environ["WAYLAND_DISPLAY"]
if sys.argv[1] == "hang":
    subprocess.Popen(["sleep", sys.argv[2]])
    time.sleep(60)
sys.exit(int(sys.argv[1]))
"""


def can_run() -> bool:
    if not shutil.which("bwrap") or subprocess.run([*window_probe.BOX, "true"], capture_output=True).returncode:
        return False
    try:
        with window_probe.private_display("64x64"):
            return True
    except (OSError, RuntimeError):
        return False


class GuardTest(unittest.TestCase):
    def test_a_visible_gpu_stops_the_probe(self):
        with mock.patch.object(window_probe, "gpu_devices", return_value=["/dev/nvidia0"]):
            self.assertRaises(SystemExit, window_probe.require_no_gpu)
        with mock.patch.object(window_probe, "gpu_devices", return_value=[]):
            window_probe.require_no_gpu()

    def test_each_window_probe_has_the_guard(self):
        files = [*TESTS.glob("*_screens.py"), *TESTS.glob("*_probe.py"), *(TESTS.parent / "scripts").rglob("*.py")]
        windowed = [f for f in files if WINDOW.search(f.read_text())]
        self.assertGreater(len(windowed), 10)
        self.assertEqual([f.name for f in windowed if "window_probe.require_no_gpu()" not in f.read_text()], [])


class ProgramTest(unittest.TestCase):
    def test_a_snap_command_gives_the_program_in_the_snap(self):
        for given, taken in (("/snap/bin/blender", "/snap/blender/current/blender"), ("/opt/blender/blender", "/opt/blender/blender")):
            with mock.patch.dict(os.environ, BLENDER_BIN=given):
                self.assertEqual(window_probe.blender_program(), taken)


@unittest.skipUnless(can_run(), "needs bwrap and Xvfb")
class LauncherTest(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        program = Path(folder.name) / "blender"
        program.write_text(STAND_IN.format(tests=str(TESTS)))
        program.chmod(0o755)
        patch = mock.patch.dict(os.environ, BLENDER_BIN=str(program))
        patch.start()
        self.addCleanup(patch.stop)

    def test_no_gpu_a_display_and_the_exit_code(self):
        self.assertEqual(window_probe.run(["0"]), 0)
        self.assertEqual(window_probe.run(["7"]), 7)

    def test_a_timeout_ends_every_process(self):
        length = f"61.{os.getpid()}"  # a sleep that only this test has
        self.assertEqual(window_probe.run(["hang", length], timeout=2), window_probe.TIMED_OUT)
        time.sleep(0.5)
        left = subprocess.run(["pgrep", "-fx", f"sleep {re.escape(length)}"], capture_output=True, text=True).stdout
        self.assertEqual(left, "")


if __name__ == "__main__":
    unittest.main()
