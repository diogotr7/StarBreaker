"""The character build operators in headless Blender, with a fake `starbreaker` program.

Runs `character_cli_blender_probe.py` when `BLENDER_BIN` names Blender and
`rustc` is on `PATH` (else skipped): the test compiles the fake program
(`fake_starbreaker.rs`). A snap Blender has its own `/tmp`: set `TMPDIR` to a
folder under your home, or Blender cannot see the fake program.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

ADDON_ROOT = Path(__file__).resolve().parents[1]
PROBE = Path(__file__).with_name("character_cli_blender_probe.py")
BLENDER = Path(os.environ.get("BLENDER_BIN", r"C:\Program Files\Blender Foundation\Blender 5.1\blender.exe"))

# Fake `character build` (`fake_starbreaker.rs`): a native program on every
# platform, as the real `starbreaker` is. "--package=Slow" waits for Cancel; any
# other name answers with a result that echoes the arguments.
FAKE_SOURCE = Path(__file__).with_name("fake_starbreaker.rs")
RUSTC = shutil.which("rustc")


def build_fake(folder: Path) -> Path:
    """Compile the fake program into `folder`; return its path."""
    program = folder / ("starbreaker.exe" if os.name == "nt" else "starbreaker")
    subprocess.run([RUSTC, str(FAKE_SOURCE), "-o", str(program)], check=True, timeout=300)
    return program


@unittest.skipUnless(BLENDER.is_file(), "Blender is not installed")
@unittest.skipUnless(RUSTC, "rustc is not on PATH: it builds the fake starbreaker program")
class CharacterCliBlenderTests(unittest.TestCase):
    def test_operators_start_poll_cancel_and_report(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            fake = build_fake(Path(tmp))
            done = subprocess.run(
                [str(BLENDER), "-b", "--factory-startup", "--python-exit-code", "1",
                 "--python", str(PROBE), "--", str(fake), tmp],
                capture_output=True, text=True, timeout=300,
            )
        output = done.stdout[-3000:] + done.stderr[-3000:]
        line = next((r for r in done.stdout.splitlines() if r.startswith("RESULT ")), None)
        self.assertIsNotNone(line, output)
        out = json.loads(line[len("RESULT "):])

        self.assertEqual(out["start"], "FINISHED")
        self.assertTrue(out["running_after_start"])
        self.assertIn("running already", out["second_while_running"])
        self.assertFalse(out["done"]["running"])
        self.assertEqual(out["done"]["result"]["scene"], "Packages/Me_LOD0_TEX0/scene.json")
        self.assertEqual(
            out["done"]["result"]["files"]["written"],
            ["character", "build", "--package=Me", "--gender=male", "--texture-mip=0", "--json", "--", tmp],
        )
        self.assertIn("Made the character Me", out["done"]["status"])

        self.assertEqual(out["slow_start"], "FINISHED")
        self.assertEqual(out["cancelled"]["status"], "Cancelled.")
        self.assertIsNone(out["cancelled"]["result"])
        self.assertFalse(out["cancelled"]["running"])

        self.assertIn("cannot be used", out["bad_name"])
        self.assertIn("was not found", out["missing_program"])
        self.assertIn("Preferences", out["missing_status"])


if __name__ == "__main__":
    unittest.main()
