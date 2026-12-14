"""Area-light refresh resolves authored shadows through exported lamp parents."""

import importlib.util
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
from types import ModuleType, SimpleNamespace
import unittest
from unittest.mock import patch

from starbreaker_addon.manifest import SceneManifest

RUNTIME = Path(__file__).resolve().parents[1] / "starbreaker_addon/runtime"
BLENDER = os.environ.get("BLENDER_BIN") or shutil.which("blender")


def _load_area_lights():
    """Load the real pass without importing Blender's runtime package."""
    package = ModuleType("sb_area_test_runtime")
    package.__path__ = [str(RUNTIME)]
    importer = ModuleType("sb_area_test_runtime.importer")
    importer.__path__ = [str(RUNTIME / "importer")]
    constants = ModuleType("sb_area_test_runtime.constants")
    for name in ("PROP_AREA_EMPTY_RECEIVER", "PROP_AREA_LIGHT_REPORT", "PROP_AREA_LIGHT_ROOM", "PROP_AREA_RECEIVERS",
                 "PROP_ENV_PROBE_ID", "PROP_SOURCE_NODE_NAME", "SCENE_AXIS_CONVERSION"):
        setattr(constants, name, name)
    bpy = SimpleNamespace(data=SimpleNamespace(collections=[]))
    modules = {package.__name__: package, importer.__name__: importer,
               constants.__name__: constants, "bpy": bpy, "mathutils": ModuleType("mathutils")}
    with patch.dict(sys.modules, modules):
        spec = importlib.util.spec_from_file_location(
            importer.__name__ + ".area_lights", RUNTIME / "importer/area_lights.py")
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
    return module


class _Object(dict):
    __eq__ = object.__eq__
    __hash__ = object.__hash__

    def __init__(self, name, kind="EMPTY", parent=None):
        super().__init__()
        self.name, self.type, self.parent = name, kind, parent
        self.children_recursive = []

    def __bool__(self):
        return True


class AreaLightRefreshTests(unittest.TestCase):
    def test_entity_lamp_under_interior_anchor_gets_its_authored_shadow(self):
        module = _load_area_lights()
        scene = SceneManifest.from_value({
            "root_entity": {"lights": [{"name": "navigation", "shadow_casting": False}]},
            "interiors": [{"name": "container", "lights": [{"name": "ceiling", "shadow_casting": True}]}],
        })
        root = _Object("package")
        anchor = _Object("interior", parent=root)
        helper = _Object("helper", parent=anchor)
        lamps = []
        for name in ("navigation", "ceiling"):
            lamp = _Object(name + ".001", "LIGHT", helper)
            lamp[module.PROP_SOURCE_NODE_NAME] = name
            lamp.data = SimpleNamespace(use_shadow=True)
            lamps.append(lamp)
        root.children_recursive = [anchor, helper, *lamps]

        class Importer(module.AreaLightsMixin):
            def _interior_anchor(self, objects, index, interior):
                return anchor

        importer = Importer()
        importer.package_root = root
        importer.package = SimpleNamespace(scene=scene)
        importer.context = SimpleNamespace()
        report = importer.apply_area_lights()
        self.assertFalse(lamps[0].data.use_shadow)
        self.assertTrue(lamps[1].data.use_shadow)
        self.assertEqual((report["shadow_on"], report["shadow_off"]), (1, 1))


@unittest.skipUnless(BLENDER and Path(BLENDER).is_file(), "requires Blender (set BLENDER_BIN)")
class AreaLightCyclesTests(unittest.TestCase):
    def test_empty_room_lamp_does_not_light_other_meshes(self):
        self._run_probe("empty")

    def test_missing_room_data_keeps_shadows_and_excludes_unrelated_geometry(self):
        self._run_probe("missing")

    def test_repeated_room_placements_have_independent_receivers(self):
        self._run_probe("placements")

    def test_package_replacement_removes_receivers_and_empty_markers(self):
        self._run_probe("replace")

    def test_receiver_sets_stay_within_cycles_light_linking_limit(self):
        self._run_probe("limit")

    def _run_probe(self, scenario):
        probe = Path(__file__).with_name("area_lights_blender_probe.py")
        with tempfile.TemporaryDirectory() as directory:
            run = subprocess.run(
                [BLENDER, "-b", "--factory-startup", "--threads", "2", "--python-exit-code", "1",
                 "--python", str(probe), "--", directory, scenario],
                capture_output=True, text=True, timeout=90,
            )
        self.assertEqual(run.returncode, 0, run.stdout[-3000:] + run.stderr[-3000:])
        # Past its limit Cycles drops sets silently except for this console line.
        self.assertNotIn("Maximum number of light linking", run.stdout + run.stderr)


if __name__ == "__main__":
    unittest.main()
