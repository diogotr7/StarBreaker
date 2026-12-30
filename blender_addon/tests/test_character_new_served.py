"""A new-character call goes to the kept `character serve` first (WOR-2045), with `bpy` stubbed.

"New male" / "New female" / "Load .chf" for a package that the export root
already holds needs no export: the server answers it in about 0.2 s, where a
`character build` process loads `Data.p4k` and DataCore again (about 3 s).
A package that is not there yet gets `needs_export` from the server, and
`ServedJob` runs `character build` (tested in `test_character_cli_server.py`).
No process runs here.
"""

from __future__ import annotations

import importlib.util
import os
import sys
import unittest
from pathlib import Path
from types import ModuleType, SimpleNamespace
from unittest.mock import patch

ADDON = Path(__file__).resolve().parents[1] / "starbreaker_addon"
CHARACTER = ADDON / "character"
PACKAGE = "starbreaker_addon.character"


def _load_operators():
    bpy = ModuleType("bpy")
    props = ModuleType("bpy.props")
    props.IntProperty = props.StringProperty = lambda **kw: kw
    bpy.props = props
    bpy.types = SimpleNamespace(Operator=object, Context=object, Event=object)
    bpy.path = SimpleNamespace(abspath=lambda p: p)
    bpy.app = SimpleNamespace(timers=SimpleNamespace(is_registered=lambda f: True, register=lambda *a, **k: None))
    bpy.context = SimpleNamespace(window_manager=SimpleNamespace(windows=[]))
    root = ModuleType("starbreaker_addon")
    root.__path__ = [str(ADDON)]
    package = ModuleType(PACKAGE)
    package.__path__ = [str(CHARACTER)]
    progress = ModuleType(f"{PACKAGE}.progress")
    progress.begin = lambda *a, **k: None
    app_link = ModuleType(f"{PACKAGE}.app_link")
    stubs = {"bpy": bpy, "bpy.props": props, root.__name__: root, PACKAGE: package,
             progress.__name__: progress, app_link.__name__: app_link}
    package.progress, package.app_link = progress, app_link
    with patch.dict(sys.modules, stubs):
        for name in ("cli_command", "cli_result", "cli_job", "cli_server", "operators"):
            spec = importlib.util.spec_from_file_location(f"{PACKAGE}.{name}", CHARACTER / f"{name}.py")
            module = importlib.util.module_from_spec(spec)
            sys.modules[spec.name] = module
            spec.loader.exec_module(module)
            setattr(package, name, module)
    return package.operators


class NewCharacterServedTests(unittest.TestCase):
    def setUp(self):
        self.ops = _load_operators()
        self.ops._calls.clear()
        self.ops._prefs = lambda: SimpleNamespace(starbreaker_program="syn_program", data_p4k="syn.p4k")
        self.ops.find_program = lambda configured: configured
        self.served, self.processes = [], []
        self.ops.ServedJob = SimpleNamespace(start=lambda args, p4k: self.served.append((args, p4k)) or object())
        self.ops.CliJob = SimpleNamespace(start=lambda args: self.processes.append(args) or object())

    def tearDown(self):
        self.ops._calls.clear()

    def test_new_character_asks_the_server_first(self):
        message = self.ops.start_build("syn_root", "default_male", gender="male")
        self.assertEqual(message, "")
        self.assertEqual(self.processes, [], "a new character must not start its own `character build` process")
        self.assertEqual(len(self.served), 1)
        args, p4k = self.served[0]
        self.assertEqual(args[1:3], ["character", "build"])
        self.assertIn("--gender=male", args)
        self.assertEqual(p4k, os.path.abspath("syn.p4k"))

    def test_chf_character_asks_the_server_first(self):
        self.assertEqual(self.ops.start_build("syn_root", "syn_face", chf="syn_face.chf"), "")
        self.assertEqual(self.processes, [])
        self.assertIn(f"--chf={os.path.abspath('syn_face.chf')}", self.served[0][0])


if __name__ == "__main__":
    unittest.main()
