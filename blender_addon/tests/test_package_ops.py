from __future__ import annotations

import json
from pathlib import Path
import sys
import tempfile
import types
import unittest
from unittest import mock


ADDON_ROOT = Path(__file__).resolve().parent.parent / "starbreaker_addon"
# An absolute folder that is never read: `/tmp` on POSIX, `<drive>:\tmp` on
# Windows (where `/tmp` has no drive and so is not absolute).
FAKE_ROOT = Path(Path.cwd().anchor) / "tmp"


class FakeObject(dict):
    def __init__(self, name: str, **props):
        super().__init__(props)
        self.name = name
        self.parent = None
        self.children: list[FakeObject] = []
        self.type = "EMPTY"
        self.material_slots = []
        self.modifiers = []

    @property
    def children_recursive(self) -> list[FakeObject]:
        result: list[FakeObject] = []
        stack = list(self.children)
        while stack:
            child = stack.pop()
            result.append(child)
            stack.extend(child.children)
        return result


class FakeObjects(list):
    def __init__(self, items: list[FakeObject] | None = None):
        super().__init__(items or [])
        self.removed: list[tuple[str, bool]] = []

    def remove(self, obj, do_unlink: bool = False):  # noqa: A003 - matches bpy API name
        self.removed.append((obj.name, do_unlink))
        if obj in self:
            super().remove(obj)


class FakeMaterial(dict):
    def __init__(self, name: str, *, library=None, **props):
        super().__init__(props)
        self.name = name
        self.library = library
        self.node_tree = None

    def copy(self):
        clone = FakeMaterial(self.name, library=self.library, **dict(self))
        clone.node_tree = self.node_tree.copy() if self.node_tree is not None else None
        return clone


class FakeSlot:
    def __init__(self, material=None):
        self.material = material


class FakeModifier:
    def __init__(self, name: str, type: str, strength: float = 0.0):  # noqa: A002 - matches bpy API
        self.name = name
        self.type = type
        self.strength = strength


class FakeSocket:
    def __init__(self, default_value: float):
        self.default_value = default_value


class FakeNode:
    def __init__(
        self,
        emission_strength: float,
        *,
        label: str = "",
        include_emission: bool = True,
        emission_color=(1.0, 1.0, 1.0, 1.0),
        palette_color=(0.0, 0.0, 0.0, 1.0),
    ):
        self.bl_idname = "ShaderNodeGroup"
        self.label = label
        self.name = label or "Group"
        self.inputs = {"Palette Color": FakeSocket(palette_color)}
        if include_emission:
            self.inputs.update(
                {
                    "Emission Strength": FakeSocket(emission_strength),
                    "Emission Color": FakeSocket(emission_color),
                }
            )


class FakeNodeTree:
    def __init__(
        self,
        emission_strength: float,
        *,
        emission_color=(1.0, 1.0, 1.0, 1.0),
        palette_color=(0.0, 0.0, 0.0, 1.0),
    ):
        self.nodes = [
            FakeNode(emission_strength, label="StarBreaker Illum", emission_color=emission_color, palette_color=palette_color),
            FakeNode(emission_strength, label="Primary Layer", include_emission=False, palette_color=palette_color),
        ]

    def copy(self):
        return FakeNodeTree(
            self.nodes[0].inputs["Emission Strength"].default_value,
            emission_color=self.nodes[0].inputs["Emission Color"].default_value,
            palette_color=self.nodes[1].inputs["Palette Color"].default_value,
        )


class FakeUVLayer:
    def __init__(self, name: str):
        self.name = name
        self.active_render = False


class FakeUVLayers(list):
    def __init__(self, names: list[str], active_index: int = -1):
        super().__init__(FakeUVLayer(name) for name in names)
        self.active_index = active_index

    @property
    def active(self):
        if 0 <= self.active_index < len(self):
            return self[self.active_index]
        return None

    def find(self, name: str) -> int:
        for index, layer in enumerate(self):
            if layer.name == name:
                return index
        return -1


class FakeMeshData:
    def __init__(
        self,
        uv_layers: FakeUVLayers | None = None,
        *,
        name: str = "Mesh",
        vertex_count: int = 0,
        polygon_count: int = 0,
    ):
        self.name = name
        self.uv_layers = uv_layers or FakeUVLayers([])
        self.vertices = [object() for _index in range(vertex_count)]
        self.polygons = [object() for _index in range(polygon_count)]
        self.update_tags: list[object] = []

    def update_tag(self, refresh=None):
        self.update_tags.append(refresh)


class FakeViewLayer:
    def __init__(self):
        self.update_count = 0

    def update(self):
        self.update_count += 1


def _load_package_ops() -> tuple[types.ModuleType, types.ModuleType]:
    bpy = sys.modules.get("bpy")
    if bpy is None:
        bpy = types.ModuleType("bpy")
        sys.modules["bpy"] = bpy
    bpy.types = types.SimpleNamespace(Context=object, Object=object, ID=object, Light=object)
    bpy.data = types.SimpleNamespace(objects=FakeObjects(), lights=[], images=[], node_groups=[], filepath="")
    bpy.path = types.SimpleNamespace(abspath=lambda path: path)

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

    def _load(name: str, path: Path) -> types.ModuleType:
        spec = __import__("importlib.util").util.spec_from_file_location(name, str(path))
        assert spec is not None and spec.loader is not None
        module = __import__("importlib.util").util.module_from_spec(spec)
        sys.modules[name] = module
        spec.loader.exec_module(module)
        return module

    _load("sb_pkg_test_runtime.constants", ADDON_ROOT / "runtime" / "constants.py")
    runtime_pkg = types.ModuleType("sb_pkg_test_runtime")
    runtime_pkg.__path__ = [str(ADDON_ROOT / "runtime")]
    sys.modules["sb_pkg_test_runtime"] = runtime_pkg

    addon_pkg = types.ModuleType("sb_pkg_test_addon")
    addon_pkg.__path__ = [str(ADDON_ROOT)]
    sys.modules["sb_pkg_test_addon"] = addon_pkg

    manifest_stub = types.ModuleType("sb_pkg_test_addon.manifest")

    class PackageBundle:
        @staticmethod
        def load(scene_path):
            return types.SimpleNamespace(
                scene_path=Path(scene_path),
                package_name="Test Package",
                load_material_sidecar=lambda _path: None,
            )

    manifest_stub.PackageBundle = PackageBundle
    class SceneInstanceRecord:
        def __init__(self, **kwargs):
            self.__dict__.update(kwargs)

        @classmethod
        def from_value(cls, value):
            return cls(**value)

    manifest_stub.SceneInstanceRecord = SceneInstanceRecord
    sys.modules["sb_pkg_test_addon.manifest"] = manifest_stub

    source = (ADDON_ROOT / "runtime" / "package_ops.py").read_text()
    source = source.replace("from ..manifest import", "from sb_pkg_test_addon.manifest import")
    source = source.replace("from .constants import", "from sb_pkg_test_runtime.constants import")
    module = types.ModuleType("sb_pkg_test_runtime.package_ops")
    module.__file__ = str(ADDON_ROOT / "runtime" / "package_ops.py")
    module.__package__ = "sb_pkg_test_runtime"
    sys.modules[module.__name__] = module
    exec(compile(source, module.__file__, "exec"), module.__dict__)
    return module, bpy


