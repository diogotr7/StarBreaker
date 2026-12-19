"""Export System Skies finds the program through the app's link file (WOR-2494, WOR-1674), with `bpy` stubbed.

An add-on that the StarBreaker app installed has empty program preferences and
an `app_link.json` next to it. The character builder reads the program and
`Data.p4k` from that file (`character.operators._prefs`); the sky export must
read them the same way. No process runs here.
"""

from __future__ import annotations

import importlib.util
import json
import sys
import tempfile
import unittest
from pathlib import Path
from types import ModuleType, SimpleNamespace
from unittest.mock import patch

ADDON = Path(__file__).resolve().parents[1] / "starbreaker_addon"
ROOT = "starbreaker_addon"
CHARACTER = ROOT + ".character"


def _exec(name: str, path: Path) -> ModuleType:
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    spec.loader.exec_module(module)
    parent, _, leaf = name.rpartition(".")
    setattr(sys.modules[parent], leaf, module)
    return module


class ExportSkiesAppLinkTests(unittest.TestCase):
    def setUp(self) -> None:
        self._dir = tempfile.TemporaryDirectory()
        folder = Path(self._dir.name)
        self.program = folder / "starbreaker-syn"
        self.program.write_text("synthetic")
        self.p4k = folder / "Data-syn.p4k"
        self.p4k.write_text("synthetic")
        (folder / "app_link.json").write_text(
            json.dumps({"starbreaker_program": str(self.program), "data_p4k": str(self.p4k)}), encoding="utf-8"
        )
        self.prefs = SimpleNamespace(starbreaker_program="", data_p4k="")
        addons = {ROOT: SimpleNamespace(preferences=self.prefs)}

        bpy = ModuleType("bpy")
        props = ModuleType("bpy.props")
        props.IntProperty = props.StringProperty = lambda **kw: kw
        bpy.props = props
        bpy_types = ModuleType("bpy.types")
        bpy_types.Operator = object
        bpy.types = bpy_types
        bpy.path = SimpleNamespace(abspath=lambda p: p)
        bpy.app = SimpleNamespace(timers=SimpleNamespace(is_registered=lambda f: True, register=lambda *a, **k: None))
        self.context = SimpleNamespace(
            preferences=SimpleNamespace(addons=addons),
            window_manager=SimpleNamespace(
                windows=[], event_timer_add=lambda *a, **k: object(), modal_handler_add=lambda op: None
            ),
            window=object(),
        )
        bpy.context = self.context
        root = ModuleType(ROOT)
        root.__path__ = [str(ADDON)]
        character = ModuleType(CHARACTER)
        character.__path__ = [str(ADDON / "character")]
        progress = ModuleType(CHARACTER + ".progress")
        self.package = SimpleNamespace(export_root=folder / "export")
        ui = ModuleType(ROOT + ".ui")
        ui._selected_package = lambda context: self.package
        ui._begin_import_progress = lambda *a, **k: None
        root.character, root.ui, character.progress = character, ui, progress
        self._modules = patch.dict(sys.modules, {
            "bpy": bpy, "bpy.props": props, "bpy.types": bpy_types, ROOT: root, CHARACTER: character,
            progress.__name__: progress, ui.__name__: ui,
        })
        self._modules.start()
        app_link = _exec(CHARACTER + ".app_link", ADDON / "character" / "app_link.py")
        app_link.fill_preferences.__defaults__ = (str(folder),)
        for name in ("cli_command", "cli_result", "cli_job", "cli_server", "operators"):
            _exec(f"{CHARACTER}.{name}", ADDON / "character" / f"{name}.py")
        _exec(ROOT + ".skybox_export_command", ADDON / "skybox_export_command.py")
        self.module = _exec(ROOT + ".skybox_export", ADDON / "skybox_export.py")
        self.started = []
        self.module.CliJob = SimpleNamespace(start=lambda args, parse: self.started.append(args) or object())

    def tearDown(self) -> None:
        self._modules.stop()
        self._dir.cleanup()

    def test_empty_preferences_use_the_app_links_program_and_p4k(self) -> None:
        operator = self.module.STARBREAKER_OT_export_system_skies()
        operator.report = lambda kind, message: self.fail(f"reported {kind}: {message}")
        self.assertEqual(operator.invoke(self.context, None), {"RUNNING_MODAL"})
        self.assertEqual(len(self.started), 1)
        args = self.started[0]
        self.assertEqual(args[0], str(self.program))
        self.assertIn(f"--p4k={self.p4k}", args)
        self.assertEqual(args[-1], str(self.package.export_root))


if __name__ == "__main__":
    unittest.main()
