"""`armour_ops` starts a waiting outfit change when a call ends (WOR-1923), with `bpy` stubbed.

`outfit_calls.SceneCalls` decides; this checks the glue: a change over the cap
starts no program, and the end of a call (also a failed one, also one whose
result cannot go into the scene) starts one program for the newest desired
outfit. Synthetic blocks (class names `syn_*`); no process runs.
"""

from __future__ import annotations

import importlib.util
import json
import sys
import unittest
from pathlib import Path
from types import ModuleType, SimpleNamespace
from unittest.mock import patch

ADDON = Path(__file__).resolve().parents[1] / "starbreaker_addon"
CHARACTER = ADDON / "character"
PACKAGE = "starbreaker_addon.character"


def _block():
    rows = [("body", "syn_undersuit"), ("body/helmet", None), ("body/arms", None),
            ("body/legs", None), ("body/core", None)]
    return {"package": "syn_package", "ports": [], "slots": [
        {"port": p, "label": p, "types": [], "current": {"class": c, "name": c} if c else None} for p, c in rows]}


def _load(scene):
    bpy = ModuleType("bpy")
    props = ModuleType("bpy.props")
    props.EnumProperty = lambda **kw: kw
    bpy.props = props
    bpy.types = SimpleNamespace(Operator=object, Context=object, Scene=object, Event=object)
    bpy.data = SimpleNamespace(scenes={scene.name: scene})
    root = ModuleType("starbreaker_addon")
    root.__path__ = [str(ADDON)]
    runtime = ModuleType("starbreaker_addon.runtime")
    runtime.__path__ = []
    constants = ModuleType("starbreaker_addon.runtime.constants")
    constants.PROP_EXPORT_ROOT = "starbreaker_export_root"
    package = ModuleType(PACKAGE)
    package.__path__ = [str(CHARACTER)]
    stubs = {"bpy": bpy, "bpy.props": props, root.__name__: root, runtime.__name__: runtime,
             constants.__name__: constants, PACKAGE: package}
    for name in ("state", "picture", "operators"):
        stubs[f"{PACKAGE}.{name}"] = ModuleType(f"{PACKAGE}.{name}")
        setattr(package, name, stubs[f"{PACKAGE}.{name}"])
    stubs[f"{PACKAGE}.state"].get = lambda s: s.character
    with patch.dict(sys.modules, stubs):
        for name in ("outfit", "gear", "armour", "outfit_calls", "armour_ops"):
            spec = importlib.util.spec_from_file_location(f"{PACKAGE}.{name}", CHARACTER / f"{name}.py")
            module = importlib.util.module_from_spec(spec)
            sys.modules[spec.name] = module
            spec.loader.exec_module(module)
            setattr(package, name, module)
    return package


class QueueTests(unittest.TestCase):
    def setUp(self):
        character = SimpleNamespace(outfit_json=json.dumps(_block()), package_root=None,
                                    export_root="syn_root", build={"gender": "male"})
        self.scene = SimpleNamespace(name="Scene", character=character)
        self.context = SimpleNamespace(scene=self.scene)
        package = _load(self.scene)
        self.ops, self.oc = package.armour_ops, package.outfit_calls
        self.started = []  # (key, wear, callbacks)
        self.cancelled = []
        operators = package.operators
        operators.start_build = lambda *a, **kw: self.started.append((kw["key"], kw["wear"], kw)) or ""
        operators.cancel_build = self.cancelled.append
        self.ops._scenes.clear()
        self.ops._scenes["Scene"] = self.oc.SceneCalls(cap=2)

    def pick(self, port, key):
        desired = self.oc.slot_after(self.ops.view_block(self.scene), port, key)
        return self.ops.request_outfit(self.context, desired)

    def test_a_change_over_the_cap_starts_when_a_call_fails(self):
        for port in ("body/helmet", "body/arms", "body/legs", "body/core"):
            self.assertEqual(self.pick(port, "syn_" + port.split("/")[1]), "")
        self.assertEqual([key for key, _, _ in self.started], ["outfit:Scene:1", "outfit:Scene:2"])
        self.assertEqual(self.ops.pending_ports(self.scene), {"body/helmet", "body/arms", "body/legs", "body/core"})
        self.started[0][2]["on_failure"](None)
        self.assertEqual(len(self.started), 3)
        key, wear, _ = self.started[2]
        self.assertEqual(key, "outfit:Scene:3")
        self.assertEqual(wear, ["syn_undersuit", "syn_helmet", "syn_arms", "syn_legs", "syn_core"],
                         "one call for the newest desired outfit: the waiting changes merge")
        self.assertEqual(self.started[2][2]["label"], "Changing body/helmet, body/arms, body/legs, body/core")

    def test_the_waiting_change_starts_even_when_the_result_cannot_go_in(self):
        for port in ("body/helmet", "body/arms", "body/legs"):
            self.pick(port, "syn_" + port.split("/")[1])
        def gone(scene_name, result):
            raise RuntimeError("The character is no longer in the scene.")
        with patch.object(self.ops, "apply_outfit", gone), self.assertRaises(RuntimeError):
            self.started[1][2]["on_success"](SimpleNamespace(data={}))
        self.assertEqual([key for key, _, _ in self.started][-1], "outfit:Scene:3")


if __name__ == "__main__":
    unittest.main()
