"""The character builder remembers its export folder between Blender sessions (WOR-2044).

Two headless Blender runs share one user config folder (`BLENDER_USER_CONFIG`).
The first sets the export folder of its scene; the second starts a new file and
must show the same folder. Skipped when `BLENDER_BIN` does not name Blender.
A snap Blender has its own `/tmp`: set `TMPDIR` to a folder under your home.
"""

from __future__ import annotations

import os
import subprocess
import sys
import tempfile
import textwrap
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import blender_user_config  # noqa: E402

ADDON_ROOT = Path(__file__).resolve().parents[1]
BLENDER = Path(os.environ.get("BLENDER_BIN", r"C:\Program Files\Blender Foundation\Blender 5.1\blender.exe"))

PROBE = textwrap.dedent(
    """
    import sys
    sys.path.insert(0, sys.argv[sys.argv.index("--") + 1])
    import starbreaker_addon
    from starbreaker_addon.character import state
    starbreaker_addon.register()
    mode, folder = sys.argv[-2:]
    character = state.get(bpy.context.scene)
    if mode == "set":
        character.export_root = folder
    print("EXPORT_ROOT=" + character.export_root)
    """
)


@unittest.skipUnless(BLENDER.is_file(), "Blender is not installed")
class CharacterExportFolderBlenderTests(unittest.TestCase):
    def _run(self, config: Path, probe: Path, mode: str, folder: str) -> str:
        done = subprocess.run(
            [str(BLENDER), "-b", "--factory-startup", "--python-exit-code", "1",
             "--python", str(probe), "--", str(ADDON_ROOT), mode, folder],
            capture_output=True, text=True, env=blender_user_config.env(config), timeout=300,
        )
        self.assertEqual(done.returncode, 0, done.stdout + done.stderr)
        lines = [line for line in done.stdout.splitlines() if line.startswith("EXPORT_ROOT=")]
        self.assertEqual(len(lines), 1, done.stdout + done.stderr)
        return lines[0].partition("=")[2]

    def test_new_session_shows_the_last_export_folder(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            probe = Path(tmp) / "probe.py"
            probe.write_text("import bpy\n" + PROBE)
            config = Path(tmp) / "config"
            folder = str(Path(tmp) / "characters") + os.sep
            os.mkdir(folder)
            self.assertEqual(self._run(config, probe, "set", folder), folder)
            self.assertEqual(self._run(config, probe, "read", ""), folder)


if __name__ == "__main__":
    unittest.main()
