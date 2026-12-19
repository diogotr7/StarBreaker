"""Which view a System Sky choice meters (WOR-2591), with a stub bpy.

``expose_view`` meters the context's 3D viewport, else the screen's first one, else the
scene camera; with none of them it meters nothing. The rendering itself is covered by
``test_system_sky_exposure_blender.py``.
"""

import importlib
from pathlib import Path
import sys
from types import ModuleType, SimpleNamespace
import unittest

ADDON = Path(__file__).resolve().parents[1] / "starbreaker_addon"
PKG = "sb_system_sky_exposure_addon"


def _load():
    addon = ModuleType(PKG)
    addon.__path__ = [str(ADDON)]
    runtime = ModuleType(PKG + ".runtime")  # skip runtime/__init__ (bpy-heavy)
    runtime.__path__ = [str(ADDON / "runtime")]
    sys.modules[PKG] = addon
    sys.modules[runtime.__name__] = runtime
    sys.modules.setdefault("bpy", ModuleType("bpy"))
    if "mathutils" not in sys.modules:  # runtime/constants builds two axis constants
        mathutils = ModuleType("mathutils")
        mathutils.Matrix = type("Matrix", (tuple,), {"inverted": lambda self: self})
        mathutils.Quaternion = tuple
        sys.modules["mathutils"] = mathutils
    return importlib.import_module(PKG + ".runtime.view_exposure")


VE = _load()


def _area(kind, perspective="PERSP"):
    region_3d = SimpleNamespace(view_perspective=perspective, view_matrix=SimpleNamespace(copy=lambda: "M"))
    space = SimpleNamespace(region_3d=region_3d, lens=50.0, clip_start=0.1, clip_end=1000.0)
    region = SimpleNamespace(type="WINDOW", width=800, height=450)
    return SimpleNamespace(type=kind, regions=[SimpleNamespace(type="HEADER"), region],
                           spaces=SimpleNamespace(active=space))


def _context(areas, area=None, camera="Camera"):
    return SimpleNamespace(area=area, screen=SimpleNamespace(areas=areas) if areas is not None else None,
                           scene=SimpleNamespace(camera=camera))


class ExposeViewTests(unittest.TestCase):
    def setUp(self):
        self.metered, self.applied = [], []
        self._saved = VE.meter_view, VE.apply_view_exposure
        VE.meter_view = lambda scene, frame: self.metered.append(frame) or SimpleNamespace(metering="m")
        VE.apply_view_exposure = lambda scene, metering: self.applied.append(metering)

    def tearDown(self):
        VE.meter_view, VE.apply_view_exposure = self._saved

    def test_properties_editor_meters_the_screens_3d_viewport(self):
        viewport = _area("VIEW_3D")
        VE.expose_view(_context([_area("PROPERTIES"), viewport], area=_area("PROPERTIES")))
        self.assertEqual(len(self.metered), 1)
        self.assertEqual((self.metered[0].width, self.metered[0].lens), (800, 50.0))
        self.assertEqual(self.applied, ["m"])

    def test_camera_view_meters_the_scene_camera(self):
        VE.expose_view(_context([_area("VIEW_3D", "CAMERA")]))
        self.assertEqual(self.metered, [None])

    def test_background_run_meters_the_scene_camera(self):
        VE.expose_view(_context(None))
        self.assertEqual((self.metered, self.applied), ([None], ["m"]))

    def test_nothing_to_meter_changes_nothing(self):
        self.assertIsNone(VE.expose_view(_context([_area("VIEW_3D", "ORTHO")], camera=None)))
        self.assertEqual((self.metered, self.applied), ([], []))


if __name__ == "__main__":
    unittest.main()
