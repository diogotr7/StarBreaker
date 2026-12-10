"""The character build operators in headless Blender, with a fake `starbreaker` program.

Runs `character_cli_blender_probe.py` when `BLENDER_BIN` names Blender (else
skipped). A snap Blender has its own `/tmp`: set `TMPDIR` to a folder under
your home, or Blender cannot see the fake program.
"""

from __future__ import annotations

import json
import os
import stat
import subprocess
import sys
import tempfile
import textwrap
import unittest
from pathlib import Path

ADDON_ROOT = Path(__file__).resolve().parents[1]
PROBE = Path(__file__).with_name("character_cli_blender_probe.py")
BLENDER = Path(os.environ.get("BLENDER_BIN", r"C:\Program Files\Blender Foundation\Blender 5.1\blender.exe"))

# Fake `character build`: "--package=Slow" waits for Cancel; any other name
# answers with a result that echoes the arguments.
FAKE = textwrap.dedent(
    """
    import json, sys, time
    if "--package=Slow" in sys.argv:
        print("loading Data.p4k", file=sys.stderr, flush=True)
        time.sleep(60)
    print("export done", file=sys.stderr)
    print(json.dumps({"schema": "starbreaker.character_build", "version": 1, "ok": True,
                      "package": "Me", "scene": "Packages/Me_LOD0_TEX0/scene.json",
                      "created": True, "files": {"written": sys.argv[1:], "kept": []},
                      "errors": []}))
    """
)


@unittest.skipUnless(BLENDER.is_file(), "Blender is not installed")
class CharacterCliBlenderTests(unittest.TestCase):
    def test_operators_start_poll_cancel_and_report(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            fake = Path(tmp) / "starbreaker"
            fake.write_text(f"#!{sys.executable}\n{FAKE}")
            fake.chmod(fake.stat().st_mode | stat.S_IXUSR)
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