class PackageOpsTests(unittest.TestCase):
    def test_unknown_light_temperature_keeps_authored_color(self) -> None:
        from unittest.mock import patch
        light = FakeObject("synthetic")
        light.type = "POINT"
        light["starbreaker_light_temperature"] = 4321.0
        light[self.package_ops.PROP_LIGHT_STATES_JSON] = json.dumps({"defaultState": {
            "temperature": None, "use_temperature": True,
            "color": [0.25, 0.5, 0.75], "intensity_cd": 0.0}})
        utils = types.ModuleType("sb_pkg_test_runtime.importer.light_power")
        utils._light_energy_to_blender = lambda *args, **kwargs: 0.0
        with patch.dict(sys.modules, {utils.__name__: utils}):
            self.assertTrue(self.package_ops._apply_state_to_light(light, "defaultState"))
        self.assertEqual(light.color, (0.25, 0.5, 0.75))
        self.assertNotIn("starbreaker_light_temperature", light)

    def test_state_switch_uses_the_stored_engine_power_factor(self) -> None:
        # WOR-1331: every state uses the same engine rule as the import.
        from unittest.mock import patch
        light = FakeObject("synthetic")
        light.type = "POINT"
        light[self.package_ops.PROP_LIGHT_POWER_PER_INTENSITY] = 2.5
        light[self.package_ops.PROP_LIGHT_STATES_JSON] = json.dumps({"auxiliaryState": {
            "intensity_raw": 0.4, "intensity_cd": 600.0, "color": [1.0, 1.0, 1.0]}})
        calls = []
        utils = types.ModuleType("sb_pkg_test_runtime.importer.light_power")
        utils._light_energy_to_blender = lambda *args, **kwargs: calls.append(kwargs) or 7.0
        with patch.dict(sys.modules, {utils.__name__: utils}):
            self.assertTrue(self.package_ops._apply_state_to_light(light, "auxiliaryState"))
        self.assertEqual(calls[0]["power_per_intensity"], 2.5)
        self.assertEqual(calls[0]["intensity_raw"], 0.4)
        self.assertEqual(light.energy, 7.0)

    def test_a_style_missing_from_an_old_export_asks_for_a_re_export(self) -> None:
        # WOR-2150: an export older than the light_styles table.
        scene = types.SimpleNamespace(light_styles={}, light_styles_skipped=None)
        with self.assertRaisesRegex(RuntimeError, "re-export the package"):
            self.package_ops._is_strobe_state_payload({"light_style": 5}, scene)

    def test_a_style_of_a_skipped_table_is_steady(self) -> None:
        # WOR-2568: the exporter could not read the styles and said so.
        scene = types.SimpleNamespace(light_styles={}, light_styles_skipped="cache version 0x1")
        self.assertFalse(self.package_ops._is_strobe_state_payload({"light_style": 5}, scene))

    def test_a_style_in_the_table_reads_its_curve(self) -> None:
        scene = types.SimpleNamespace(light_styles={5: types.SimpleNamespace(blinks=True)}, light_styles_skipped=None)
        self.assertTrue(self.package_ops._is_strobe_state_payload({"light_style": 5}, scene))
        self.assertFalse(self.package_ops._is_strobe_state_payload({"light_style": None}, scene))

    @classmethod
    def setUpClass(cls) -> None:
        cls.package_ops, cls.bpy = _load_package_ops()

    def setUp(self) -> None:
        self.bpy.data.objects = FakeObjects()

    def test_decal_offset_control_enabled_detects_modifier_in_root_tree(self) -> None:
        package_root = FakeObject("StarBreaker RSI Aurora", starbreaker_package_root=True)
        child = FakeObject(
            "hull",
            starbreaker_material_sidecar="Data/Objects/Spaceships/Ships/RSI/aurora/exterior/aurora_ext_TEX0.materials.json",
        )
        child.modifiers = [FakeModifier("StarBreaker Decal Offset", "DISPLACE", 0.005)]
        child.parent = package_root
        package_root.children.append(child)

        self.assertTrue(self.package_ops.decal_offset_control_enabled(package_root))

    def test_decal_offset_sliders_update_only_the_selected_root(self) -> None:
        package_root = FakeObject("StarBreaker RSI Aurora", starbreaker_package_root=True)
        exterior = FakeObject(
            "hull",
            starbreaker_material_sidecar="Data/Objects/Spaceships/Ships/RSI/aurora/exterior/aurora_ext_TEX0.materials.json",
        )
        exterior.modifiers = [FakeModifier("StarBreaker Decal Offset", "DISPLACE", 0.005)]
        interior = FakeObject(
            "cooler",
            starbreaker_material_sidecar="Data/Objects/Spaceships/Coolers/small_component/lplt/cool_lplt_s01_pl03_TEX0.materials.json",
        )
        interior.modifiers = [FakeModifier("StarBreaker Decal Offset", "DISPLACE", 0.001)]
        other_root = FakeObject("StarBreaker MISC Razor", starbreaker_package_root=True)
        other = FakeObject(
            "other_hull",
            starbreaker_material_sidecar="Data/Objects/Spaceships/Ships/MISC/razor/exterior/razor_ext_TEX0.materials.json",
        )
        other.modifiers = [FakeModifier("StarBreaker Decal Offset", "DISPLACE", 0.005)]
        exterior.parent = package_root
        interior.parent = package_root
        other.parent = other_root
        package_root.children.extend([exterior, interior])
        other_root.children.append(other)

        ops = self.package_ops
        self.assertEqual(ops.set_decal_offset_strength(package_root, ops.PROP_DECAL_OFFSET_EXTERNAL, 0.0075), 1)
        self.assertEqual(ops.set_decal_offset_strength(package_root, ops.PROP_DECAL_OFFSET_INTERNAL, 0.0025), 1)

        self.assertAlmostEqual(exterior.modifiers[0].strength, 0.0075)
        self.assertAlmostEqual(interior.modifiers[0].strength, 0.0025)
        self.assertAlmostEqual(other.modifiers[0].strength, 0.005)

    def test_decal_offset_slider_uses_instance_sidecar_when_object_prop_missing(self) -> None:
        package_root = FakeObject("StarBreaker RSI Aurora", starbreaker_package_root=True)
        child = FakeObject(
            "weapon",
            starbreaker_instance_json=json.dumps(
                {
                    "material_sidecar": "Data/Objects/Spaceships/Weapons/KLWE/KLWE_las_rep_s1-3_TEX0.materials.json",
                }
            ),
        )
        child.modifiers = [FakeModifier("StarBreaker Decal Offset", "DISPLACE", 0.001)]
        child.parent = package_root
        package_root.children.append(child)

        updated = self.package_ops.set_decal_offset_strength(
            package_root, self.package_ops.PROP_DECAL_OFFSET_INTERNAL, 0.003
        )

        self.assertEqual(updated, 1)
        self.assertAlmostEqual(child.modifiers[0].strength, 0.003)

    def _small_ship(self) -> tuple[FakeObject, FakeObject, FakeObject]:
        """A package root with a hull and a cooler, both exported at 1 mm (a hull under 16 m)."""
        package_root = FakeObject("StarBreaker small", starbreaker_package_root=True)
        hull = FakeObject("hull", starbreaker_material_sidecar="Data/Objects/Spaceships/Ships/X/ext_TEX0.materials.json")
        cooler = FakeObject("cooler", starbreaker_material_sidecar="Data/Objects/Spaceships/Coolers/c_TEX0.materials.json")
        for child in (hull, cooler):
            child.modifiers = [FakeModifier("StarBreaker Decal Offset", "DISPLACE", 0.001)]
            child.parent = package_root
            package_root.children.append(child)
        return package_root, hull, cooler

    def test_interior_decal_slider_leaves_a_small_hull_at_its_exported_lift(self) -> None:
        package_root, hull, cooler = self._small_ship()
        ops = self.package_ops

        self.assertAlmostEqual(ops.decal_offset_strength(package_root, ops.PROP_DECAL_OFFSET_EXTERNAL), 0.001)
        ops.set_decal_offset_strength(package_root, ops.PROP_DECAL_OFFSET_INTERNAL, 0.002)

        self.assertAlmostEqual(hull.modifiers[0].strength, 0.001)
        self.assertAlmostEqual(cooler.modifiers[0].strength, 0.002)
        self.assertAlmostEqual(ops.decal_offset_strength(package_root, ops.PROP_DECAL_OFFSET_EXTERNAL), 0.001)
        self.assertAlmostEqual(ops.decal_offset_strength(package_root, ops.PROP_DECAL_OFFSET_INTERNAL), 0.002)

    def test_exterior_decal_slider_leaves_container_objects_alone(self) -> None:
        # The exporter gives an object-container brush the interior lift, also with a hull material file.
        package_root, hull, brush = self._small_ship()
        anchor = FakeObject("interior_cabin_000")
        anchor.parent = package_root
        package_root.children.append(anchor)
        package_root.children.remove(brush)
        brush["starbreaker_material_sidecar"] = hull["starbreaker_material_sidecar"]
        brush.parent = anchor
        anchor.children.append(brush)

        interior = types.SimpleNamespace(parent_entity_name="", name="cabin")
        package = types.SimpleNamespace(scene=types.SimpleNamespace(interiors=[interior]))
        with mock.patch.object(self.package_ops, "_load_package_from_root", return_value=package):
            self.package_ops.set_decal_offset_strength(
                package_root, self.package_ops.PROP_DECAL_OFFSET_EXTERNAL, 0.004
            )

        self.assertAlmostEqual(hull.modifiers[0].strength, 0.004)
        self.assertAlmostEqual(brush.modifiers[0].strength, 0.001)

    def test_decal_offset_strength_is_none_for_a_group_with_no_decals(self) -> None:
        package_root, hull, _cooler = self._small_ship()
        package_root.children.remove(hull)

        self.assertIsNone(
            self.package_ops.decal_offset_strength(package_root, self.package_ops.PROP_DECAL_OFFSET_EXTERNAL)
        )

    def test_apply_engine_glow_to_package_root_updates_targeted_materials(self) -> None:
        package_root = FakeObject(
            "Root",
            starbreaker_package_root=True,
            starbreaker_engine_glow_control=json.dumps(
                {
                    "targets": [
                        {
                            "geometry_path": "Data/Objects/Ships/Test/thruster.cga",
                            "mesh_asset": "Data/Objects/Ships/Test/thruster_LOD0.blend",
                            "material_sidecar": "Data/Objects/Ships/Test/root.materials.json",
                            "source_material_index": 4,
                        }
                    ]
                }
            ),
        )
        mesh = FakeObject("mesh")
        mesh.type = "MESH"
        mesh.parent = package_root
        mesh["starbreaker_instance_json"] = json.dumps(
            {
                "entity_name": "Test_Thruster",
                "geometry_path": None,
                "mesh_asset": "Data/Objects/Ships/Test/thruster_LOD0.blend",
            }
        )
        package_root.children.append(mesh)
        material = FakeMaterial(
            "Glow",
            starbreaker_material_sidecar="Data/Objects/Ships/Test/root.materials.json",
            starbreaker_submaterial_json=json.dumps(
                {
                    "index": 4,
                    "authored_attributes": [
                        {"name": "Emissive", "value": "0.25,0.5,0.75"},
                    ],
                }
            ),
        )
        material.node_tree = FakeNodeTree(2.0)
        mesh.material_slots = [FakeSlot(material)]
        mesh_2 = FakeObject("mesh_2")
        mesh_2.type = "MESH"
        mesh_2.parent = package_root
        mesh_2["starbreaker_instance_json"] = mesh["starbreaker_instance_json"]
        mesh_2.material_slots = [FakeSlot(material)]
        package_root.children.append(mesh_2)

        other_mesh = FakeObject("other_mesh")
        other_mesh.type = "MESH"
        other_mesh.parent = package_root
        other_mesh["starbreaker_instance_json"] = json.dumps(
            {
                "entity_name": "Test_Hull",
                "geometry_path": "Data/Objects/Ships/Test/hull.cga",
                "mesh_asset": "Data/Objects/Ships/Test/hull.blend",
            }
        )
        other_mesh.material_slots = [FakeSlot(material)]
        package_root.children.append(other_mesh)

        updated = self.package_ops.apply_engine_glow_to_package_root(package_root, 150.0)

        self.assertEqual(updated, 1)
        self.assertIsNot(mesh.material_slots[0].material, material)
        self.assertIs(mesh.material_slots[0].material, mesh_2.material_slots[0].material)
        self.assertIs(other_mesh.material_slots[0].material, material)
        self.assertAlmostEqual(mesh.material_slots[0].material.node_tree.nodes[0].inputs["Emission Strength"].default_value, 150.0)
        self.assertEqual(
            mesh.material_slots[0].material.node_tree.nodes[0].inputs["Emission Color"].default_value,
            (0.25, 0.5, 0.75, 1.0),
        )
        self.assertEqual(
            mesh.material_slots[0].material.node_tree.nodes[1].inputs["Palette Color"].default_value,
            (0.0, 0.0, 0.0, 1.0),
        )
        self.assertAlmostEqual(float(package_root.get("starbreaker_engine_glow_strength")), 150.0)

        self.package_ops.apply_engine_glow_to_package_root(package_root, 0.0)
        self.assertEqual(
            mesh.material_slots[0].material.node_tree.nodes[0].inputs["Emission Color"].default_value,
            (0.25, 0.5, 0.75, 1.0),
        )

    def _idle_engine_glow_package(self):
        package_root = FakeObject(
            "Root",
            starbreaker_package_root=True,
            starbreaker_engine_glow_control=json.dumps(
                {
                    "default_state": "idle",
                    "default_strength": 10.0,
                    "targets": [
                        {
                            "mesh_asset": "Data/Objects/Ships/Test/thruster_LOD0.blend",
                            "material_sidecar": "Data/Objects/Ships/Test/root.materials.json",
                            "source_material_index": 4,
                            "static_glow": 0.0,
                        }
                    ],
                }
            ),
            starbreaker_engine_glow_strength=10.0,
        )
        mesh = FakeObject("mesh")
        mesh.type = "MESH"
        mesh.parent = package_root
        mesh["starbreaker_instance_json"] = json.dumps(
            {"entity_name": "Test_Thruster", "mesh_asset": "Data/Objects/Ships/Test/thruster_LOD0.blend"}
        )
        package_root.children.append(mesh)
        material = FakeMaterial(
            "Glow",
            starbreaker_material_sidecar="Data/Objects/Ships/Test/root.materials.json",
            starbreaker_submaterial_json=json.dumps({"index": 4}),
        )
        # The translated graph's own Emission Strength: the static glow (0).
        material.node_tree = FakeNodeTree(0.0)
        mesh.material_slots = [FakeSlot(material)]
        return package_root, mesh, material

    def test_engine_glow_starts_idle_and_keeps_static_glow(self) -> None:
        # WOR-1967: an idle ship has no Thrust tag; default_strength is not written at import.
        package_root, mesh, material = self._idle_engine_glow_package()

        self.package_ops.sync_engine_glow(package_root)

        self.assertIs(mesh.material_slots[0].material, material)
        self.assertEqual(material.node_tree.nodes[0].inputs["Emission Strength"].default_value, 0.0)
        self.assertFalse(self.package_ops.engine_glow_on(package_root))

    def test_engine_glow_on_writes_strength_and_off_returns_to_static_glow(self) -> None:
        package_root, mesh, material = self._idle_engine_glow_package()

        self.package_ops.apply_engine_glow_to_package_root(package_root, 10.0)
        glow_copy = mesh.material_slots[0].material
        self.assertIsNot(glow_copy, material)
        self.assertEqual(glow_copy.node_tree.nodes[0].inputs["Emission Strength"].default_value, 10.0)
        self.assertTrue(self.package_ops.engine_glow_on(package_root))
        # A refresh keeps the engines on.
        glow_copy.node_tree.nodes[0].inputs["Emission Strength"].default_value = 0.0
        self.package_ops.sync_engine_glow(package_root)
        self.assertEqual(glow_copy.node_tree.nodes[0].inputs["Emission Strength"].default_value, 10.0)

        self.package_ops.apply_engine_glow_idle(package_root)
        self.assertEqual(glow_copy.node_tree.nodes[0].inputs["Emission Strength"].default_value, 0.0)
        self.assertFalse(self.package_ops.engine_glow_on(package_root))
        self.assertEqual(float(package_root.get("starbreaker_engine_glow_strength")), 10.0)
        self.assertEqual(material.node_tree.nodes[0].inputs["Emission Strength"].default_value, 0.0)

    def test_an_engine_glow_copy_of_another_material_is_made_again(self) -> None:
        ops = self.package_ops
        base = FakeMaterial("ship:Glow", starbreaker_material_source="translated", starbreaker_material_identity="abc")
        stale = FakeMaterial("ship:Glow__engine_glow", starbreaker_material_source="hand_port")
        stale[ops._ENGINE_GLOW_OVERRIDE_PROP] = True
        original = ops._find_engine_glow_override_material
        self.addCleanup(setattr, ops, "_find_engine_glow_override_material", original)
        # The copy is of another material of the same name (another paint, or a new export).
        ops._find_engine_glow_override_material = lambda key, base_name: stale
        cache: dict = {}
        copy = ops._material_for_engine_glow_slot(base, "side", 4, cache)
        self.assertIsNot(copy, stale)
        self.assertIsNot(copy, base)
        self.assertEqual(copy.get("starbreaker_material_source"), "translated")
        self.assertEqual(copy.name, "ship:Glow__engine_glow")
        self.assertNotEqual(stale.name, copy.name)
        self.assertIs(cache[("side", 4)], copy)
        # A copy of the same material is used again.
        ops._find_engine_glow_override_material = lambda key, base_name: copy
        self.assertIs(ops._material_for_engine_glow_slot(base, "side", 4, {}), copy)
        base["starbreaker_material_identity"] = "def"
        self.assertIsNot(ops._material_for_engine_glow_slot(base, "side", 4, {}), copy)

    def test_a_glow_copy_does_not_take_the_mark_of_the_exporter(self) -> None:
        # The add-on made the copy: with the mark, a later load would keep it as finished (WOR-3709).
        ops = self.package_ops
        makers = {
            "engine": lambda base: ops._material_for_engine_glow_slot(base, "side", 4, {}),
            "shared": lambda base: ops._material_for_shared_glow_slot(base, {}),
        }
        for name, make in makers.items():
            with self.subTest(glow=name):
                base = FakeMaterial("ship:Glow", starbreaker_material_writer="exporter:1")
                copy = make(base)
                self.assertIsNot(copy, base)
                self.assertNotIn("starbreaker_material_writer", copy)
                self.assertEqual(base["starbreaker_material_writer"], "exporter:1")

    def test_a_shared_glow_copy_of_another_material_is_made_again(self) -> None:
        ops = self.package_ops
        base = FakeMaterial("ship:Glow", starbreaker_material_source="translated", starbreaker_material_identity="abc")
        stale = FakeMaterial("ship:Glow__shared_glow")
        stale[ops._SHARED_GLOW_OVERRIDE_PROP] = True
        original = ops._find_shared_glow_override_material
        self.addCleanup(setattr, ops, "_find_shared_glow_override_material", original)
        ops._find_shared_glow_override_material = lambda material: stale
        copy = ops._material_for_shared_glow_slot(base, {})
        self.assertIsNot(copy, stale)
        self.assertEqual(copy.name, "ship:Glow__shared_glow")
        ops._find_shared_glow_override_material = lambda material: copy
        self.assertIs(ops._material_for_shared_glow_slot(base, {}), copy)
        base["starbreaker_material_identity"] = "def"
        self.assertIsNot(ops._material_for_shared_glow_slot(base, {}), copy)

    def test_shared_glow_control_enabled_discovers_mesh_decal_glow_targets(self) -> None:
        package_root = FakeObject("Root", starbreaker_package_root=True)
        mesh = FakeObject(
            "mesh",
            starbreaker_material_sidecar="Data/Objects/Ships/Test/root.materials.json",
        )
        mesh.type = "MESH"
        mesh.parent = package_root
        package_root.children.append(mesh)
        sidecar = types.SimpleNamespace(
            submaterials=[
                types.SimpleNamespace(
                    index=31,
                    submaterial_name="Decal_Glow_Linked",
                    blender_material_name="test:Decal_Glow_Linked",
                    shader_family="MeshDecal",
                    decoded_feature_flags=types.SimpleNamespace(
                        has_parallax_occlusion_mapping=False,
                        has_stencil_map=False,
                    ),
                    texture_slots=[
                        types.SimpleNamespace(
                            slot="TexSlot1",
                            export_path="Data/Textures/Ships/Test/Glows/glow_diff.png",
                        )
                    ],
                ),
                types.SimpleNamespace(
                    index=53,
                    submaterial_name="Glow_Thrusters",
                    blender_material_name="test:Glow_Thrusters",
                    shader_family="HardSurface",
                    decoded_feature_flags=types.SimpleNamespace(
                        has_parallax_occlusion_mapping=True,
                        has_stencil_map=False,
                    ),
                    texture_slots=[],
                ),
            ]
        )
        # The exporter writes the same list, in the order of the index (``shared_glow_root.rs``).
        first = types.SimpleNamespace(**{**vars(sidecar.submaterials[0]), "index": 7, "submaterial_name": "Decal_Glow_First"})
        sidecar.submaterials.append(first)
        package = types.SimpleNamespace(load_material_sidecar=lambda _path: sidecar)

        original_load = self.package_ops._load_package_from_root
        original_resolve = self.package_ops.resolve_package_scene_path
        try:
            self.package_ops._load_package_from_root = lambda _root: package
            # Blender lets the draw of a panel write nothing (WOR-4563).
            self.assertTrue(self.package_ops.shared_glow_control_enabled(package_root))
            self.assertEqual(self.package_ops.shared_glow_strength(package_root), 0.0)
            self.assertEqual(package_root, {"starbreaker_package_root": True})
            self.package_ops.refresh_shared_glow_targets(package_root)
            self.assertEqual(package_root, {"starbreaker_package_root": True})  # no files, so the root stays as it is
            self.package_ops.resolve_package_scene_path = lambda _root: Path(__file__)
            self.package_ops.refresh_shared_glow_targets(package_root)
        finally:
            self.package_ops.resolve_package_scene_path = original_resolve
            self.package_ops._load_package_from_root = original_load

        payload = json.loads(package_root["starbreaker_shared_glow_control"])
        self.assertEqual(payload["default_strength"], 0.0)
        self.assertEqual(payload["targets"], [
            {
                "blender_material_name": "test:Decal_Glow_Linked",
                "material_sidecar": "Data/Objects/Ships/Test/root.materials.json",
                "source_material_index": 7,
                "submaterial_name": "Decal_Glow_First",
            },
            {
                "blender_material_name": "test:Decal_Glow_Linked",
                "material_sidecar": "Data/Objects/Ships/Test/root.materials.json",
                "source_material_index": 31,
                "submaterial_name": "Decal_Glow_Linked",
            }
        ])

    def test_the_questions_of_the_panel_write_nothing(self) -> None:
        raw = {"default_strength": 5.0, "targets": [
            {"mesh_asset": "engine.blend", "material_sidecar": "Data/a.materials.json", "source_material_index": 4}]}
        control = types.SimpleNamespace(raw=raw, default_strength=5.0)
        package = types.SimpleNamespace(scene=types.SimpleNamespace(engine_glow_control=control))

        def missing(_root):
            raise RuntimeError("the export is gone")

        original_load = self.package_ops._load_package_from_root
        self.addCleanup(setattr, self.package_ops, "_load_package_from_root", original_load)
        for name, load, expected in (("export", lambda _root: package, (True, 5.0)), ("no export", missing, (False, 3.0))):
            with self.subTest(name):
                self.package_ops._load_package_from_root = load
                root = FakeObject("Root", starbreaker_package_root=True)
                engine = self.package_ops.engine_glow_control_enabled(root), self.package_ops.engine_glow_strength(root)
                self.assertEqual(engine, expected)
                self.assertFalse(self.package_ops.shared_glow_control_enabled(root))
                self.assertEqual(root, {"starbreaker_package_root": True})

    def test_apply_shared_glow_to_package_root_updates_only_shared_glow_decals(self) -> None:
        package_root = FakeObject("Root", starbreaker_package_root=True)
        target_material = FakeMaterial("drak_pitbull_ext:Decal_Glow_Unlinked#cf6835ab")
        target_material.node_tree = FakeNodeTree(0.16)
        thruster_material = FakeMaterial("drak_pitbull_ext:Glow_Thrusters__engine_glow")
        thruster_material.node_tree = FakeNodeTree(0.0)

        mesh = FakeObject(
            "mesh",
            starbreaker_material_sidecar="Data/Objects/Ships/Test/root.materials.json",
        )
        mesh.type = "MESH"
        mesh.parent = package_root
        mesh.material_slots = [FakeSlot(target_material)]
        package_root.children.append(mesh)

        mesh_2 = FakeObject(
            "mesh_2",
            starbreaker_material_sidecar="Data/Objects/Ships/Test/root.materials.json",
        )
        mesh_2.type = "MESH"
        mesh_2.parent = package_root
        mesh_2.material_slots = [FakeSlot(target_material)]
        package_root.children.append(mesh_2)

        thruster_mesh = FakeObject(
            "thruster_mesh",
            starbreaker_material_sidecar="Data/Objects/Ships/Test/root.materials.json",
        )
        thruster_mesh.type = "MESH"
        thruster_mesh.parent = package_root
        thruster_mesh.material_slots = [FakeSlot(thruster_material)]
        package_root.children.append(thruster_mesh)

        sidecar = types.SimpleNamespace(
            submaterials=[
                types.SimpleNamespace(
                    index=32,
                    submaterial_name="Decal_Glow_Unlinked",
                    blender_material_name="test:Decal_Glow_Unlinked",
                    shader_family="MeshDecal",
                    decoded_feature_flags=types.SimpleNamespace(
                        has_parallax_occlusion_mapping=False,
                        has_stencil_map=False,
                    ),
                    texture_slots=[
                        types.SimpleNamespace(
                            slot="TexSlot1",
                            export_path="Data/Textures/Ships/Test/Glows/glow_diff.png",
                        )
                    ],
                    raw={"authored_attributes": [{"name": "Glow", "value": "0.16"}]},
                ),
                types.SimpleNamespace(
                    index=53,
                    submaterial_name="Glow_Thrusters",
                    blender_material_name="test:Glow_Thrusters",
                    shader_family="HardSurface",
                    decoded_feature_flags=types.SimpleNamespace(
                        has_parallax_occlusion_mapping=True,
                        has_stencil_map=False,
                    ),
                    texture_slots=[],
                    raw={"authored_attributes": []},
                ),
            ]
        )
        package = types.SimpleNamespace(load_material_sidecar=lambda _path: sidecar)

        original_load = self.package_ops._load_package_from_root
        try:
            self.package_ops._load_package_from_root = lambda _root: package
            updated = self.package_ops.apply_shared_glow_to_package_root(package_root, 2.0)
        finally:
            self.package_ops._load_package_from_root = original_load

        self.assertEqual(updated, 1)
        self.assertIsNot(mesh.material_slots[0].material, target_material)
        self.assertIs(mesh.material_slots[0].material, mesh_2.material_slots[0].material)
        self.assertIs(thruster_mesh.material_slots[0].material, thruster_material)
        self.assertAlmostEqual(
            mesh.material_slots[0].material.node_tree.nodes[0].inputs["Emission Strength"].default_value,
            2.16,
        )
        self.assertAlmostEqual(
            thruster_mesh.material_slots[0].material.node_tree.nodes[0].inputs["Emission Strength"].default_value,
            0.0,
        )
        self.assertAlmostEqual(float(package_root.get("starbreaker_shared_glow_strength")), 2.0)

    def _shared_glow_package(self, *materials: FakeMaterial) -> tuple[FakeObject, list[FakeSlot], object]:
        """One object for each material, all of one glow decal that has an authored Glow of 0.16."""
        sidecar_path = "Data/Objects/Ships/Test/root.materials.json"
        package_root = FakeObject("Root", starbreaker_package_root=True)
        package_root["starbreaker_shared_glow_control"] = json.dumps(
            {"targets": [{"material_sidecar": sidecar_path, "source_material_index": 5}]})
        slots = []
        for number, material in enumerate(materials):
            mesh = FakeObject(f"mesh {number}", starbreaker_material_sidecar=sidecar_path)
            mesh.type, mesh.parent, mesh.material_slots = "MESH", package_root, [FakeSlot(material)]
            package_root.children.append(mesh)
            slots += mesh.material_slots
        submaterial = types.SimpleNamespace(
            index=5, submaterial_name="Glow", raw={"authored_attributes": [{"name": "Glow", "value": "0.16"}]})
        package = types.SimpleNamespace(
            load_material_sidecar=lambda _path: types.SimpleNamespace(submaterials=[submaterial]))
        for name, value in (("_load_package_from_root", lambda _root: package),
                            ("_source_submaterial_for_slot", lambda *_args: submaterial)):
            self.addCleanup(setattr, self.package_ops, name, getattr(self.package_ops, name))
            setattr(self.package_ops, name, value)
        return package_root, slots, submaterial

    def test_shared_glow_makes_no_copy_until_the_slider_leaves_zero(self) -> None:
        material = FakeMaterial("ship:Glow")
        material.node_tree = FakeNodeTree(0.16)
        package_root, (slot,), _submaterial = self._shared_glow_package(material)

        def glow() -> float:
            return slot.material.node_tree.nodes[0].inputs["Emission Strength"].default_value

        self.assertEqual(self.package_ops.apply_shared_glow_to_package_root(package_root, 0.0), 0)
        self.assertIs(slot.material, material)
        self.package_ops.apply_shared_glow_to_package_root(package_root, 2.0)
        copy = slot.material
        self.assertEqual(copy.name, "ship:Glow__shared_glow")
        self.assertAlmostEqual(glow(), 2.16)
        self.package_ops.apply_shared_glow_to_package_root(package_root, 0.0)
        self.assertIs(slot.material, copy)
        self.assertAlmostEqual(glow(), 0.16)
        self.assertAlmostEqual(material.node_tree.nodes[0].inputs["Emission Strength"].default_value, 0.16)

    def test_each_material_of_a_shared_glow_target_keeps_its_own_look(self) -> None:
        # Two paints of one glow decal, and the copy that a later pass made of a glow copy.
        materials = [FakeMaterial("ship:Glow#blue"), FakeMaterial("ship:Glow#red"),
                     FakeMaterial("ship:Glow#blue__shared_glow + Projector", starbreaker_shared_glow_override_material=True)]
        for material in materials:
            material.node_tree = FakeNodeTree(0.16)
        package_root, slots, _submaterial = self._shared_glow_package(*materials)
        self.package_ops.apply_shared_glow_to_package_root(package_root, 2.0)
        self.assertEqual([slot.material.name for slot in slots], [
            "ship:Glow#blue__shared_glow", "ship:Glow#red__shared_glow", "ship:Glow#blue__shared_glow + Projector"])
        for slot in slots:
            self.assertAlmostEqual(slot.material.node_tree.nodes[0].inputs["Emission Strength"].default_value, 2.16)

    def test_shared_glow_writes_the_linear_glow_into_a_translated_decal(self) -> None:
        # A translated graph's `Emission Strength` is the shader's linear glow, 400 * Glow * Glow
        # (docs/decomposed-export-contract.md); the hand port's input is the Glow attribute.
        package_root = FakeObject("Root", starbreaker_package_root=True)
        material = FakeMaterial("test:Decal_Glow#translated", starbreaker_material_source="translated")
        material.node_tree = FakeNodeTree(400.0 * 0.16 * 0.16)
        mesh = FakeObject("mesh", starbreaker_material_sidecar="Data/Objects/Ships/Test/root.materials.json")
        mesh.type = "MESH"
        mesh.parent = package_root
        mesh.material_slots = [FakeSlot(material)]
        package_root.children.append(mesh)
        sidecar = types.SimpleNamespace(
            submaterials=[
                types.SimpleNamespace(
                    index=32,
                    submaterial_name="Decal_Glow",
                    blender_material_name="test:Decal_Glow",
                    shader_family="MeshDecal",
                    decoded_feature_flags=types.SimpleNamespace(
                        has_parallax_occlusion_mapping=False, has_stencil_map=False
                    ),
                    texture_slots=[
                        types.SimpleNamespace(slot="TexSlot1", export_path="Data/Textures/Ships/Test/Glows/glow_diff.png")
                    ],
                    raw={"authored_attributes": [{"name": "Glow", "value": "0.16"}]},
                ),
            ]
        )
        package = types.SimpleNamespace(load_material_sidecar=lambda _path: sidecar)
        original_load = self.package_ops._load_package_from_root
        try:
            self.package_ops._load_package_from_root = lambda _root: package
            updated = self.package_ops.apply_shared_glow_to_package_root(package_root, 2.0)
        finally:
            self.package_ops._load_package_from_root = original_load

        self.assertEqual(updated, 1)
        self.assertAlmostEqual(
            mesh.material_slots[0].material.node_tree.nodes[0].inputs["Emission Strength"].default_value,
            400.0 * 2.16 * 2.16,
            places=3,
        )

    def test_resolve_package_relative_scene_path_from_opened_blend_root(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()  # the long name of a Windows 8.3 temp path
            scene_path = root / "Packages" / "RSI Aurora Mk2_LOD0_TEX0" / "scene.json"
            scene_path.parent.mkdir(parents=True)
            scene_path.write_text("{}", encoding="utf-8")
            self.bpy.data.filepath = str(scene_path.with_suffix(".blend"))
            package_root = FakeObject(
                "StarBreaker RSI Aurora",
                starbreaker_package_root=True,
                starbreaker_scene_path="Packages/RSI Aurora Mk2_LOD0_TEX0/scene.json",
            )

            resolved = self.package_ops.resolve_package_scene_path(package_root)

            self.assertEqual(resolved, scene_path)
        self.bpy.data.filepath = ""

    def _two_exports_with_same_package(self, root: Path) -> tuple[Path, Path, str]:
        # `old` is an earlier export of the same package; `own` is the export
        # the .blend came from. The saved copy sits in a sibling of both.
        relative = "Packages/DRAK Clipper_LOD0_TEX0/scene.json"
        old_scene = root / relative
        own_scene = root / "own_export" / relative
        for scene in (old_scene, own_scene):
            scene.parent.mkdir(parents=True)
            scene.write_text("{}", encoding="utf-8")
        return old_scene, own_scene, relative

    def test_resolve_refuses_a_saved_copy_without_an_anchor(self) -> None:
        # WOR-1338: a package .blend saved outside its export used to bind to
        # whatever export of the same name sat in a parent folder.
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()  # the long name of a Windows 8.3 temp path
            _old, _own, relative = self._two_exports_with_same_package(root)
            self.bpy.data.filepath = str(root / "compare" / "clipper_compare.blend")
            package_root = FakeObject(
                "StarBreaker DRAK Clipper",
                starbreaker_package_root=True,
                starbreaker_scene_path=relative,
                starbreaker_export_root="",
            )
            try:
                with self.assertRaisesRegex(RuntimeError, "export"):
                    self.package_ops.resolve_package_scene_path(package_root)
            finally:
                self.bpy.data.filepath = ""

    def test_resolve_uses_the_recorded_export_root(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()  # the long name of a Windows 8.3 temp path
            _old, own_scene, relative = self._two_exports_with_same_package(root)
            self.bpy.data.filepath = str(root / "compare" / "clipper_compare.blend")
            package_root = FakeObject(
                "StarBreaker DRAK Clipper",
                starbreaker_package_root=True,
                starbreaker_scene_path=relative,
                starbreaker_export_root=str(root / "own_export"),
            )
            try:
                resolved = self.package_ops.resolve_package_scene_path(package_root)
            finally:
                self.bpy.data.filepath = ""
            self.assertEqual(resolved, own_scene)

    def test_resolve_refuses_a_recorded_export_root_without_the_scene(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()  # the long name of a Windows 8.3 temp path
            _old, _own, relative = self._two_exports_with_same_package(root)
            self.bpy.data.filepath = str(root / "compare" / "clipper_compare.blend")
            package_root = FakeObject(
                "StarBreaker DRAK Clipper",
                starbreaker_package_root=True,
                starbreaker_scene_path=relative,
                starbreaker_export_root=str(root / "moved_away"),
            )
            try:
                with self.assertRaisesRegex(RuntimeError, "moved_away"):
                    self.package_ops.resolve_package_scene_path(package_root)
            finally:
                self.bpy.data.filepath = ""

    def test_anchor_on_save_records_the_export_root_of_a_saved_copy(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()  # the long name of a Windows 8.3 temp path
            _old, own_scene, relative = self._two_exports_with_same_package(root)
            # Opened from its own package folder, then saved elsewhere.
            self.bpy.data.filepath = str(own_scene.with_suffix(".blend"))
            package_root = FakeObject(
                "StarBreaker DRAK Clipper",
                starbreaker_package_root=True,
                starbreaker_scene_path=relative,
                starbreaker_export_root="",
            )
            self.bpy.data.objects = FakeObjects([package_root])
            try:
                anchored = self.package_ops.anchor_package_roots_for_save(
                    str(root / "compare" / "clipper_compare.blend")
                )
                self.assertEqual(anchored, 1)
                self.assertEqual(package_root["starbreaker_export_root"], str(root / "own_export"))
                self.bpy.data.filepath = str(root / "compare" / "clipper_compare.blend")
                self.assertEqual(
                    self.package_ops.resolve_package_scene_path(package_root), own_scene
                )
            finally:
                self.bpy.data.filepath = ""

    def _appended(self, blend_file: Path, relative: str, **props: object) -> tuple[FakeObject, types.SimpleNamespace]:
        """A package root and the item that Blender's import event gives for it."""
        package_root = FakeObject(
            "StarBreaker DRAK Clipper",
            **{"starbreaker_package_root": True, "starbreaker_scene_path": relative, "starbreaker_export_root": "", **props},
        )
        package_root.library = None
        item = types.SimpleNamespace(
            id_type="OBJECT", id=package_root, source_library=types.SimpleNamespace(filepath=str(blend_file)))
        return package_root, item

    def test_append_records_the_export_of_each_ship(self) -> None:
        # WOR-4080: the exporter leaves the export root empty; after an append only the event knows the file.
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()  # the long name of a Windows 8.3 temp path
            old_scene, own_scene, relative = self._two_exports_with_same_package(root)
            first, first_item = self._appended(old_scene.with_suffix(".blend"), relative)
            second, second_item = self._appended(own_scene.with_suffix(".blend"), relative)
            mesh = types.SimpleNamespace(id_type="MESH", id=object(), source_library=first_item.source_library)
            failed = types.SimpleNamespace(id_type="OBJECT", id=None, source_library=None)
            recorded = self.package_ops.record_export_roots_of_import([mesh, failed, first_item, second_item])
            self.assertEqual(recorded, 2)
            # In a new file, and in the scene.blend of the first export: the second ship keeps its own export.
            for opened in ("", str(old_scene.with_suffix(".blend"))):
                self.bpy.data.filepath = opened
                try:
                    self.assertEqual(self.package_ops.resolve_package_scene_path(first), old_scene)
                    self.assertEqual(self.package_ops.resolve_package_scene_path(second), own_scene)
                finally:
                    self.bpy.data.filepath = ""

    def test_append_keeps_a_recorded_export_and_guesses_none(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()  # the long name of a Windows 8.3 temp path
            old_scene, own_scene, relative = self._two_exports_with_same_package(root)
            kept, kept_item = self._appended(
                old_scene.with_suffix(".blend"), relative, starbreaker_export_root=str(root / "own_export"))
            stray, stray_item = self._appended(root / "compare" / "clipper_compare.blend", relative)
            linked, linked_item = self._appended(own_scene.with_suffix(".blend"), relative)
            linked.library = linked_item.source_library  # a link: Blender does not save a change to it
            self.assertEqual(
                self.package_ops.record_export_roots_of_import([kept_item, stray_item, linked_item]), 0)
            self.assertEqual(self.package_ops.resolve_package_scene_path(kept), own_scene)
            self.assertEqual(linked["starbreaker_export_root"], "")
            with self.assertRaisesRegex(RuntimeError, "export"):  # no search in parent folders (WOR-1338)
                self.package_ops.resolve_package_scene_path(stray)

class AnimationDisplayNameTests(unittest.TestCase):
    """Tests for _animation_display_name and _entity_name_prefix."""

    @classmethod
    def setUpClass(cls) -> None:
        cls.package_ops, _ = _load_package_ops()

    def _clip(self, name: str, **extra) -> dict:
        return {"name": name, **extra}

    def test_localized_name_takes_priority_over_raw_clip_name(self) -> None:
        clip = self._clip("test_ship_vtol_deploy", localized_name="VTOL Deploy")
        result = self.package_ops._animation_display_name(clip, entity_prefix="test_ship")
        self.assertEqual(result, "VTOL Deploy")

    def test_entity_prefix_stripped_and_humanized(self) -> None:
        clip = self._clip("test_ship_vtol_deploy")
        result = self.package_ops._animation_display_name(clip, entity_prefix="test_ship")
        self.assertEqual(result, "Vtol Deploy")

    def test_entity_prefix_stripped_retract_variant(self) -> None:
        clip = self._clip("test_ship_vtol_retract")
        result = self.package_ops._animation_display_name(clip, entity_prefix="test_ship")
        self.assertEqual(result, "Vtol Retract")

    def test_no_entity_prefix_returns_raw_name(self) -> None:
        clip = self._clip("test_ship_vtol_deploy")
        result = self.package_ops._animation_display_name(clip)
        self.assertEqual(result, "test_ship_vtol_deploy")

    def test_prefix_mismatch_still_humanizes(self) -> None:
        # Prefix does not match clip name — entire name is humanized.
        clip = self._clip("other_ship_action")
        result = self.package_ops._animation_display_name(clip, entity_prefix="test_ship")
        self.assertEqual(result, "Other Ship Action")

    def test_entity_name_prefix_strips_class_namespace(self) -> None:
        package = types.SimpleNamespace(
            scene=types.SimpleNamespace(
                root_entity=types.SimpleNamespace(entity_name="EntityClassDefinition.Test_Ship")
            )
        )
        result = self.package_ops._entity_name_prefix(package)
        self.assertEqual(result, "test_ship")

    def test_entity_name_prefix_no_namespace(self) -> None:
        package = types.SimpleNamespace(
            scene=types.SimpleNamespace(
                root_entity=types.SimpleNamespace(entity_name="Other_Ship")
            )
        )
        result = self.package_ops._entity_name_prefix(package)
        self.assertEqual(result, "other_ship")

    def test_entity_name_prefix_missing_attribute_returns_empty(self) -> None:
        package = types.SimpleNamespace()
        result = self.package_ops._entity_name_prefix(package)
        self.assertEqual(result, "")

    def test_available_package_animation_items_strips_entity_prefix(self) -> None:
        """Non-fragment clips get entity prefix stripped and humanized."""
        clips = [
            {"name": "test_ship_vtol_deploy", "fps": 30, "frame_count": 60,
             "fragments": [], "sidecar": None, "start_position": None, "start_rotation": None},
            {"name": "test_ship_vtol_retract", "fps": 30, "frame_count": 60,
             "fragments": [], "sidecar": None, "start_position": None, "start_rotation": None},
        ]
        package = types.SimpleNamespace(
            scene=types.SimpleNamespace(
                root_entity=types.SimpleNamespace(
                    entity_name="EntityClassDefinition.Test_Ship",
                    raw={"animations": clips},
                )
            )
        )
        items = self.package_ops.available_package_animation_items(package)
        item_map = dict(items)
        self.assertEqual(item_map.get("test_ship_vtol_deploy"), "Vtol Deploy")
        self.assertEqual(item_map.get("test_ship_vtol_retract"), "Vtol Retract")

    def test_available_package_animation_items_frag_tags_override_clip_name(self) -> None:
        """Fragment clips with frag_tags use frag_tags-derived names regardless of prefix."""
        clips = [
            {
                "name": "test_ship_wings_deploy",
                "fps": 30, "frame_count": 120,
                "sidecar": None, "start_position": None, "start_rotation": None,
                "fragments": [{"fragment": "Wings", "frag_tags": ["Retract"],
                               "tags": [], "scopes": [], "animations": [],
                               "guid": "a", "option_weight": 1.0, "blend_out_duration": 0.2}],
            },
            {
                "name": "test_ship_wings_retract",
                "fps": 30, "frame_count": 120,
                "sidecar": None, "start_position": None, "start_rotation": None,
                "fragments": [{"fragment": "Wings", "frag_tags": ["Deploy"],
                               "tags": [], "scopes": [], "animations": [],
                               "guid": "b", "option_weight": 1.0, "blend_out_duration": 0.2}],
            },
        ]
        package = types.SimpleNamespace(
            scene=types.SimpleNamespace(
                root_entity=types.SimpleNamespace(
                    entity_name="EntityClassDefinition.Test_Ship",
                    raw={"animations": clips},
                )
            )
        )
        items = self.package_ops.available_package_animation_items(package)
        item_map = dict(items)
        self.assertEqual(item_map.get("fragment:0:test_ship_wings_deploy"), "Wings Retract")
        self.assertEqual(item_map.get("fragment:0:test_ship_wings_retract"), "Wings Deploy")

    def test_animation_insert_label_uses_fragment_display_name(self) -> None:
        clip = {
            "name": "test_ship_wings_retract",
            "fragments": [
                {
                    "fragment": "Wings",
                    "frag_tags": ["Deploy"],
                    "tags": [],
                    "scopes": [],
                    "animations": [],
                }
            ],
        }
        label = self.package_ops._animation_insert_label(
            "fragment:0:test_ship_wings_retract",
            clip,
        )
        self.assertEqual(label, "Wings Deploy")

    def test_animation_insert_label_falls_back_to_animation_key(self) -> None:
        clip = {"name": "test_ship_vtol_deploy", "fragments": []}
        label = self.package_ops._animation_insert_label("test_ship_vtol_deploy", clip)
        self.assertEqual(label, "test_ship_vtol_deploy")


if __name__ == "__main__":  # pragma: no cover
    unittest.main()
