"""Regression tests for the snap_first / snap_last pose-application math
used by `runtime.package_ops._apply_best_channel_transform`.

Pins:

* `_decode_animation_position("identity", …)` is a pass-through; the
  exporter writes Blender-frame XYZ already (per
  `crates/starbreaker-3d/src/animation/serialise.rs::clip_to_json`,
  which emits `(x, -z, y)`).
* The endpoint-policy selector picks the first sample at frame_index=0
  and the last sample otherwise (literal mode).
* The position-track delta is computed against the keyframe whose
  decoded position is closest to the bone's bind location, then added
  to the bind location. A bone whose entire position track is constant
  must therefore stay at bind, regardless of the absolute offset
  between the clip's authored values and the bone's bind position.

This last property is the key contract the `wings_deploy` X-shape
investigation hinges on: rotators `Wing_Rotator_Top_Left` and
`Wing_Rotator_Bottom_Right` have constant position tracks in the
sidecar and therefore MUST land at bind position. If a future change
breaks that property, the X-shape failure mode reappears regardless
of any parent-frame composition fix.

See `docs/StarBreaker/animation-research.md` (Scorpius wing-deploy
kinematics → Deployed-pose verification in Blender) for the data the
constants below are pinned against.
"""

from __future__ import annotations

import json
import math
import sys
import types
import unittest
from unittest.mock import patch
import zlib
from pathlib import Path


ADDON_ROOT = Path(__file__).resolve().parent.parent / "starbreaker_addon"


class _StubObject:
    """Minimal stand-in for `bpy.types.Object` for pose-math tests."""

    def __init__(
        self,
        name: str,
        location=(0.0, 0.0, 0.0),
        rotation_quaternion=(1.0, 0.0, 0.0, 0.0),
    ) -> None:
        self.name = name
        self.location = tuple(float(v) for v in location)
        self.rotation_mode = "QUATERNION"
        self.rotation_quaternion = tuple(float(v) for v in rotation_quaternion)
        self.type = "MESH"
        self.hide_render = self.hide_viewport = False
        self.parent = None
        self.children_recursive: list[object] = []
        self._props: dict[str, object] = {}

    # dict-like custom-properties access mirroring the bpy API surface
    # the production code uses.
    def __getitem__(self, key: str) -> object:
        return self._props[key]

    def __setitem__(self, key: str, value: object) -> None:
        self._props[key] = value

    def __delitem__(self, key: str) -> None:
        del self._props[key]

    def __contains__(self, key: str) -> bool:
        return key in self._props

    def get(self, key: str, default: object = None) -> object:
        return self._props.get(key, default)


def _bone_hash(name: str) -> str:
    return f"0x{zlib.crc32(name.encode()) & 0xFFFFFFFF:08X}"


def _load_package_ops() -> types.ModuleType:
    bpy = sys.modules.get("bpy")
    if bpy is None:
        bpy = types.ModuleType("bpy")
        sys.modules["bpy"] = bpy
    bpy.types = types.SimpleNamespace(Context=object, Object=object, ID=object, Light=object)
    bpy.data = types.SimpleNamespace(objects=[], lights=[])

    mathutils = sys.modules.get("mathutils")
    if mathutils is None:
        mathutils = types.ModuleType("mathutils")
        sys.modules["mathutils"] = mathutils

    class Matrix(tuple):
        def __new__(cls, rows):
            return tuple.__new__(cls, rows)

        def inverted(self):
            return self

    class Quaternion(tuple):
        def __new__(cls, values):
            return tuple.__new__(cls, values)

    mathutils.Matrix = Matrix
    mathutils.Quaternion = Quaternion

    runtime_pkg = sys.modules.get("sb_anim_test_runtime")
    if runtime_pkg is None:
        runtime_pkg = types.ModuleType("sb_anim_test_runtime")
        runtime_pkg.__path__ = [str(ADDON_ROOT / "runtime")]
        sys.modules["sb_anim_test_runtime"] = runtime_pkg

    addon_pkg = sys.modules.get("sb_anim_test_addon")
    if addon_pkg is None:
        addon_pkg = types.ModuleType("sb_anim_test_addon")
        addon_pkg.__path__ = [str(ADDON_ROOT)]
        sys.modules["sb_anim_test_addon"] = addon_pkg

    manifest_stub = types.ModuleType("sb_anim_test_addon.manifest")
    manifest_stub.PackageBundle = type("PackageBundle", (), {"load": staticmethod(lambda p: None)})
    manifest_stub.SceneInstanceRecord = type("SceneInstanceRecord", (), {})
    sys.modules["sb_anim_test_addon.manifest"] = manifest_stub

    palette_stub = types.ModuleType("sb_anim_test_addon.palette")
    palette_stub.palette_id_for_livery_instance = lambda *a, **kw: None
    palette_stub.available_palette_ids = lambda package: sorted(package.palettes)
    palette_stub.is_no_palette_id = lambda package, palette_id: False
    palette_stub.resolved_palette_id = lambda package, requested, inherited: requested or inherited
    sys.modules["sb_anim_test_addon.palette"] = palette_stub

    validators_stub = types.ModuleType("sb_anim_test_runtime.validators")
    validators_stub._purge_orphaned_file_backed_images = lambda: 0
    validators_stub._purge_orphaned_managed_materials = lambda: 0
    validators_stub._purge_orphaned_runtime_actions = lambda: 0
    validators_stub._purge_orphaned_runtime_groups = lambda: 0
    sys.modules["sb_anim_test_runtime.validators"] = validators_stub

    importer_stub = types.ModuleType("sb_anim_test_runtime.importer")
    importer_stub.PackageImporter = type("PackageImporter", (), {})
    sys.modules["sb_anim_test_runtime.importer"] = importer_stub

    constants_path = ADDON_ROOT / "runtime" / "constants.py"
    constants = types.ModuleType("sb_anim_test_runtime.constants")
    constants.__file__ = str(constants_path)
    spec = __import__("importlib.util").util.spec_from_file_location(
        "sb_anim_test_runtime.constants", str(constants_path)
    )
    assert spec is not None and spec.loader is not None
    spec.loader.exec_module(constants)
    sys.modules["sb_anim_test_runtime.constants"] = constants

    source = (ADDON_ROOT / "runtime" / "package_ops.py").read_text()
    source = source.replace("from ..manifest import", "from sb_anim_test_addon.manifest import")
    source = source.replace("from ..palette import", "from sb_anim_test_addon.palette import")
    source = source.replace("from .constants import", "from sb_anim_test_runtime.constants import")
    source = source.replace("from .validators import", "from sb_anim_test_runtime.validators import")
    source = source.replace(
        "from .importer import PackageImporter",
        "from sb_anim_test_runtime.importer import PackageImporter",
    )
    module = types.ModuleType("sb_anim_test_runtime.package_ops")
    module.__file__ = str(ADDON_ROOT / "runtime" / "package_ops.py")
    module.__package__ = "sb_anim_test_runtime"
    sys.modules[module.__name__] = module
    exec(compile(source, module.__file__, "exec"), module.__dict__)
    return module


# Pinned values from the live sidecar
# `ships/Packages/RSI Scorpius_LOD0_TEX0/scene.json`,
# clip "wings_deploy" (verified 2026-04-27).
# Position values are already in exported Blender-frame XYZ.
_TOP_LEFT_POS_FIRST = [0.023793935775756836, 0.8021461367607117, -1.3102056980133057]
_TOP_LEFT_POS_LAST = [0.023793935775756836, 0.8021461367607117, -1.3102056980133057]
_TOP_RIGHT_POS_FIRST = [-0.5459997653961182, 0.8021460771560669, 1.3102059364318848]
_TOP_RIGHT_POS_LAST = [0.023352086544036865, 0.8021460771560669, 1.6394926309585571]

# Bind positions in Blender local frame; see
# docs/StarBreaker/animation-research.md -> bind pose tables.
_TOP_LEFT_BIND = (-0.546, 0.802, -1.310)
_TOP_RIGHT_BIND = (-0.546, 0.802, 1.310)

_NATIVE_BLEND_ROTATOR_BIND = (-1.3102056980133057, -0.5459997653961182, -0.8021461367607117)
_NATIVE_BLEND_ROTATOR_BIND_ROT = (0.999048, 0.0, 0.0, -0.043619)
_NATIVE_BLEND_ROTATOR_SIDECAR_FIRST = [-1.3102056980133057, 0.8021461367607117, -0.5459997653961182]
_NATIVE_BLEND_ROTATOR_SIDECAR_ROT_FIRST = [0.999048, 0.000014, 0.043620, 0.000014]


class AnimationPoseTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.package_ops = _load_package_ops()

    def test_landing_gear_ignores_only_unused_slots(self) -> None:
        from sb_anim_test_runtime import constants, landing_gear

        owner = "ship"
        anchor = _StubObject("left gear anchor")
        anchor[constants.PROP_ATTACHMENT_OWNER] = owner
        anchor[constants.PROP_ATTACHMENT_NODE] = "left"
        mesh = _StubObject("left gear mesh")
        anchor.children_recursive = [mesh]
        root = {
            "entity_name": owner,
            "landing": {"gears": [
                {"index": 0, "bone": None, "spring": None},
                {"index": 1, "bone": "left"},
                {"index": 2, "bone": None, "spring": None, "scope_context": "Right"},
            ]},
        }
        package = types.SimpleNamespace(scene=types.SimpleNamespace(
            root_entity=types.SimpleNamespace(raw=root),
        ))

        left, unresolved = landing_gear._gear_assemblies(package, [anchor])

        self.assertEqual((left.index, left.geometry, left.problem), (1, (mesh,), None))
        self.assertEqual(unresolved.index, 2)
        self.assertIsNotNone(unresolved.problem)

    def test_authored_gear_index_distinguishes_attachments_on_the_same_bone(self) -> None:
        from sb_anim_test_runtime import constants, landing_gear

        def anchor(name, index, has_mesh=True):
            obj = _StubObject(name)
            obj[constants.PROP_ATTACHMENT_OWNER] = "ship"
            obj[constants.PROP_ATTACHMENT_NODE] = "shared"
            obj["starbreaker_landing_gear_index"] = index
            obj.children_recursive = [_StubObject(name + " mesh")] if has_mesh else []
            return obj

        first, second, empty = anchor("first", 1), anchor("second", 2), anchor("empty", 4, False)
        root = {"entity_name": "ship", "landing": {"gears": [
            {"index": 0, "bone": "shared", "attachment_kind": "hull"},
            {"index": 1, "bone": "shared", "attachment_kind": "external"},
            {"index": 2, "bone": "shared", "attachment_kind": "external"},
            {"index": 3, "bone": "shared", "attachment_kind": "external"},
            {"index": 4, "bone": "shared", "attachment_kind": "external"},
            {"index": 5, "bone": "shared", "attachment_kind": "none"},
        ]}}
        package = types.SimpleNamespace(scene=types.SimpleNamespace(
            root_entity=types.SimpleNamespace(raw=root),
        ))

        hull, first_gear, second_gear, missing, meshless = landing_gear._gear_assemblies(
            package, [first, second, empty]
        )

        self.assertEqual((hull.anchors, hull.geometry, hull.problem), ((), (), None))
        self.assertEqual(first_gear.geometry, tuple(first.children_recursive))
        self.assertEqual(second_gear.geometry, tuple(second.children_recursive))
        self.assertIn("found 0", missing.problem)
        self.assertIn("has no mesh", meshless.problem)

    def test_hull_motion_is_required_even_when_external_gear_binds(self) -> None:
        from sb_anim_test_runtime import constants, landing_gear

        root = _StubObject("ship")
        hull = _StubObject("hull mesh")
        anchor = _StubObject("gear anchor")
        anchor[constants.PROP_ATTACHMENT_OWNER] = "ship"
        anchor[constants.PROP_LANDING_GEAR_INDEX] = 1
        mesh = _StubObject("gear mesh")
        anchor.children_recursive = [mesh]
        package = types.SimpleNamespace(scene=types.SimpleNamespace(
            root_entity=types.SimpleNamespace(raw={"entity_name": "ship", "landing": {
                "fragment": "Gear", "deploy_tag": "Deploy", "retract_tag": "Retract",
                "hull_skeleton_path": "hull.cga",
                "gears": [
                    {"index": 0, "bone": "shared", "attachment_kind": "hull",
                     "scope_context": "Placeholder"},
                    {"index": 1, "bone": "shared", "attachment_kind": "external",
                     "scope_context": "External", "skeleton_path": "gear.cga"},
                ],
            }}),
        ))
        definitions = [
            {"name": "Ship", "context": "Ship"},
            {"name": "External", "context": "External", "layer": 1},
            {"name": "Placeholder", "context": "Placeholder", "layer": 2},
        ]
        clips = [{"fragments": [{"fragment": "Gear", "scope_defs": definitions}]}]
        context = types.SimpleNamespace(view_layer=types.SimpleNamespace(update=lambda: None))

        for hull_updates in (0, 1):
            with self.subTest(hull_updates=hull_updates), patch.multiple(
                landing_gear.ops,
                _load_package_from_root=lambda *_: package,
                _iter_package_objects=lambda *_: [root, hull, anchor, mesh],
                _animation_clips=lambda *_: clips,
                _effective_fragment_reverse_playback=lambda *_: False,
            ), patch.object(landing_gear, "rig_scope_options", return_value=[({}, {})]) as options, \
                 patch.object(landing_gear, "_scoped_clip", return_value={}), \
                 patch.object(landing_gear.ops, "_restore_bind_pose") as restore, \
                 patch.object(landing_gear.ops, "_apply_animation_mode_for_clip", side_effect=(
                     lambda *_, targets, **kwargs: hull_updates if hull in targets else int(mesh in targets)
                 )) as apply:
                pose = landing_gear.apply_landing_gear_pose(context, root)
                self.assertTrue(all(call.args[3]["name"] != "Placeholder" for call in options.call_args_list))
                hull_targets = apply.call_args_list[0].kwargs["targets"]
                self.assertIn(hull, hull_targets)
                self.assertNotIn(mesh, hull_targets)
                self.assertEqual(pose.updated_count, 2 if hull_updates else 0)
                self.assertEqual(restore.call_count, 1 if hull_updates else 2)
                self.assertEqual(pose.assemblies[0].problem is None, bool(hull_updates))

    def _stow_with_still_leg(self, hull_updates, clip_skeletons, leg_skeleton="Data/Gear.cga"):
        """Stow a ship whose one leg does not move by itself; ``clip_skeletons`` have a clip."""
        from sb_anim_test_runtime import constants, landing_gear

        root, hull = _StubObject("ship"), _StubObject("hull mesh")
        anchor, mesh = _StubObject("gear anchor"), _StubObject("gear mesh")
        anchor[constants.PROP_ATTACHMENT_OWNER] = "ship"
        anchor[constants.PROP_LANDING_GEAR_INDEX] = 0
        anchor.children_recursive = [mesh]
        package = types.SimpleNamespace(scene=types.SimpleNamespace(
            root_entity=types.SimpleNamespace(raw={"entity_name": "ship", "landing": {
                "fragment": "Gear", "deploy_tag": "Deploy", "retract_tag": "Retract",
                "hull_skeleton_path": "hull.cga",
                "gears": [{"index": 0, "bone": "leg", "attachment_kind": "external",
                           "scope_context": "Leg", "skeleton_path": leg_skeleton}],
            }}),
        ))
        definitions = [{"name": "Ship", "context": "Ship"}, {"name": "Leg", "context": "Leg", "layer": 1}]
        clips = [{
            "name": skeleton, "sources": [{"skeleton_path": skeleton}], "bones": {},
            "fragments": [{"fragment": "Gear", "frag_tags": ["Retract"], "guid": "retract", "scope_defs": definitions}],
        } for skeleton in clip_skeletons]
        context = types.SimpleNamespace(view_layer=types.SimpleNamespace(update=lambda: None))
        with patch.multiple(
            landing_gear.ops,
            _load_package_from_root=lambda *_: package,
            _iter_package_objects=lambda *_: [root, hull, anchor, mesh],
            _animation_clips=lambda *_: clips,
            _restore_bind_pose=lambda *_: None,
            _apply_animation_mode_for_clip=lambda *_, targets, **__: hull_updates if hull in targets else 0,
        ):
            return landing_gear.apply_landing_gear_pose(context, root)

    def test_leg_without_any_clip_folds_with_the_hull(self) -> None:
        pose = self._stow_with_still_leg(3, ["hull.cga"])
        self.assertIsNone(pose.assemblies[0].problem)
        self.assertEqual((pose.updated_count, pose.assemblies[0].updated_count), (3, 0))

    def test_leg_that_did_not_move_is_otherwise_an_error(self) -> None:
        for why, args in {
            "the leg has a clip": (3, ["hull.cga", "gear.cga"]),
            "the hull did not move": (0, ["hull.cga"]),
            "the leg has no skeleton": (3, ["hull.cga"], None),
        }.items():
            with self.subTest(why):
                pose = self._stow_with_still_leg(*args)
                self.assertIn("no stowed channels bound", pose.assemblies[0].problem)
                self.assertEqual(pose.updated_count, 0)

    def test_gear_record_without_a_speed_plays_forward_whatever_its_clip_is_called(self) -> None:
        from sb_anim_test_runtime import landing_gear

        root = _StubObject("ship")
        package = types.SimpleNamespace(scene=types.SimpleNamespace(
            root_entity=types.SimpleNamespace(raw={"entity_name": "ship", "landing": {
                "fragment": "Gear", "deploy_tag": "Deploy", "retract_tag": "Retract",
                "hull_skeleton_path": "hull.cga",
            }}),
        ))
        context = types.SimpleNamespace(view_layer=types.SimpleNamespace(update=lambda: None))

        for authored, endpoint in (
            ({}, "transition_end"), ({"speed": 1.0}, "transition_end"), ({"speed": -1.0}, "transition_start"),
        ):
            clip = {
                "name": "landing_gear_extend", "sources": [{"skeleton_path": "hull.cga"}],
                "fragments": [{
                    "fragment": "Gear", "frag_tags": ["Retract"],
                    "scope_defs": [{"name": "Ship", "context": "Ship"}],
                    "animations": [{"name": "landing_gear_extend", **authored}],
                }],
            }
            with self.subTest(authored=authored), patch.multiple(
                landing_gear.ops,
                _load_package_from_root=lambda *_: package,
                _iter_package_objects=lambda *_: [root],
                _animation_clips=lambda *_: [clip],
                _restore_bind_pose=lambda *_: None,
            ), patch.object(landing_gear, "_scoped_clip", return_value=clip), \
                 patch.object(landing_gear.ops, "_apply_animation_pose", return_value=1) as pose:
                landing_gear.apply_landing_gear_pose(context, root)
                self.assertEqual([call.args[3] for call in pose.call_args_list], [endpoint])
                self.assertEqual("speed" in clip["fragments"][0]["animations"][0], bool(authored))

    def test_only_stowed_gear_that_the_game_does_not_draw_is_hidden(self) -> None:
        from sb_anim_test_runtime import constants, landing_gear

        root, hull = _StubObject("ship"), _StubObject("hull mesh")
        objects, gears, meshes = [root, hull], [], {}
        for index, flag in enumerate((False, True, None)):
            anchor, mesh = _StubObject(f"anchor {index}"), _StubObject(f"mesh {index}")
            anchor[constants.PROP_ATTACHMENT_OWNER] = "ship"
            anchor[constants.PROP_LANDING_GEAR_INDEX] = index
            anchor.children_recursive = [mesh]
            objects += [anchor, mesh]
            meshes[flag] = mesh
            gears.append({"index": index, "bone": "leg", "attachment_kind": "external", "always_visible": flag,
                          "scope_context": "Gear", "skeleton_path": "gear.cga"})
        already_hidden = _StubObject("hidden by its port")
        already_hidden.hide_render = already_hidden.hide_viewport = True
        objects[2].children_recursive.append(already_hidden)
        objects.append(already_hidden)
        root.children_recursive = objects[1:]
        package = types.SimpleNamespace(scene=types.SimpleNamespace(
            root_entity=types.SimpleNamespace(raw={"entity_name": "ship", "landing": {
                "fragment": "Gear", "deploy_tag": "Deploy", "retract_tag": "Retract", "gears": gears,
            }}),
        ))
        clips = [{"fragments": [{"fragment": "Gear", "scope_defs": [{"name": "Gear", "context": "Gear"}]}]}]
        context = types.SimpleNamespace(view_layer=types.SimpleNamespace(update=lambda: None))
        updated = 1

        def hidden(state):
            landing_gear.apply_landing_gear_pose(context, root, state)
            self.assertTrue(already_hidden.hide_render and already_hidden.hide_viewport)
            self.assertFalse(hull.hide_render)
            for mesh in meshes.values():
                self.assertEqual(mesh.hide_render, mesh.hide_viewport)
            return [flag for flag, mesh in meshes.items() if mesh.hide_render]

        with patch.multiple(
            landing_gear.ops,
            _load_package_from_root=lambda *_: package,
            _animation_clips=lambda *_: clips,
            _effective_fragment_reverse_playback=lambda *_: False,
            restore_snap_rig_state=lambda *_: None,
            _apply_animation_mode_for_clip=lambda *_, **__: updated,
        ), patch.object(landing_gear, "rig_scope_options", return_value=[({}, {})]), \
             patch.object(landing_gear, "_scoped_clip", return_value={}):
            self.assertEqual(hidden("stowed"), [False])
            self.assertEqual(hidden("deployed"), [])
            self.assertEqual(hidden("stowed"), [False])
            self.assertEqual(hidden("bind"), [])
            updated = 0  # the stow fails, so the gear is down
            self.assertEqual(hidden("stowed"), [])

    def _cruise_calls(self, clips, gear_updates=1):
        """Order of pose steps ``apply_cruise_pose`` takes, with the pose code stubbed."""
        from sb_anim_test_runtime import landing_gear

        root = _StubObject("ship")
        steps = []
        gear = landing_gear.LandingGearPose([], updated_count=gear_updates)

        def layer(_context, _root, _package, clip, mode, *, fragment, reverse_playback, targets):
            self.assertIn(root, targets)
            steps.append((clip["name"], mode))
            return clip.get("binds", 1)

        with patch.multiple(
            landing_gear.ops,
            _load_package_from_root=lambda *_: None,
            _iter_package_objects=lambda *_: [root],
            _animation_clips=lambda *_: clips,
            _hydrate_animation_clip=lambda _package, clip: clip,
            _restore_bind_pose=lambda *_: steps.append("bind"),
            _apply_animation_mode_for_clip=layer,
        ), patch.object(
            landing_gear, "apply_landing_gear_pose",
            side_effect=lambda _context, _root, state: steps.append(state) or gear,
        ):
            context = types.SimpleNamespace(view_layer=types.SimpleNamespace(update=lambda: None))
            pose = landing_gear.apply_cruise_pose(context, root)
        self.assertIs(pose.gear, gear)
        return steps, pose

    def test_cruise_layers_every_vtol_option_over_the_stowed_gear(self) -> None:
        clips = [
            {"name": "gear", "fragments": [{"fragment": "Landing_Gear"}]},
            {"name": "left", "fragments": [{"fragment": "VTOL", "tags": ["RL"]}]},
            {"name": "right", "fragments": [{"fragment": "vtol", "tags": ["RR"]}], "binds": 0},
            {"name": "docked", "owner_entity": "other", "fragments": [{"fragment": "VTOL"}]},
        ]
        steps, pose = self._cruise_calls(clips)
        self.assertEqual(steps, ["stowed", ("left", "snap_first"), ("right", "snap_first")])
        self.assertEqual((pose.vtol_updated_count, pose.unbound_vtol_clips), (1, ["right"]))

    def test_cruise_without_vtol_fragment_is_the_stowed_pose(self) -> None:
        steps, pose = self._cruise_calls([{"name": "gear", "fragments": [{"fragment": "Landing_Gear"}]}])
        self.assertEqual(steps, ["stowed"])
        self.assertEqual((pose.vtol_updated_count, pose.unbound_vtol_clips), (0, []))

    def test_cruise_starts_from_bind_when_the_gear_does_not_stow(self) -> None:
        clips = [{"name": "left", "fragments": [{"fragment": "VTOL"}]}]
        steps, _ = self._cruise_calls(clips, gear_updates=0)
        self.assertEqual(steps, ["stowed", "bind", ("left", "snap_first")])

    def _flight_steps(self, clips, unbound=(), gear_problem=None, bones=("arm_bone",), cruise_error=None,
                      children=(), objects=()):
        """Layers ``apply_flight_pose`` puts on top of the cruise pose.

        ``bones`` are the package's bones; a clip may name the ones it drives."""
        from sb_anim_test_runtime import landing_gear

        root = _StubObject("ship")
        steps = []
        gear = landing_gear.LandingGearPose(
            [landing_gear.LandingGearAssembly(0, "front", None, None, (), problem=gear_problem)], updated_count=1,
        )

        def cruise(*_):
            steps.append("cruise")
            if cruise_error:
                raise cruise_error
            return landing_gear.CruisePose(gear)

        def layer(_context, _root, _package, clip, mode, *, fragment, reverse_playback, targets):
            steps.append((clip["name"], mode, fragment and fragment["fragment"]))
            return 0 if clip["name"] in unbound else 3

        with patch.multiple(
            landing_gear.ops,
            _load_package_from_root=lambda *_: types.SimpleNamespace(scene=types.SimpleNamespace(children=children)),
            _iter_package_objects=lambda *_: objects,
            _animation_clips=lambda *_: clips,
            _hydrate_animation_clip=lambda _package, clip: clip,
            _iter_candidate_bone_objects=lambda *_: [_StubObject(name) for name in bones],
            _restore_bind_pose=lambda *_: steps.append("bind"),
            _apply_animation_mode_for_clip=layer,
        ), patch.object(landing_gear, "apply_cruise_pose", side_effect=cruise):
            context = types.SimpleNamespace(view_layer=types.SimpleNamespace(update=lambda: None))
            try:
                pose = landing_gear.apply_flight_pose(context, root)
            except RuntimeError as exc:
                return steps, exc
        self.assertEqual(root[landing_gear.ops._ANIMATION_MODES_PROP], "{}")
        return steps, pose

    def test_flight_layers_the_arm_then_the_wings_over_cruise(self) -> None:
        steps, pose = self._flight_steps([
            {"name": "wings_retract", "fragments": [{"fragment": "Wings", "frag_tags": ["Retract"]}]},
            {"name": "ship_wings_deploy", "fragments": [{"fragment": "Wings", "frag_tags": ["Deploy"]}]},
            {"name": "item_arm_extend", "fragments": [{"fragment": "Arm"}]},
            {"name": "animations/ships/prospector_arm_extend.caf"},
        ])
        self.assertEqual(steps, [
            "cruise",
            ("animations/ships/prospector_arm_extend.caf", "snap_first", None),
            ("ship_wings_deploy", "snap_last", None),
        ])
        self.assertEqual((pose.arm_updated_count, pose.wing_updated_count), (3, 3))

    def test_flight_finds_wings_by_their_deploy_fragment(self) -> None:
        steps, _ = self._flight_steps([
            {"name": "wing_open", "fragments": [
                {"fragment": "Wings", "frag_tags": ["Retract"]}, {"fragment": "Wings", "frag_tags": ["Deploy"]},
            ]},
        ])
        self.assertEqual(steps, ["cruise", ("wing_open", "snap_last", "Wings")])

    def test_flight_spreads_all_wings_not_the_first_one(self) -> None:
        # The Zeus lists one raw clip per wing before the clip that drives all four. No
        # fragment plays it: the fins rest at its end (landed) and fly at its start.
        steps, _ = self._flight_steps([
            {"name": "ship_wing_bottom_left_deploy.caf", "sources": [{}]},
            {"name": "ship_wing_top_left_deploy.caf", "sources": [{}]},
            {"name": "wings_deploy", "sources": [{}, {}, {}, {}]},
        ])
        self.assertEqual(steps, ["cruise", ("wings_deploy", "snap_first", None)])

    def test_flight_folds_the_arm_that_a_seated_operator_extends(self) -> None:
        # The SRV's tractor arm rests in its raw model pose; its first frame is folded in.
        def item(name, fragment):
            return {"name": name, "owner_entity": "arm", "fragments": [
                {"fragment": fragment, "frag_tags": ["Deploy"]}, {"fragment": fragment, "frag_tags": ["Retract"]},
            ]}

        steps, pose = self._flight_steps([item("item_1__tractorbeam_extend", "SeatState")])
        self.assertEqual(steps, ["cruise", ("item_1__tractorbeam_extend", "snap_first", None)])
        self.assertEqual(pose.arm_clip, "item_1__tractorbeam_extend")
        # A docking arm, or a seat clip that does not extend: the ship does not change.
        for clip in (item("item_1__arm_extend", "CollarState"), item("item_1__seat_deploy", "SeatState")):
            self.assertEqual(self._flight_steps([clip])[0], ["cruise"])

    def test_flight_turns_fins_out(self) -> None:
        # A lone fin clip starts in flight and ends landed (X1 Velocity). A fin with its own
        # retract clip rests folded in and is out at the end of its deploy clip (L-21 Wolf).
        steps, pose = self._flight_steps([{"name": "fin_deploy_left"}, {"name": "fin_deploy_right"}])
        self.assertEqual(steps, [
            "cruise", ("fin_deploy_left", "snap_first", None), ("fin_deploy_right", "snap_first", None),
        ])
        self.assertEqual((pose.part_clips, pose.part_updated_count), (["fin_deploy_left", "fin_deploy_right"], 6))
        steps, _ = self._flight_steps([{"name": "fin_deploy"}, {"name": "fin_retract"}])
        self.assertEqual(steps, ["cruise", ("fin_deploy", "snap_last", None)])

    def test_flight_stows_the_cargo_tray_and_the_cockpit_armor(self) -> None:
        steps, _ = self._flight_steps([
            {"name": "cargo_deploy"}, {"name": "cargo_retract"}, {"name": "cockpit_armor_retract"},
        ])
        self.assertEqual(steps, [
            "cruise", ("cargo_retract", "snap_last", None), ("cockpit_armor_retract", "snap_last", None),
        ])

    def test_flight_leaves_other_fin_cargo_and_armor_clips(self) -> None:
        # Raw files, item clips, clips a fragment plays, other parts, and a part that is not fitted.
        steps, _ = self._flight_steps([
            {"name": "animations/ships/x1_fin_deploy_left.caf"},
            {"name": "item_1__cargo_retract", "owner_entity": "item"},
            {"name": "cargo_retract", "fragments": [{"fragment": "Cargo", "frag_tags": ["Retract"]}]},
            {"name": "dashboard_retract"}, {"name": "cargo_door_close"}, {"name": "misc_hull_a_cargo_deploy"},
            {"name": "fin_deploy", "bones": {_bone_hash("fin_bone"): {"rotation": []}}},
        ])
        self.assertEqual(steps, ["cruise"])

    def test_flight_without_arm_or_wings_is_the_cruise_pose(self) -> None:
        steps, pose = self._flight_steps([{"name": "wing_cannon_fire"}, {"name": "gear_deploy"}])
        self.assertEqual(steps, ["cruise"])
        self.assertEqual((pose.arm_clip, pose.wing_clip), (None, None))

    def test_flight_pulls_in_the_support_legs(self) -> None:
        # The Centurion mesh rests with its support feet out; the clips carry no Deploy or Retract tag.
        legs = [{"name": f"Outrigger_{end}", "fragments": [{"fragment": "Outrigger"}]} for end in ("Deploy", "Retract")]
        steps, pose = self._flight_steps(legs)
        self.assertEqual(steps, ["cruise", ("Outrigger_Retract", "snap_last", None)])
        self.assertEqual((pose.outrigger_clip, pose.outrigger_updated_count), ("Outrigger_Retract", 3))
        for clips in ([legs[0]], [{"name": "steering_wheel_deploy_retract"}]):
            steps, pose = self._flight_steps(clips)
            self.assertEqual((steps, pose.outrigger_clip), (["cruise"], None))

    def test_flight_folds_the_cockpit_ladder(self) -> None:
        # The Mustang rests with its ladder down. A Hornet closes its ladder with the deploy clip in reverse.
        def ladder(name, fragment, tag, **extra):
            return {"name": name, "fragments": [{"fragment": fragment, "frag_tags": [tag]}], **extra}

        both = {"name": "ladder_deploy", "fragments": [
            {"fragment": "Ladder", "frag_tags": ["Open"]}, {"fragment": "Ladder", "frag_tags": ["Close"]},
        ]}
        steps, pose = self._flight_steps([
            both, ladder("left_open", "Left_Ladder", "Open"), ladder("left_close", "Left_Ladder", "Close"),
            ladder("right_close", "Right_Ladder", "Close"),
        ])
        self.assertEqual(steps, [
            "cruise", ("ladder_deploy", "snap_last", "Ladder"),
            ("left_close", "snap_last", "Left_Ladder"), ("right_close", "snap_last", "Right_Ladder"),
        ])
        self.assertEqual(pose.ladder_clips, ["ladder_deploy", "left_close", "right_close"])
        self.assertEqual(pose.ladder_updated_count, 9)
        # No such fragment, or the ladder of an attached item: the ship does not change.
        steps, pose = self._flight_steps([
            {"name": "ladder_close"}, ladder("door_close", "Ladder_Entrance", "Close"),
            ladder("item_close", "Ladder", "Close", owner_entity="item"),
        ])
        self.assertEqual((steps, pose.ladder_clips), (["cruise"], []))

    def test_flight_closes_the_turret_doors(self) -> None:
        # The Constellation rests with its top and bottom turret doors open.
        def door(name, fragment, tag, **extra):
            return {"name": name, "fragments": [{"fragment": fragment, "frag_tags": [tag]}], **extra}

        steps, pose = self._flight_steps([
            door("top_deploy", "TurretDoorTop", "Open"), door("top_retract", "TurretDoorTop", "Close"),
            door("bottom_deploy", "TurretDoorsBottom", "Open"), door("bottom_retract", "TurretDoorsBottom", "Close"),
        ])
        self.assertEqual(steps, [
            "cruise", ("top_retract", "snap_last", "TurretDoorTop"),
            ("bottom_retract", "snap_last", "TurretDoorsBottom"),
        ])
        self.assertEqual(pose.turret_door_clips, ["top_retract", "bottom_retract"])
        self.assertEqual((pose.turret_door_updated_count, pose.ladder_updated_count), (6, 0))
        # Another fragment name, or the door of an attached item: the ship does not change.
        steps, pose = self._flight_steps([
            {"name": "top_turret_retract"}, door("other_close", "Turret_Door", "Close"),
            door("item_close", "TurretDoorTop", "Close", owner_entity="item"),
        ])
        self.assertEqual((steps, pose.turret_door_clips), (["cruise"], []))

    def test_flight_poses_engine_nozzles_per_engine(self) -> None:
        # The Clipper's right wing engine rests with its petals open; the left one shares its bone
        # names but closes at another angle, so each clip may move its own engine only. The mount
        # stays: the clip would turn an engine mounted sideways by 90 degrees.
        # A hover engine (ManneuverThruster) is off in cruise, so its flaps keep their closed rest pose.
        from sb_anim_test_runtime import landing_gear

        def engine(name):
            anchor, mount, petal = _StubObject(name), _StubObject("mount"), _StubObject("hardpoint_fin_001")
            anchor[landing_gear.PROP_ENTITY_NAME] = name
            rig = _StubObject("rig")
            rig.type = "ARMATURE"
            mount.parent = rig.parent = anchor
            petal.parent = mount
            anchor.children_recursive = [mount, petal, rig]
            return anchor, petal, rig

        left, right, jaws, old, hover, up = (
            engine(name) for name in ("left", "right", "jaws", "old", "hover", "up"))
        drivers = {"left": "ThrustWithAfterburner", "right": "Thrust", "jaws": "Nutcracker", "old": None, "hover": "Thrust"}
        children = [types.SimpleNamespace(entity_name=name, raw={
            "thruster_anim_driver": driver,
            "item_type": "ManneuverThruster" if name == "hover" else "MainThruster",
        }) for name, driver in (*drivers.items(), ("up", "Thrust"))]
        package = types.SimpleNamespace(scene=types.SimpleNamespace(children=children))
        clips = [{"name": f"{name}_flare", "owner_entity": name, "fragments": [{"fragment": "Nozzle"}]} for name in drivers]
        clips.append({"name": "up_pitch", "owner_entity": "up", "fragments": [{"fragment": "pitch"}]})
        objects = [obj for pair in (left, right, jaws, old, hover, up) for obj in pair]
        self.assertEqual(
            [(clip["name"], record["fragment"], targets)
             for clip, record, targets in landing_gear._engine_nozzles(package, clips, objects)],
            [("left_flare", "Nozzle", set(left)), ("right_flare", "Nozzle", set(right))],
        )

    def test_flight_goes_on_when_an_engine_has_no_part_of_its_nozzle_clip(self) -> None:
        from sb_anim_test_runtime import landing_gear

        engine = _StubObject("skinned engine")
        engine[landing_gear.PROP_ENTITY_NAME] = "engine"
        clip = {"name": "flare", "owner_entity": "engine", "frame_count": 20, "fragments": [{"fragment": "Nozzle"}]}
        child = types.SimpleNamespace(entity_name="engine", raw={"thruster_anim_driver": "Thrust", "item_type": "MainThruster"})
        steps, pose = self._flight_steps([clip], unbound=("flare",), children=[child], objects=[engine])
        self.assertEqual(steps, ["cruise", ("flare", "snap_middle", "Nozzle")])
        self.assertEqual((pose.nozzle_clips, pose.unbound_nozzle_clips), ([], ["flare"]))

    def test_middle_of_a_clip_is_blended_not_the_nearest_key(self) -> None:
        # A Buccaneer nozzle piston has two position keys: the nearest one is an end of the clip.
        from sb_anim_test_runtime import package_ops

        self.assertEqual(package_ops._sample_at_time([[0, 0, 0], [2, 0, 4]], [0, 30], 3, 15), [1, 0, 2])
        # The second key is the same turn with the opposite sign: the blend stays on the short arc.
        half = math.radians(30)
        turned = [-math.cos(half), -math.sin(half), 0, 0]
        got = package_ops._sample_at_time([[1, 0, 0, 0], turned], [0, 20], 4, 10)
        for value, expected in zip(got, (math.cos(half / 2), math.sin(half / 2), 0, 0)):
            self.assertAlmostEqual(value, expected)
        self.assertEqual(package_ops._sample_at_time([[1, 2, 3]], [0], 3, 10), [1, 2, 3])

    def test_flight_leaves_wings_that_vtol_drives_in_cruise(self) -> None:
        # The Talon's wings_deploy is its VTOL clip: its last frame is VTOL on.
        steps, _ = self._flight_steps([{"name": "wings_deploy", "fragments": [{"fragment": "VTOL"}]}])
        self.assertEqual(steps, ["cruise"])

    def test_flight_skips_an_arm_that_is_not_fitted(self) -> None:
        # The MPUV lists its arm clip, but the arm is an item its default loadout lacks.
        arm = {"name": "arm_extend", "bones": {_bone_hash("arm_bone"): {"rotation": []}}}
        wings = {"name": "wings_deploy", "fragments": [{"fragment": "Wings", "frag_tags": ["Deploy"]}]}
        steps, pose = self._flight_steps([arm, wings], unbound=["arm_extend"], bones=["hull"])
        self.assertEqual(steps, ["cruise", ("wings_deploy", "snap_last", None)])
        self.assertEqual((pose.arm_clip, pose.arm_updated_count), (None, 0))

    def test_flight_raises_when_a_fitted_arm_does_not_move(self) -> None:
        arm = {"name": "arm_extend", "bones": {_bone_hash("arm_bone"): {"rotation": []}}}
        steps, error = self._flight_steps([arm], unbound=["arm_extend"], bones=["hull", "arm_bone"])
        self.assertIsInstance(error, RuntimeError)
        self.assertIn("arm_extend", str(error))
        self.assertEqual(steps, ["cruise", ("arm_extend", "snap_first", None), "bind"])

    def test_flight_returns_to_bind_when_cruise_fails(self) -> None:
        steps, error = self._flight_steps([], cruise_error=RuntimeError("cruise broke"))
        self.assertEqual(str(error), "cruise broke")
        self.assertEqual(steps, ["cruise", "bind"])

    def test_flight_failure_raises_and_returns_to_bind(self) -> None:
        arm = {"name": "arm_extend"}
        wings = {"name": "wings_deploy", "fragments": [{"fragment": "Wings", "frag_tags": ["Deploy"]}]}
        for name, kwargs, last in (
            ("front: no channels", {"gear_problem": "front: no channels"}, "cruise"),
            ("arm_extend", {"unbound": ["arm_extend"]}, ("arm_extend", "snap_first", None)),
            ("wings_deploy", {"unbound": ["wings_deploy"]}, ("wings_deploy", "snap_last", None)),
        ):
            with self.subTest(name):
                steps, error = self._flight_steps([arm, wings], **kwargs)
                self.assertIsInstance(error, RuntimeError)
                self.assertIn(name, str(error))
                self.assertEqual(steps[-2:], [last, "bind"])

    # ---- pure decoder ------------------------------------------------

    def test_decode_identity_is_passthrough(self) -> None:
        decoded = self.package_ops._decode_animation_position([1.5, -2.25, 3.0], "identity")
        self.assertEqual(decoded, (1.5, -2.25, 3.0))

    def test_decode_legacy_swaps_y_and_z(self) -> None:
        # Legacy decoder retained for older sidecars: (x, z, -y) → (x, -z, y)
        decoded = self.package_ops._decode_animation_position([1.0, 2.0, 3.0], "legacy")
        self.assertEqual(decoded, (1.0, -3.0, 2.0))

    def test_versioned_mesh_asset_preserves_exact_skeleton_match(self) -> None:
        score = self.package_ops._asset_stem_score
        skeleton = "Objects/example.chr"
        plain = score("Data/Objects/example_LOD0.blend", skeleton)
        self.assertGreater(plain, score("Data/Objects/example_part_LOD0.blend", skeleton))
        for suffix in ("_LOD0", "_LOD0__child"):
            with self.subTest(suffix=suffix):
                self.assertEqual(
                    score(f"Data/Objects/example__m1-1234567890abcdef12345678{suffix}.blend", skeleton),
                    score(f"Data/Objects/example{suffix}.blend", skeleton),
                )

    def test_animation_overlap_warnings_detects_shared_channel_time_overlap(self) -> None:
        warnings = self.package_ops._animation_overlap_warnings(
            "landing_gear_extend",
            10.0,
            20.0,
            {"hash_a", "hash_b"},
            [
                {
                    "id": "existing-1",
                    "animation_name": "landing_gear_retract",
                    "start_frame": 20.0,
                    "duration_frames": 15.0,
                    "driven_hashes": ["hash_b", "hash_c"],
                }
            ],
        )

        self.assertEqual(len(warnings), 1)
        self.assertIn("landing_gear_retract", warnings[0])
        self.assertIn("shared channels", warnings[0])

    def test_animation_overlap_warnings_skips_non_overlapping_or_disjoint_channels(self) -> None:
        warnings = self.package_ops._animation_overlap_warnings(
            "wings_deploy",
            1.0,
            10.0,
            {"hash_a"},
            [
                {
                    "id": "existing-1",
                    "animation_name": "other",
                    "start_frame": 20.0,
                    "duration_frames": 10.0,
                    "driven_hashes": ["hash_a"],
                },
                {
                    "id": "existing-2",
                    "animation_name": "other2",
                    "start_frame": 4.0,
                    "duration_frames": 10.0,
                    "driven_hashes": ["hash_z"],
                },
            ],
        )

        self.assertEqual(warnings, [])

    def test_animation_instance_from_value_parses_and_normalizes_payload(self) -> None:
        parsed = self.package_ops._animation_instance_from_value(
            {
                "id": "abc123",
                "animation_name": "landing_gear_extend",
                "start_frame": "12",
                "duration_frames": 30,
                "driven_hashes": ["h2", "h1", "h1"],
            }
        )

        self.assertIsNotNone(parsed)
        self.assertEqual(parsed["id"], "abc123")
        self.assertEqual(parsed["animation_name"], "landing_gear_extend")
        self.assertEqual(parsed["start_frame"], 12.0)
        self.assertEqual(parsed["duration_frames"], 30.0)
        self.assertEqual(parsed["driven_hashes"], ["h1", "h2"])

    def test_animation_instance_from_value_rejects_missing_required_fields(self) -> None:
        self.assertIsNone(self.package_ops._animation_instance_from_value({"id": "only-id"}))
        self.assertIsNone(self.package_ops._animation_instance_from_value({"animation_name": "clip"}))

    # ---- _apply_best_channel_transform endpoint policy ---------------

    def _make_object(self, name: str, bind_loc: tuple[float, float, float]) -> _StubObject:
        return _StubObject(name=name, location=bind_loc)

    def _bind_data(self, bind_loc: tuple[float, float, float]) -> dict[str, object]:
        return {
            "location": list(bind_loc),
            "rotation_mode": "QUATERNION",
            "rotation_quaternion": [1.0, 0.0, 0.0, 0.0],
            "parent_distance": None,
        }

    def test_constant_position_track_keeps_bone_at_verbatim_sample(self) -> None:
        """Wing_Rotator_Top_Left has a constant position track in the
        wings_deploy sidecar. With verbatim position, the endpoint lands
        at the sampled position directly (CAF stores absolute parent-local
        values). The first and last samples are equal so the bone stays at
        the clip's authored resting position, which happens to be very
        close to bind for this bone.
        """
        obj = self._make_object("Wing_Rotator_Top_Left", _TOP_LEFT_BIND)
        channel = {
            "rotation": [[0.999, 0.0, 0.044, 0.0], [0.866, 0.0, 0.500, 0.0]],
            "position": [_TOP_LEFT_POS_FIRST, _TOP_LEFT_POS_LAST],
        }
        self.package_ops._apply_best_channel_transform(
            obj,
            self._bind_data(_TOP_LEFT_BIND),
            channel,
            frame_index=1,
            endpoint_policy="literal",
        )

        for axis, (got, want) in enumerate(zip(obj.location, _TOP_LEFT_POS_LAST)):
            self.assertAlmostEqual(
                got, want, places=5,
                msg=f"axis {axis}: constant track must use verbatim sample",
            )

    def test_authored_position_track_lands_at_verbatim_last_sample(self) -> None:
        """Wing_Rotator_Top_Right's clip moves the bone between frame 0
        and the last frame. With verbatim position apply, the endpoint
        lands at the last sample directly (CAF stores absolute parent-local
        values, not deltas relative to any anchor).
        """
        obj = self._make_object("Wing_Rotator_Top_Right", _TOP_RIGHT_BIND)
        channel = {
            "rotation": [[0.999, 0.0, -0.044, 0.0], [0.866, 0.0, -0.500, 0.0]],
            "position": [_TOP_RIGHT_POS_FIRST, _TOP_RIGHT_POS_LAST],
        }
        self.package_ops._apply_best_channel_transform(
            obj,
            self._bind_data(_TOP_RIGHT_BIND),
            channel,
            frame_index=1,
            endpoint_policy="literal",
        )

        for axis, (got, want) in enumerate(zip(obj.location, _TOP_RIGHT_POS_LAST)):
            self.assertAlmostEqual(got, want, places=5, msg=f"axis {axis}")

    def test_native_blend_source_basis_decoder_matches_bind_endpoint(self) -> None:
        obj = self._make_object("Wing_Rotator_Top_Left", _NATIVE_BLEND_ROTATOR_BIND)
        channel = {
            "rotation": [_NATIVE_BLEND_ROTATOR_SIDECAR_ROT_FIRST, [0.984808, 0.0, 0.173648, 0.0]],
            "position": [_NATIVE_BLEND_ROTATOR_SIDECAR_FIRST, _NATIVE_BLEND_ROTATOR_SIDECAR_FIRST],
        }
        bind_data = self._bind_data(_NATIVE_BLEND_ROTATOR_BIND)
        bind_data["rotation_quaternion"] = list(_NATIVE_BLEND_ROTATOR_BIND_ROT)

        self.package_ops._apply_best_channel_transform(
            obj,
            bind_data,
            channel,
            frame_index=0,
            endpoint_policy="literal",
            sample_decoder="source",
        )

        for axis, (got, want) in enumerate(zip(obj.location, _NATIVE_BLEND_ROTATOR_BIND)):
            self.assertAlmostEqual(got, want, places=5, msg=f"axis {axis}")
        for axis, (got, want) in enumerate(zip(obj.rotation_quaternion, _NATIVE_BLEND_ROTATOR_BIND_ROT)):
            self.assertAlmostEqual(got, want, places=4, msg=f"quat {axis}")

    def test_animation_sample_decoder_uses_bind_pose_evidence(self) -> None:
        obj = self._make_object("Wing_Rotator_Top_Left", _NATIVE_BLEND_ROTATOR_BIND)
        bind_data = self._bind_data(_NATIVE_BLEND_ROTATOR_BIND)
        bind_data["rotation_quaternion"] = list(_NATIVE_BLEND_ROTATOR_BIND_ROT)
        channel = {
            "rotation": [_NATIVE_BLEND_ROTATOR_SIDECAR_ROT_FIRST, [0.984808, 0.0, 0.173648, 0.0]],
            "position": [_NATIVE_BLEND_ROTATOR_SIDECAR_FIRST, _NATIVE_BLEND_ROTATOR_SIDECAR_FIRST],
        }

        decoder = self.package_ops._select_animation_sample_decoder(
            [(obj, "0xDEADBEEF", bind_data, channel)]
        )

        self.assertEqual(decoder, "source")

    def test_prefixed_native_blend_object_matches_source_node_suffix_hash(self) -> None:
        root = self._make_object("StarBreaker RSI Aurora Mk2_LOD0_TEX0", (0.0, 0.0, 0.0))
        child = self._make_object("geo_nose_167_anim_wing_top_left", (1.0, 2.0, 3.0))
        root.children_recursive = [child]
        source_hash = f"0x{zlib.crc32(b'anim_wing_top_left') & 0xFFFFFFFF:08X}"
        bones = {
            source_hash: [
                {
                    "rotation": [[1.0, 0.0, 0.0, 0.0]],
                }
            ]
        }

        candidates, _policy, _decoder = self.package_ops._animation_bone_candidates(root, bones)

        self.assertEqual(len(candidates), 1)
        self.assertIs(candidates[0][0], child)
        self.assertEqual(candidates[0][1], source_hash)

    def test_trailing_instance_suffix_matches_source_node_hash(self) -> None:
        root = self._make_object("StarBreaker DRAK Clipper_LOD0_TEX0", (0.0, 0.0, 0.0))
        child = self._make_object("door_upper_anim_001", (2.304258, 0.0, 0.327204))
        root.children_recursive = [child]
        source_hash = f"0x{zlib.crc32(b'door_upper_anim') & 0xFFFFFFFF:08X}"
        bones = {
            source_hash: [
                {
                    "position": [[2.304258, -0.327204, 0.0], [1.360307, 0.015211, 0.0]],
                    "rotation": [[-0.300719, 0.0, 0.0, 0.953713], [1.0, 0.0, 0.0, 0.0]],
                }
            ]
        }

        candidates, _policy, _decoder = self.package_ops._animation_bone_candidates(root, bones)

        self.assertEqual(len(candidates), 1)
        self.assertIs(candidates[0][0], child)
        self.assertEqual(candidates[0][1], source_hash)

    def _assert_numbered_child_stays_with_animated_parent(self, wing_name: str) -> None:
        root = self._make_object("StarBreaker XNAA SanTokYai_LOD0_TEX1", (0.0, 0.0, 0.0))
        wing = self._make_object(wing_name, (1.0, 0.0, 0.0))
        wing.parent = root
        cover = self._make_object(f"{wing_name}_02", (0.0, 0.0, 0.0))
        cover.parent = wing
        # The exporter's name for a second copy of a part: not under the first one.
        copy = self._make_object(f"{wing_name}_001", (2.0, 0.0, 0.0))
        copy.parent = root
        root.children_recursive = [wing, cover, copy]
        for part in root.children_recursive:
            part[self.package_ops._ANIMATION_BIND_TRS_PROP] = json.dumps(self._bind_data(part.location))
        key = f"0x{zlib.crc32(wing_name.encode()) & 0xFFFFFFFF:08X}"
        bones = {key: [{"rotation": [[1.0, 0.0, 0.0, 0.0]]}]}

        candidates, _policy, _decoder = self.package_ops._animation_bone_candidates(root, bones)

        self.assertEqual([candidate[0].name for candidate in candidates], [wing.name, copy.name])

    def test_numbered_cover_does_not_repeat_left_wing_turn(self) -> None:
        self._assert_numbered_child_stays_with_animated_parent("wing_front_bottom_left")

    def test_numbered_cover_does_not_repeat_right_wing_turn(self) -> None:
        self._assert_numbered_child_stays_with_animated_parent("wing_front_bottom_right")

    def test_channel_variant_selection_uses_parent_hierarchy_provenance(self) -> None:
        rear_parent = self._make_object("door_upper_anim_001_0_drak_clipper_landing_gear_rear", (0, 0, 0))
        rear_obj = self._make_object("door_upper_anim_001_14_swingarm_big_anim", (0, 0, 0))
        rear_obj.parent = rear_parent
        front = {
            "source_skeleton_path": "Objects/Spaceships/Ships/DRAK/clipper/landing_gear/drak_clipper_landing_gear_front.cga",
            "position": [[0.0, 0.0, 0.0]],
        }
        rear = {
            "source_skeleton_path": "Objects/Spaceships/Ships/DRAK/clipper/landing_gear/drak_clipper_landing_gear_rear.cga",
            "rotation": [[1.0, 0.0, 0.0, 0.0]],
        }

        self.assertIs(self.package_ops._select_channel_variant_for_object(rear_obj, [front, rear]), rear)

    def test_channel_variant_selection_prefers_direct_mesh_asset_over_parent_tokens(self) -> None:
        rear_parent = self._make_object("body_7_drak_clipper_landing_gear_rear_door_right", (0, 0, 0))
        exterior_obj = self._make_object("door_upper_anim", (0, 0, 0))
        exterior_obj.parent = rear_parent
        exterior_obj["starbreaker_mesh_asset"] = (
            "Data/Objects/Spaceships/Ships/DRAK/clipper/exterior/drak_clipper_LOD0.blend"
        )
        exterior = {
            "source_skeleton_path": "Objects/Spaceships/Ships/DRAK/clipper/exterior/drak_clipper.cga",
            "position": [[1.330354, -0.673419, 0.0]],
        }
        rear = {
            "source_skeleton_path": "Objects/Spaceships/Ships/DRAK/clipper/landing_gear/drak_clipper_landing_gear_rear.cga",
            "position": [[2.304258, -0.327204, 0.0]],
        }

        self.assertIs(
            self.package_ops._select_channel_variant_for_object(exterior_obj, [exterior, rear]),
            exterior,
        )

    def test_channel_variant_direction_uses_parent_not_bone_function_name(self) -> None:
        rear_parent = self._make_object("door_upper_anim_001_23_Foot_joint_anim", (0, 0, 0))
        rear_grandparent = self._make_object("door_upper_anim_001_0_drak_clipper_landing_gear_rear", (0, 0, 0))
        rear_parent.parent = rear_grandparent
        rear_step = self._make_object("door_upper_anim_001_28_front_step_anim", (0, 0, 0))
        rear_step.parent = rear_parent
        front = {
            "source_skeleton_path": "Objects/Spaceships/Ships/DRAK/clipper/landing_gear/drak_clipper_landing_gear_front.cga",
            "position": [[0.0, 0.298622, -0.439994]],
        }
        rear = {
            "source_skeleton_path": "Objects/Spaceships/Ships/DRAK/clipper/landing_gear/drak_clipper_landing_gear_rear.cga",
            "position": [[1.325272, 0.440688, 0.0]],
        }

        self.assertIs(
            self.package_ops._select_channel_variant_for_object(rear_step, [front, rear]),
            rear,
        )

    def test_override_blend_mode_uses_sample_verbatim(self) -> None:
        """Phase 38 override path. When the per-bone `blend_mode` is
        marked as `override` (CHR-bind sits outside the AABB of CAF
        position samples), the addon must use the sampled position
        verbatim and ignore the bind. The canonical real-world case
        is Scorpius `BONE_Front_Landing_Gear_Foot`, whose CHR-bind is
        ~1.81m off any clip sample. With the additive pathway that
        bone lands far off the gear; with the override pathway it
        lands at the sample exactly.
        """
        bind = (10.0, 0.0, 0.0)
        sample = [3.5, 1.25, -0.75]
        obj = self._make_object("BONE_Front_Landing_Gear_Foot", bind)
        channel = {
            "rotation": [[1.0, 0.0, 0.0, 0.0]],
            "position": [sample],
            "blend_mode": "override",
        }
        self.package_ops._apply_best_channel_transform(
            obj,
            self._bind_data(bind),
            channel,
            frame_index=0,
            endpoint_policy="transition_end",
        )
        for axis, (got, want) in enumerate(zip(obj.location, sample)):
            self.assertAlmostEqual(
                got, want, places=5,
                msg=f"axis {axis}: override mode must use sample verbatim",
            )

    def test_position_track_matches_bind_detects_incompatible_duplicate(self) -> None:
        positions = [
            [0.0, 0.099973, -1.002515],
            [0.0, 0.099973, 0.530196],
        ]

        self.assertTrue(
            self.package_ops._position_track_matches_bind((0.0, 0.1, 0.53), positions),
            "front swingarm bind should match the shared track",
        )
        self.assertFalse(
            self.package_ops._position_track_matches_bind((0.788171, -0.460876, -0.0005), positions),
            "rear swingarm bind should be rejected for the shared track",
        )

    def test_shared_hash_position_policy_suppresses_incompatible_duplicates(self) -> None:
        channel = {
            "position": [
                [0.0, 0.099973, -1.002515],
                [0.0, 0.099973, 0.530196],
            ]
        }
        front = self._make_object("swingarm_big_anim.001", (0.0, 0.1, 0.53))
        rear = self._make_object("swingarm_big_anim.003", (0.788171, -0.460876, -0.0005))

        policy = self.package_ops._shared_hash_position_policy(
            {
                "0x2522C378": [
                    (front, self._bind_data((0.0, 0.1, 0.53))),
                    (rear, self._bind_data((0.788171, -0.460876, -0.0005))),
                ]
            },
            {"0x2522C378": channel},
        )

        self.assertTrue(policy[id(front)])
        self.assertFalse(policy[id(rear)])

    def test_transform_application_skips_position_but_preserves_rotation_for_mismatched_duplicate(self) -> None:
        bind = (2.304258, -0.327204, 0.0)
        obj = _StubObject(
            "door_upper_anim.004",
            location=bind,
            rotation_quaternion=(0.300706, 0.0, 0.0, -0.953717),
        )
        bind_data = {
            "location": list(bind),
            "rotation_mode": "QUATERNION",
            "rotation_quaternion": [0.300706, 0.0, 0.0, -0.953717],
            "parent_distance": None,
        }
        channel = {
            "rotation": [[1.0, 0.0, 0.0, 0.0], [-0.300719, 0.0, 0.0, 0.953713]],
            "position": [[0.386403, -0.331004, -0.000001], [1.330354, -0.673419, -0.000001]],
        }

        self.package_ops._apply_best_channel_transform(
            obj,
            bind_data,
            channel,
            frame_index=0,
            endpoint_policy="literal",
            allow_rotation=True,
            allow_position=False,
        )

        for axis, (got, want) in enumerate(zip(obj.location, bind)):
            self.assertAlmostEqual(got, want, places=5, msg=f"location axis {axis}")
        expected_rot = (1.0, 0.0, 0.0, 0.0)
        for axis, (got, want) in enumerate(zip(obj.rotation_quaternion, expected_rot)):
            self.assertAlmostEqual(got, want, places=5, msg=f"rotation axis {axis}")

    def test_apply_animation_pose_does_not_position_incompatible_duplicate_hash(self) -> None:
        root = self._make_object("StarBreaker Test", (0.0, 0.0, 0.0))
        incompatible = self._make_object("shared_node", (10.0, 0.0, 0.0))
        compatible = self._make_object("shared_node_001", (0.0, 0.0, 0.0))
        root.children_recursive = [incompatible, compatible]
        source_hash = f"0x{zlib.crc32(b'shared_node') & 0xFFFFFFFF:08X}"
        clip = {
            "bones": {
                source_hash: {
                    "position": [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0]],
                    "rotation": [[1.0, 0.0, 0.0, 0.0], [0.707, 0.707, 0.0, 0.0]],
                }
            }
        }

        self.package_ops._apply_animation_pose(root, clip, 1)

        self.assertEqual(incompatible.location, (10.0, 0.0, 0.0))
        self.assertEqual(compatible.location, (1.0, 0.0, 0.0))
        for got, want in zip(incompatible.rotation_quaternion, (0.707, 0.707, 0.0, 0.0)):
            self.assertAlmostEqual(got, want, places=5)

    # ---- Phase 39: layered-Action helpers ---------------------------

    def test_action_fcurves_handles_legacy_action(self) -> None:
        """Pre-Blender-4.4 Actions expose `Action.fcurves` directly.
        The helper must return that collection unchanged.
        """
        legacy_fcurves = ["fc_loc_x", "fc_loc_y", "fc_loc_z", "fc_quat_w"]
        action = types.SimpleNamespace(fcurves=legacy_fcurves)
        result = self.package_ops._action_fcurves(action)
        self.assertEqual(result, legacy_fcurves)

    def test_action_fcurves_walks_layered_channelbag(self) -> None:
        """Blender 5.1 Actions have no `Action.fcurves`; fcurves live on
        `action.layers[*].strips[*].channelbag(slot).fcurves`. The helper
        must enumerate them via the layered API.
        """
        slot = object()
        cb_fcurves = ["fc_loc_x", "fc_loc_y", "fc_quat_w"]
        channelbag = types.SimpleNamespace(fcurves=cb_fcurves)
        strip = types.SimpleNamespace(
            channelbag=lambda s, ensure=False: channelbag if s is slot else None
        )
        layer = types.SimpleNamespace(strips=[strip])
        action = types.SimpleNamespace(layers=[layer], slots=[slot])
        # Make sure attempting to access `.fcurves` does NOT yield the
        # legacy attribute.
        self.assertFalse(hasattr(action, "fcurves"))
        result = self.package_ops._action_fcurves(action)
        self.assertEqual(result, cb_fcurves)

    def test_action_groups_collection_returns_layered_channelbag_groups(self) -> None:
        """The Phase 39 regression: `Action.groups` is removed in Blender
        5.1 and grouping must come from the layered channelbag instead.
        Looking up `action.groups` directly used to abort the Insert
        Action loop after the first bone; the helper must transparently
        return the channelbag's groups collection.
        """

        class _Groups:
            def __init__(self) -> None:
                self._items: dict[str, object] = {}

            def get(self, name: str) -> object | None:
                return self._items.get(name)

            def new(self, name: str) -> object:
                grp = object()
                self._items[name] = grp
                return grp

        cb_groups = _Groups()
        slot = object()
        channelbag = types.SimpleNamespace(groups=cb_groups)
        strip = types.SimpleNamespace(
            channelbag=lambda s, ensure=False: channelbag if s is slot else None
        )
        layer = types.SimpleNamespace(strips=[strip])
        action = types.SimpleNamespace(layers=[layer], slots=[slot])
        self.assertFalse(hasattr(action, "groups"))
        result = self.package_ops._action_groups_collection(action)
        self.assertIs(result, cb_groups)
        # The helper must support the regular Insert-Action call sequence:
        # caller does `groups.get(name)` → falsy → `groups.new(name)`.
        self.assertIsNone(result.get("BoneA"))
        new_group = result.new("BoneA")
        self.assertIs(result.get("BoneA"), new_group)

    def test_action_groups_collection_returns_none_when_no_data(self) -> None:
        """A freshly-created layered Action with no keyframes inserted
        yet has no slots/channelbags. The helper must return None
        instead of raising — callers then skip grouping silently.
        """
        action = types.SimpleNamespace(layers=[], slots=[])
        self.assertIsNone(self.package_ops._action_groups_collection(action))

    def test_endpoint_policy_literal_picks_first_at_frame_zero(self) -> None:
        obj = self._make_object("Wing_Rotator_Top_Right", _TOP_RIGHT_BIND)
        channel = {
            "rotation": [[0.999, 0.0, -0.044, 0.0], [0.866, 0.0, -0.500, 0.0]],
            "position": [_TOP_RIGHT_POS_FIRST, _TOP_RIGHT_POS_LAST],
        }
        self.package_ops._apply_best_channel_transform(
            obj,
            self._bind_data(_TOP_RIGHT_BIND),
            channel,
            frame_index=0,
            endpoint_policy="literal",
        )
        # At frame 0 the literal policy picks pos[0]. This endpoint is
        # bind-equivalent, so CAF quantization residual is snapped back
        # to the stored bind pose.
        for axis, (got, want) in enumerate(zip(obj.location, _TOP_RIGHT_BIND)):
            self.assertAlmostEqual(got, want, places=5, msg=f"axis {axis}")
        # Rotation at frame 0 is bind-equivalent (~5° tilt).
        self.assertAlmostEqual(obj.rotation_quaternion[0], 0.999, places=3)

    def test_rotation_sample_writes_quaternion_unchanged(self) -> None:
        obj = self._make_object("Wing_Mechanism_Top_Left", (0.0, 0.0, 0.0))
        channel = {
            "rotation": [[1.0, 0.0, 0.0, 0.0], [0.985, 0.174, 0.0, 0.0]],
            "position": [],
        }
        self.package_ops._apply_best_channel_transform(
            obj,
            self._bind_data((0.0, 0.0, 0.0)),
            channel,
            frame_index=1,
            endpoint_policy="literal",
        )
        self.assertEqual(obj.rotation_mode, "QUATERNION")
        for got, want in zip(obj.rotation_quaternion, (0.985, 0.174, 0.0, 0.0)):
            self.assertAlmostEqual(got, want, places=5)

    def test_fragment_tagged_cyclic_clip_targets_mid_transition_time(self) -> None:
        clip = {
            "fragments": [{"frag_tags": ["Open"], "animations": [{"name": "canopy_open"}]}],
            "bones": {
                "0x00000001": {
                    "position": [[0.0, 0.0, 0.0], [0.0, 2.0, 0.0], [0.0, 0.1, 0.0]],
                    "position_time": [0.0, 36.5, 75.0],
                },
                "0x00000002": {
                    "position": [[1.0, 0.0, 0.0], [1.0, -3.0, 0.0], [1.0, -0.1, 0.0]],
                    "position_time": [0.0, 36.5, 75.0],
                },
            },
        }

        self.assertEqual(self.package_ops._clip_cyclic_transition_target_frame(clip), 36.5)

    def test_cyclic_target_requires_source_fragment_metadata(self) -> None:
        clip = {
            "bones": {
                "0x00000001": {
                    "position": [[0.0, 0.0, 0.0], [0.0, 2.0, 0.0], [0.0, 0.1, 0.0]],
                    "position_time": [0.0, 36.5, 75.0],
                }
            }
        }

        self.assertIsNone(self.package_ops._clip_cyclic_transition_target_frame(clip))

    def test_mixed_cyclic_clip_keeps_literal_endpoint(self) -> None:
        clip = {
            "fragments": [{"frag_tags": ["Deploy"], "animations": [{"name": "landing_gear_extend"}]}],
            "bones": {
                "0x00000001": {
                    "position": [[0.0, 0.0, 0.0], [0.0, 2.0, 0.0], [0.0, 0.1, 0.0]],
                    "position_time": [0.0, 50.0, 100.0],
                },
                "0x00000002": {
                    "position": [[0.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 2.0, 0.0]],
                    "position_time": [0.0, 50.0, 100.0],
                },
                "0x00000003": {
                    "position": [[0.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 2.0, 0.0]],
                    "position_time": [0.0, 50.0, 100.0],
                },
            },
        }

        self.assertIsNone(self.package_ops._clip_cyclic_transition_target_frame(clip))

    def test_fragment_endpoint_policy_maps_state_tags_to_transition(self) -> None:
        deploy = {
            "fragment": "Landing_Gear",
            "frag_tags": ["Deploy"],
            "animations": [{"name": "landing_gear_extend"}],
        }
        retract = {
            "fragment": "Landing_Gear",
            "frag_tags": ["Retract"],
            "animations": [{"name": "landing_gear_extend", "speed": -1}],
        }

        # Forward fragment (Deploy): snap_first -> start, snap_last -> end.
        self.assertEqual(
            self.package_ops._fragment_endpoint_policy(deploy, "snap_first"),
            "transition_start",
        )
        self.assertEqual(
            self.package_ops._fragment_endpoint_policy(deploy, "snap_last"),
            "transition_end",
        )
        # Reverse-playback fragment (Retract, speed=-1): mapping flips.
        self.assertEqual(
            self.package_ops._fragment_endpoint_policy(retract, "snap_first"),
            "transition_end",
        )
        self.assertEqual(
            self.package_ops._fragment_endpoint_policy(retract, "snap_last"),
            "transition_start",
        )

    def test_fragment_endpoint_policy_uses_semantic_reverse_when_speed_missing(self) -> None:
        deploy_with_swapped_clip = {
            "fragment": "Wings",
            "frag_tags": ["Deploy"],
            "animations": [{"name": "drak_corsair_wings_retract"}],
        }
        retract_with_swapped_clip = {
            "fragment": "Wings",
            "frag_tags": ["Retract"],
            "animations": [{"name": "drak_corsair_wings_deploy"}],
        }

        # Missing speed metadata, but semantic mismatch indicates reverse.
        self.assertEqual(
            self.package_ops._fragment_endpoint_policy(deploy_with_swapped_clip, "snap_first"),
            "transition_end",
        )
        self.assertEqual(
            self.package_ops._fragment_endpoint_policy(deploy_with_swapped_clip, "snap_last"),
            "transition_start",
        )
        self.assertEqual(
            self.package_ops._fragment_endpoint_policy(retract_with_swapped_clip, "snap_first"),
            "transition_end",
        )
        self.assertEqual(
            self.package_ops._fragment_endpoint_policy(retract_with_swapped_clip, "snap_last"),
            "transition_start",
        )

    def test_fragment_endpoint_policy_prefers_explicit_speed_over_semantics(self) -> None:
        deploy_with_explicit_forward_speed = {
            "fragment": "Wings",
            "frag_tags": ["Deploy"],
            "animations": [{"name": "drak_corsair_wings_retract", "speed": 1.0}],
        }

        # Explicit speed metadata is authoritative and keeps forward mapping.
        self.assertEqual(
            self.package_ops._fragment_endpoint_policy(deploy_with_explicit_forward_speed, "snap_first"),
            "transition_start",
        )
        self.assertEqual(
            self.package_ops._fragment_endpoint_policy(deploy_with_explicit_forward_speed, "snap_last"),
            "transition_end",
        )

    def test_action_mode_uses_semantic_reverse_playback_fallback(self) -> None:
        clip = {"name": "drak_corsair_wings_retract", "bones": {}}
        fragment = {
            "fragment": "Wings",
            "frag_tags": ["Deploy"],
            "animations": [{"name": "drak_corsair_wings_retract"}],
        }
        package_root = _StubObject("package-root")
        package = object()

        captured: dict[str, object] = {}
        original_load = self.package_ops._load_package_from_root
        original_find = self.package_ops._find_animation_selection
        original_apply = self.package_ops._apply_animation_mode_for_clip
        original_mode_map = self.package_ops.package_animation_mode_map
        try:
            self.package_ops._load_package_from_root = lambda _root: package
            self.package_ops._find_animation_selection = lambda _package, _name: (clip, fragment)
            self.package_ops.package_animation_mode_map = lambda _root: {}

            def _fake_apply(
                context,
                root,
                package_bundle,
                clip_data,
                mode,
                animation_name=None,
                fragment=None,
                reverse_playback=False,
                fps_policy="adapt_scene",
            ):
                captured["reverse_playback"] = reverse_playback
                captured["mode"] = mode
                captured["animation_name"] = animation_name
                return 1

            self.package_ops._apply_animation_mode_for_clip = _fake_apply
            updated = self.package_ops.apply_animation_mode_to_package_root(
                context=types.SimpleNamespace(scene=types.SimpleNamespace(frame_set=lambda *_a, **_kw: None)),
                package_root=package_root,
                animation_name="fragment:0:drak_corsair_wings_retract",
                mode="action",
            )
        finally:
            self.package_ops._load_package_from_root = original_load
            self.package_ops._find_animation_selection = original_find
            self.package_ops._apply_animation_mode_for_clip = original_apply
            self.package_ops.package_animation_mode_map = original_mode_map

        self.assertEqual(updated, 1)
        self.assertEqual(captured.get("mode"), "action")
        self.assertEqual(captured.get("animation_name"), "fragment:0:drak_corsair_wings_retract")
        self.assertTrue(captured.get("reverse_playback"))

    def test_reverse_snap_first_uses_cyclic_target_for_transition_end(self) -> None:
        clip = {
            "name": "landing_gear_extend",
            "source_fragment": {
                "fragment": "Landing_Gear",
                "frag_tags": ["Retract"],
                "animations": [{"name": "landing_gear_extend", "speed": -1}],
            },
        }
        capture: dict[str, object] = {}
        original_apply = self.package_ops._apply_animation_pose
        original_target = self.package_ops._clip_cyclic_transition_target_frame
        try:
            self.package_ops._clip_cyclic_transition_target_frame = lambda _clip: 36.5

            def _fake_apply(
                package_root,
                clip_data,
                frame_index,
                endpoint_policy,
                target_frame=None,
                anchor_frame=None,
                targets=None,
            ):
                capture["frame_index"] = frame_index
                capture["endpoint_policy"] = endpoint_policy
                capture["target_frame"] = target_frame
                capture["anchor_frame"] = anchor_frame
                return 1

            self.package_ops._apply_animation_pose = _fake_apply
            updated = self.package_ops._apply_animation_mode_for_clip(
                context=None,
                package_root=object(),
                package=object(),
                clip=clip,
                mode="snap_first",
                fragment=clip["source_fragment"],
                reverse_playback=True,
            )
        finally:
            self.package_ops._apply_animation_pose = original_apply
            self.package_ops._clip_cyclic_transition_target_frame = original_target

        self.assertEqual(updated, 1)
        self.assertEqual(capture["frame_index"], 0)
        self.assertEqual(capture["endpoint_policy"], "transition_end")
        self.assertEqual(capture["target_frame"], 36.5)
        self.assertEqual(capture["anchor_frame"], 36.5)

    def test_retract_ends_at_the_last_key_when_doors_open_and_shut_again(self) -> None:
        """Reliant: the bay doors start shut, open for the gear, and shut again."""
        shut, wide = [1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0]

        def _snap_last(tag: str) -> tuple[float, ...]:
            door = self._make_object("bay_door", (0.0, 0.0, 0.0))
            fragment = {"fragment": "Landing_Gear", "frag_tags": [tag], "animations": [{"name": "gear"}]}
            channel = {"rotation": [shut, wide, shut], "rotation_time": [0.0, 30.0, 60.0]}
            clip = {"name": "gear", "fragments": [fragment], "bones": {"0x00000001": channel}}
            bind = self._bind_data((0.0, 0.0, 0.0))
            with patch.object(
                self.package_ops, "_animation_bone_candidates",
                lambda *_: ([(door, "0x00000001", bind, channel)], {}, "identity"),
            ):
                self.package_ops._apply_animation_mode_for_clip(
                    None, door, None, clip, "snap_last", fragment=fragment
                )
            return door.rotation_quaternion

        self.assertEqual(_snap_last("Retract"), tuple(shut))
        self.assertEqual(_snap_last("Deploy"), tuple(wide))

    def test_paired_clip_fallback_uses_fragment_transition_policy(self) -> None:
        primary_clip = {"name": "landing_gear_retract.caf", "bones": {}}
        paired_fragment = {
            "frag_tags": ["Retract"],
            "animations": [{"name": "landing_gear_deploy", "speed": -1}],
        }
        paired_clip = {
            "name": "landing_gear_deploy.caf",
            "bones": {"001": {"rotation": [[1, 0, 0, 0]]}},
            "source_fragment": paired_fragment,
        }

        calls: list[dict[str, object]] = []
        original_apply = self.package_ops._apply_animation_pose
        original_pair = self.package_ops._paired_clip_for_snap
        original_target = self.package_ops._clip_cyclic_transition_target_frame
        try:
            self.package_ops._paired_clip_for_snap = lambda package, clip, frame: (paired_clip, -1)
            self.package_ops._clip_cyclic_transition_target_frame = (
                lambda clip_data: 24.0 if clip_data is paired_clip else None
            )

            def _fake_apply(
                package_root,
                clip_data,
                frame_index,
                endpoint_policy,
                target_frame=None,
                anchor_frame=None,
                targets=None,
            ):
                calls.append(
                    {
                        "clip": clip_data,
                        "frame_index": frame_index,
                        "endpoint_policy": endpoint_policy,
                        "target_frame": target_frame,
                        "anchor_frame": anchor_frame,
                    }
                )
                return 0 if len(calls) == 1 else 1

            self.package_ops._apply_animation_pose = _fake_apply
            updated = self.package_ops._apply_animation_mode_for_clip(
                context=None,
                package_root=object(),
                package=object(),
                clip=primary_clip,
                mode="snap_first",
                fragment=paired_fragment,
                reverse_playback=True,
            )
        finally:
            self.package_ops._apply_animation_pose = original_apply
            self.package_ops._paired_clip_for_snap = original_pair
            self.package_ops._clip_cyclic_transition_target_frame = original_target

        self.assertEqual(updated, 1)
        self.assertEqual(len(calls), 2)
        fallback = calls[1]
        self.assertIs(fallback["clip"], paired_clip)
        self.assertEqual(fallback["endpoint_policy"], "transition_end")
        self.assertEqual(fallback["frame_index"], -1)
        self.assertEqual(fallback["target_frame"], 24.0)
        self.assertEqual(fallback["anchor_frame"], 24.0)

    def test_target_frame_snap_opens_from_bind_anchored_start(self) -> None:
        # snap_last on a cyclic clip whose first sample is
        # bind-aligned (the bone's resting state in clip-frame) and
        # whose target frame holds the deployed pose: anchor must be
        # the bind-nearer endpoint (here the first sample), so
        # `result = bind + (target - first)` lands at the target.
        obj = self._make_object("Canopy_Front", (0.0, 0.0, 0.0))
        channel = {
            "position": [[0.0, 0.0, 0.0], [0.0, 2.0, 0.0], [0.0, 0.1, 0.0]],
            "position_time": [0.0, 36.5, 75.0],
        }

        self.package_ops._apply_best_channel_transform(
            obj,
            self._bind_data((0.0, 0.0, 0.0)),
            channel,
            frame_index=-1,
            endpoint_policy="literal",
            target_frame=36.5,
            anchor_frame=36.5,
        )

        self.assertEqual(obj.location, (0.0, 2.0, 0.0))

    def test_target_frame_snap_closes_to_bind_when_target_is_reference(self) -> None:
        obj = self._make_object("Canopy_Front", (0.0, 0.0, 0.0))
        channel = {
            "position": [[0.0, 2.0, 0.0], [0.0, 0.0, 0.0], [0.0, 2.0, 0.0]],
            "position_time": [0.0, 36.5, 75.0],
        }

        self.package_ops._apply_best_channel_transform(
            obj,
            self._bind_data((0.0, 0.0, 0.0)),
            channel,
            frame_index=-1,
            endpoint_policy="literal",
            target_frame=36.5,
            anchor_frame=36.5,
        )

        self.assertEqual(obj.location, (0.0, 0.0, 0.0))

    def test_snap_first_can_use_target_frame_as_anchor_reference(self) -> None:
        obj = self._make_object("Canopy_Front", (0.0, 0.0, 0.0))
        channel = {
            "position": [[0.0, 2.0, 0.0], [0.0, 0.0, 0.0], [0.0, 2.0, 0.0]],
            "position_time": [0.0, 36.5, 75.0],
        }

        self.package_ops._apply_best_channel_transform(
            obj,
            self._bind_data((0.0, 0.0, 0.0)),
            channel,
            frame_index=0,
            endpoint_policy="literal",
            anchor_frame=36.5,
        )

        self.assertEqual(obj.location, (0.0, 2.0, 0.0))

    # ---- Phase 53 hotfix: clip-root-frame DBA fields are research-only --

    def test_clip_start_position_does_not_displace_per_bone_anchor(self) -> None:
        """Regression: Phase 53 originally consumed DBA `start_position`
        as a per-bone anchor, which displaced bones whose first
        authored sample was not at the clip-root origin (Scorpius
        landing_gear_deploy: bones "completely separated"). The DBA
        fields are clip-root-frame, not parent-local, so they are
        plumbed through scene.json but not used per-bone. Anchor
        selection must remain a bind-distance choice between
        `first_sample` and the `anchor_frame` sample.
        """
        obj = self._make_object("BONE_Back_Piston_Lower", (0.0, 0.0, 0.0))
        channel = {
            # First sample is bind-aligned; target deploys the bone.
            "position": [[0.0, 0.0, 0.0], [0.0, 0.5, 0.0], [0.0, 0.0, 0.0]],
            "position_time": [0.0, 36.5, 75.0],
        }
        self.package_ops._apply_best_channel_transform(
            obj,
            self._bind_data((0.0, 0.0, 0.0)),
            channel,
            frame_index=-1,
            endpoint_policy="literal",
            target_frame=36.5,
            anchor_frame=36.5,
        )
        # bind + (target - first) = (0, 0.5, 0) — not (0, 0, 0)+(0, 0.5, 0)
        # piled on a non-zero clip-root start.
        self.assertEqual(obj.location, (0.0, 0.5, 0.0))

    def test_drak_door_cyclic_returns_to_bind_via_first_sample_anchor(self) -> None:
        """DRAK Clipper shape: cyclic rotation that returns to identity.
        Without the retired `_channel_other_endpoint` heuristic, the
        first-sample anchor leaves snap_last at bind even when a
        mid-clip extreme is present.
        """
        obj = self._make_object("door_lower_anim", (0.0, 0.0, 0.0))
        bind = self._bind_data((0.0, 0.0, 0.0))
        channel = {
            "rotation": [
                [1.0, 0.0, 0.0, 0.0],
                [0.707, 0.707, 0.0, 0.0],
                [1.0, 0.0, 0.0, 0.0],
            ],
            "rotation_time": [0.0, 36.5, 75.0],
        }
        self.package_ops._apply_best_channel_transform(
            obj,
            bind,
            channel,
            frame_index=-1,
            endpoint_policy="transition_end",
        )
        for actual, expected in zip(obj.rotation_quaternion, (1.0, 0.0, 0.0, 0.0)):
            self.assertAlmostEqual(actual, expected, places=5)

    def test_literal_snap_last_picks_last_sample_as_anchor_when_last_is_nearer_bind(self) -> None:
        """Regression guard for DRAK Clipper swingarm pattern.
        snap_last on a literal clip where `last_pos ≈ bind` and
        `first_pos` is far away: the bind-distance pick must choose
        `last` as anchor so the result is bind + (last - last) = bind,
        not bind + (last - first) = displaced.
        """
        obj = self._make_object("swingarm_big_anim", (0.0, 0.1, 0.53))
        bind = self._bind_data((0.0, 0.1, 0.53))
        channel = {
            # first ≈ retracted (far), last ≈ bind (deployed rest pose)
            "position": [[0.0, 0.1, -1.0], [0.0, 0.1, 0.53]],
            "position_time": [0.0, 75.0],
        }
        self.package_ops._apply_best_channel_transform(
            obj,
            bind,
            channel,
            frame_index=-1,
            endpoint_policy="literal",
        )
        # verbatim last = (0, 0.1, 0.53) = bind → no displacement
        for actual, expected in zip(obj.location, (0.0, 0.1, 0.53)):
            self.assertAlmostEqual(actual, expected, places=4)

    def test_caf_only_clip_uses_first_sample_anchor(self) -> None:
        """CAF-only clips have no DBA metadata. Positions use verbatim
        sample (absolute parent-local); rotations use verbatim sample.
        """
        obj = self._make_object("wing_pivot", (0.0, 0.0, 0.0))
        bind = self._bind_data((0.0, 0.0, 0.0))
        channel = {
            "rotation": [[1.0, 0.0, 0.0, 0.0], [0.707, 0.0, 0.707, 0.0]],
            "position": [[0.0, 1.5, 0.0], [0.0, 5.5, 0.0]],
        }
        self.package_ops._apply_best_channel_transform(
            obj,
            bind,
            channel,
            frame_index=-1,
            endpoint_policy="transition_end",
        )
        # verbatim last position = (0, 5.5, 0) regardless of bind or first
        self.assertEqual(obj.location, (0.0, 5.5, 0.0))
        for actual, expected in zip(obj.rotation_quaternion, (0.707, 0.0, 0.707, 0.0)):
            self.assertAlmostEqual(actual, expected, places=5)

if __name__ == "__main__":  # pragma: no cover
    unittest.main()
