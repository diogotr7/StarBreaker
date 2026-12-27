from __future__ import annotations

from contextlib import contextmanager, nullcontext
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

    constants = _load("sb_pkg_test_runtime.constants", ADDON_ROOT / "runtime" / "constants.py")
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

    palette_stub = types.ModuleType("sb_pkg_test_addon.palette")
    palette_stub.palette_id_for_livery_instance = lambda *args, **kwargs: None
    palette_stub.available_palette_ids = lambda package: sorted(package.palettes)
    palette_stub.is_no_palette_id = lambda package, palette_id: palette_id == "palette/no_paint"
    palette_stub.resolved_palette_id = lambda package, requested, inherited: requested or inherited
    sys.modules["sb_pkg_test_addon.palette"] = palette_stub

    validators_stub = types.ModuleType("sb_pkg_test_runtime.validators")
    validators_stub._purge_orphaned_file_backed_images = lambda: 0
    validators_stub._purge_orphaned_managed_materials = lambda: 0
    validators_stub._purge_orphaned_runtime_actions = lambda: 0
    validators_stub._purge_orphaned_runtime_groups = lambda: 0
    sys.modules["sb_pkg_test_runtime.validators"] = validators_stub

    world_stub = types.ModuleType("sb_pkg_test_runtime.skybox_world")
    world_stub.apply_package_world = lambda *_args: None
    world_stub.scene_needs_package_world = lambda *_args: False
    sys.modules[world_stub.__name__] = world_stub

    depth_stub = types.ModuleType("sb_pkg_test_runtime.transparent_depth")
    depth_stub.apply_to_context = lambda *_args: False
    sys.modules[depth_stub.__name__] = depth_stub

    importer_stub = types.ModuleType("sb_pkg_test_runtime.importer")
    importer_stub.events = []

    class PackageImporter:
        def __init__(self, context, package, progress_callback=None, package_root=None, create_template_collection=True):
            self.context = context
            self.package = package
            self.progress_callback = progress_callback
            self.package_root = package_root

        def import_scene(self, prefer_cycles=True, palette_id=None):
            importer_stub.events.append(("import", str(self.package.scene_path), prefer_cycles, palette_id))
            return "imported-root"

        def publish_translation_report(self):
            return {}

        def drawn_host_slots(self, package_root) -> dict:
            return {}

        def repaint_decal_copies(self, package_root, slots_before) -> None:
            pass

        def rebuild_object_materials(self, obj, palette_id):
            importer_stub.events.append(("rebuild", obj.name, palette_id))
            return 1

        # Counters (not events) so exact-event-list assertions stay stable.
        def _flush_pending_orphan_materials(self):
            importer_stub.flush_calls += 1

        def apply_projected_decals(self, package_root):
            importer_stub.projector_calls.append(package_root.name)
            return []

        def apply_relief_pom_foreign_hosts(self, package_root):
            return 0

        def apply_raised_sheet_shadows(self, package_root):
            return 0

        def apply_environment_probes(self, package_root):
            importer_stub.env_probe_calls.append(package_root.name)
            return []

        def apply_holo_volumes(self, package_root):
            return []

        def apply_fog_volumes(self, package_root):
            return []

        def apply_area_lights(self, package_root):
            importer_stub.area_light_calls.append(package_root.name)
            return {}

        def apply_skin_media(self, package_root):
            importer_stub.skin_media_calls.append(package_root.name)

    importer_stub.PackageImporter = PackageImporter
    groups_stub = types.ModuleType("sb_pkg_test_runtime.importer.shared_groups")
    groups_stub.merge_double_groups = lambda: importer_stub.merged_before.append(len(importer_stub.events))
    sys.modules["sb_pkg_test_runtime.importer.shared_groups"] = groups_stub
    importer_stub.merged_before = []
    importer_stub.flush_calls = 0
    importer_stub.projector_calls = []
    importer_stub.env_probe_calls = []
    importer_stub.area_light_calls = []
    importer_stub.skin_media_calls = []
    sys.modules["sb_pkg_test_runtime.importer"] = importer_stub

    source = (ADDON_ROOT / "runtime" / "package_ops.py").read_text()
    source = source.replace("from ..manifest import", "from sb_pkg_test_addon.manifest import")
    source = source.replace("from ..palette import", "from sb_pkg_test_addon.palette import")
    source = source.replace("from .constants import", "from sb_pkg_test_runtime.constants import")
    source = source.replace("from .validators import", "from sb_pkg_test_runtime.validators import")
    source = source.replace("from .importer import PackageImporter", "from sb_pkg_test_runtime.importer import PackageImporter")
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
        utils = types.ModuleType("sb_pkg_test_runtime.importer.utils")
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
        utils = types.ModuleType("sb_pkg_test_runtime.importer.utils")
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
        cls._original_remove_existing_package_instances = cls.package_ops._remove_existing_package_instances
        cls._original_suspend_heavy_viewports = cls.package_ops._suspend_heavy_viewports

    def setUp(self) -> None:
        self.bpy.data.objects = FakeObjects()
        self.package_ops._remove_existing_package_instances = type(self)._original_remove_existing_package_instances
        self.package_ops._suspend_heavy_viewports = type(self)._original_suspend_heavy_viewports

    def test_remove_existing_package_instances_replaces_matching_scene_path(self) -> None:
        scene_path = (FAKE_ROOT / "vulture/scene.json")
        other_scene_path = (FAKE_ROOT / "aurora/scene.json")
        package_root = FakeObject(
            "StarBreaker DRAK Vulture",
            starbreaker_package_root=True,
            starbreaker_scene_path=str(scene_path),
        )
        child = FakeObject("Vulture Child")
        child.parent = package_root
        package_root.children.append(child)
        other_root = FakeObject(
            "StarBreaker RSI Aurora",
            starbreaker_package_root=True,
            starbreaker_scene_path=str(other_scene_path),
        )
        self.bpy.data.objects.extend([package_root, child, other_root])

        from unittest.mock import patch
        area_lights = types.ModuleType("sb_pkg_test_runtime.importer.area_lights")
        cleaned_roots = []

        def remove_area_lights(root):
            self.assertIn(root, self.bpy.data.objects)
            cleaned_roots.append(root)

        area_lights.remove_area_lights = remove_area_lights
        with patch.dict(sys.modules, {area_lights.__name__: area_lights}):
            removed = self.package_ops._remove_existing_package_instances(scene_path)

        self.assertEqual(removed, 2)
        self.assertEqual(cleaned_roots, [package_root])
        self.assertEqual(self.bpy.data.objects.removed, [("Vulture Child", True), ("StarBreaker DRAK Vulture", True)])
        self.assertEqual(list(self.bpy.data.objects), [other_root])

    def test_import_package_removes_existing_package_before_import(self) -> None:
        events: list[tuple[str, str]] = []

        def _cleanup(scene_path):
            events.append(("cleanup", str(scene_path)))
            return 1

        @contextmanager
        def _no_suspend(_context):
            yield

        self.package_ops._remove_existing_package_instances = _cleanup
        self.package_ops._suspend_heavy_viewports = _no_suspend
        importer_stub = sys.modules["sb_pkg_test_runtime.importer"]
        importer_stub.events = []

        context = types.SimpleNamespace(scene=types.SimpleNamespace(render=types.SimpleNamespace(engine="BLENDER_EEVEE")))
        root = self.package_ops.import_package(context, str(FAKE_ROOT / "vulture/scene.json"), prefer_cycles=False, palette_id="palette/test")

        self.assertEqual(root, "imported-root")
        self.assertEqual(events, [("cleanup", str((FAKE_ROOT / "vulture/scene.json")))])
        self.assertEqual(
            importer_stub.events,
            [("import", str((FAKE_ROOT / "vulture/scene.json")), False, "palette/test")],
        )

    def test_import_package_removes_unmodified_blender_startup_cube(self) -> None:
        @contextmanager
        def _no_suspend(_context):
            yield

        cube = FakeObject("Cube")
        cube.type = "MESH"
        cube.data = FakeMeshData(name="Cube", vertex_count=8, polygon_count=6)
        cube.location = (0.0, 0.0, 0.0)
        cube.rotation_euler = (0.0, 0.0, 0.0)
        cube.scale = (1.0, 1.0, 1.0)
        self.bpy.data.objects.append(cube)
        self.package_ops._suspend_heavy_viewports = _no_suspend
        importer_stub = sys.modules["sb_pkg_test_runtime.importer"]
        importer_stub.events = []

        context = types.SimpleNamespace(scene=types.SimpleNamespace(render=types.SimpleNamespace(engine="BLENDER_EEVEE")))
        self.package_ops.import_package(context, str(FAKE_ROOT / "vulture/scene.json"), prefer_cycles=False)

        self.assertEqual(self.bpy.data.objects.removed, [("Cube", True)])
        self.assertNotIn(cube, self.bpy.data.objects)

    def test_startup_cube_cleanup_preserves_user_modified_cube(self) -> None:
        cube = FakeObject("Cube", user_modified=True)
        cube.type = "MESH"
        cube.data = FakeMeshData(name="Cube", vertex_count=8, polygon_count=6)
        cube.location = (0.0, 0.0, 0.0)
        cube.rotation_euler = (0.0, 0.0, 0.0)
        cube.scale = (1.0, 1.0, 1.0)
        self.bpy.data.objects.append(cube)

        removed = self.package_ops._remove_default_startup_cube()

        self.assertEqual(removed, 0)
        self.assertEqual(list(self.bpy.data.objects), [cube])
        self.assertEqual(self.bpy.data.objects.removed, [])

    def test_refresh_materials_rebuilds_only_meshes_with_sidecars(self) -> None:
        @contextmanager
        def _no_suspend(_context):
            yield

        @contextmanager
        def _no_mode(_context):
            yield

        package_root = FakeObject(
            "StarBreaker RSI Aurora",
            starbreaker_package_root=True,
            starbreaker_scene_path=str(FAKE_ROOT / "aurora/scene.json"),
        )
        mesh = FakeObject("hull", starbreaker_material_sidecar="hull.materials.json")
        mesh.type = "MESH"
        empty = FakeObject("helper", starbreaker_material_sidecar="helper.materials.json")
        empty.type = "EMPTY"
        mesh.parent = package_root
        empty.parent = package_root
        package_root.children.extend([mesh, empty])

        importer_stub = sys.modules["sb_pkg_test_runtime.importer"]
        importer_stub.events = []
        original_suspend = self.package_ops._suspend_heavy_viewports
        original_mode = self.package_ops._temporary_object_mode
        try:
            self.package_ops._suspend_heavy_viewports = _no_suspend
            self.package_ops._temporary_object_mode = _no_mode
            applied = self.package_ops.refresh_materials_for_package_root(
                types.SimpleNamespace(),
                package_root,
                "palette/test",
            )
        finally:
            self.package_ops._suspend_heavy_viewports = original_suspend
            self.package_ops._temporary_object_mode = original_mode

        self.assertEqual(applied, 1)
        self.assertEqual(importer_stub.events, [("rebuild", "hull", "palette/test")])
        self.assertEqual(package_root["starbreaker_palette_id"], "palette/test")
        self.assertEqual(mesh["starbreaker_palette_id"], "palette/test")

    def test_refresh_of_a_ship_with_no_paint_keeps_the_palette_of_each_part(self) -> None:
        """WOR-3118: the Javelin has no palette, its hull material names one."""
        package_root = FakeObject(
            "StarBreaker AEGS Javelin",
            starbreaker_package_root=True,
            starbreaker_scene_path=str(FAKE_ROOT / "javelin/scene.json"),
            starbreaker_palette_id="palette/no_paint",
        )
        hull = FakeObject(
            "hull", starbreaker_material_sidecar="hull.materials.json", starbreaker_palette_id="palette/hull"
        )
        hull.type = "MESH"
        hull.data = FakeMeshData(FakeUVLayers(["UVMap"], active_index=-1))
        hull.parent = package_root
        package_root.children.append(hull)
        importer_stub = sys.modules["sb_pkg_test_runtime.importer"]
        importer_stub.events = []
        importer_stub.merged_before = []
        with (
            mock.patch.object(self.package_ops, "_suspend_heavy_viewports", lambda _context: nullcontext()),
            mock.patch.object(self.package_ops, "_temporary_object_mode", lambda _context: nullcontext()),
        ):
            self.package_ops.refresh_materials_for_package_root(
                types.SimpleNamespace(), package_root, "palette/no_paint"
            )
        self.assertEqual(importer_stub.events, [("rebuild", "hull", "palette/hull")])
        self.assertEqual(importer_stub.merged_before, [0], "the doubles of an append go before the first build")
        self.assertEqual(hull["starbreaker_palette_id"], "palette/hull")

    def test_material_refresh_session_processes_meshes_incrementally(self) -> None:
        @contextmanager
        def _no_suspend(_context):
            yield

        @contextmanager
        def _no_mode(_context):
            yield

        package_root = FakeObject(
            "StarBreaker RSI Aurora",
            starbreaker_package_root=True,
            starbreaker_scene_path=str(FAKE_ROOT / "aurora/scene.json"),
        )
        mesh_a = FakeObject("hull", starbreaker_material_sidecar="hull.materials.json")
        mesh_b = FakeObject("wing", starbreaker_material_sidecar="wing.materials.json")
        for mesh in (mesh_a, mesh_b):
            mesh.type = "MESH"
            mesh.data = FakeMeshData(FakeUVLayers(["UVMap"], active_index=-1))
            mesh.parent = package_root
            package_root.children.append(mesh)

        importer_stub = sys.modules["sb_pkg_test_runtime.importer"]
        importer_stub.events = []
        original_suspend = self.package_ops._suspend_heavy_viewports
        original_mode = self.package_ops._temporary_object_mode
        original_perf_counter = self.package_ops.time.perf_counter
        perf_values = iter([0.0, 1.0, 2.0, 3.0])
        try:
            self.package_ops._suspend_heavy_viewports = _no_suspend
            self.package_ops._temporary_object_mode = _no_mode
            self.package_ops.time.perf_counter = lambda: next(perf_values)
            context = types.SimpleNamespace(view_layer=FakeViewLayer())
            session = self.package_ops.MaterialRefreshSession(
                context,
                package_root,
                "palette/test",
                purge_orphans=False,
            )

            self.assertFalse(session.step(budget_seconds=0.001, min_objects=1))
            self.assertEqual(session.applied, 1)
            self.assertEqual(session.progress, 0.5)

            self.assertTrue(session.step(budget_seconds=0.001, min_objects=1))
        finally:
            self.package_ops._suspend_heavy_viewports = original_suspend
            self.package_ops._temporary_object_mode = original_mode
            self.package_ops.time.perf_counter = original_perf_counter

        self.assertEqual(session.applied, 2)
        self.assertEqual(session.progress, 1.0)
        self.assertTrue(session.done)
        self.assertEqual(package_root["starbreaker_palette_id"], "palette/test")
        self.assertEqual(mesh_a["starbreaker_palette_id"], "palette/test")
        self.assertEqual(mesh_b["starbreaker_palette_id"], "palette/test")
        self.assertEqual(context.view_layer.update_count, 1)
        self.assertEqual(
            importer_stub.events,
            [("rebuild", "wing", "palette/test"), ("rebuild", "hull", "palette/test")],
        )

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

    def test_material_refresh_session_splits_orphan_cleanup_across_steps(self) -> None:
        @contextmanager
        def _no_suspend(_context):
            yield

        @contextmanager
        def _no_mode(_context):
            yield

        package_root = FakeObject(
            "StarBreaker RSI Aurora",
            starbreaker_package_root=True,
            starbreaker_scene_path=str(FAKE_ROOT / "aurora/scene.json"),
        )
        mesh = FakeObject("hull", starbreaker_material_sidecar="hull.materials.json")
        mesh.type = "MESH"
        mesh.data = FakeMeshData(FakeUVLayers(["UVMap"], active_index=-1))
        mesh.parent = package_root
        package_root.children.append(mesh)

        cleanup_events: list[str] = []
        clock = {"value": 0.0}

        def _cleanup_step(name: str):
            def _run() -> int:
                cleanup_events.append(name)
                clock["value"] += 1.0
                return 1

            return _run

        original_suspend = self.package_ops._suspend_heavy_viewports
        original_mode = self.package_ops._temporary_object_mode
        original_perf_counter = self.package_ops.time.perf_counter
        original_purges = (
            self.package_ops._purge_orphaned_managed_materials,
            self.package_ops._purge_orphaned_runtime_groups,
            self.package_ops._purge_orphaned_runtime_actions,
            self.package_ops._purge_orphaned_file_backed_images,
        )
        try:
            self.package_ops._suspend_heavy_viewports = _no_suspend
            self.package_ops._temporary_object_mode = _no_mode
            self.package_ops.time.perf_counter = lambda: clock["value"]
            self.package_ops._purge_orphaned_managed_materials = _cleanup_step("materials")
            self.package_ops._purge_orphaned_runtime_groups = _cleanup_step("groups")
            self.package_ops._purge_orphaned_runtime_actions = _cleanup_step("actions")
            self.package_ops._purge_orphaned_file_backed_images = _cleanup_step("images")

            context = types.SimpleNamespace(view_layer=FakeViewLayer())
            session = self.package_ops.MaterialRefreshSession(context, package_root)

            self.assertFalse(session.step(budget_seconds=0.1, min_objects=1))
            self.assertEqual(cleanup_events, ["materials"])
            self.assertFalse(session.done)
            self.assertLess(session.progress, 1.0)

            self.assertFalse(session.step(budget_seconds=0.1, min_objects=1))
            self.assertEqual(cleanup_events, ["materials", "groups"])

            self.assertFalse(session.step(budget_seconds=0.1, min_objects=1))
            self.assertEqual(cleanup_events, ["materials", "groups", "actions"])

            self.assertTrue(session.step(budget_seconds=0.1, min_objects=1))
            self.assertEqual(cleanup_events, ["materials", "groups", "actions", "images"])
            self.assertEqual(session.progress, 1.0)
        finally:
            self.package_ops._suspend_heavy_viewports = original_suspend
            self.package_ops._temporary_object_mode = original_mode
            self.package_ops.time.perf_counter = original_perf_counter
            (
                self.package_ops._purge_orphaned_managed_materials,
                self.package_ops._purge_orphaned_runtime_groups,
                self.package_ops._purge_orphaned_runtime_actions,
                self.package_ops._purge_orphaned_file_backed_images,
            ) = original_purges

    def test_material_refresh_session_flushes_importer_orphan_queue(self) -> None:
        @contextmanager
        def _no_suspend(_context):
            yield

        @contextmanager
        def _no_mode(_context):
            yield

        package_root = FakeObject(
            "StarBreaker RSI Aurora",
            starbreaker_package_root=True,
            starbreaker_scene_path=str(FAKE_ROOT / "aurora/scene.json"),
        )

        original_suspend = self.package_ops._suspend_heavy_viewports
        original_mode = self.package_ops._temporary_object_mode
        try:
            self.package_ops._suspend_heavy_viewports = _no_suspend
            self.package_ops._temporary_object_mode = _no_mode
            context = types.SimpleNamespace(view_layer=FakeViewLayer())
            session = self.package_ops.MaterialRefreshSession(
                context,
                package_root,
                purge_orphans=False,
            )
            flushed = []
            session.importer._flush_pending_orphan_materials = lambda: flushed.append(True)

            self.assertTrue(session.step())
        finally:
            self.package_ops._suspend_heavy_viewports = original_suspend
            self.package_ops._temporary_object_mode = original_mode

        self.assertEqual(flushed, [True])

    def test_refresh_materials_uses_object_palette_without_explicit_override(self) -> None:
        @contextmanager
        def _no_suspend(_context):
            yield

        @contextmanager
        def _no_mode(_context):
            yield

        package_root = FakeObject(
            "StarBreaker RSI Aurora",
            starbreaker_package_root=True,
            starbreaker_scene_path=str(FAKE_ROOT / "aurora/scene.json"),
            starbreaker_palette_id="palette/root",
        )
        mesh = FakeObject(
            "interior_panel",
            starbreaker_material_sidecar="interior.materials.json",
            starbreaker_palette_id="palette/interior",
        )
        mesh.type = "MESH"
        mesh.parent = package_root
        package_root.children.append(mesh)

        importer_stub = sys.modules["sb_pkg_test_runtime.importer"]
        importer_stub.events = []
        original_suspend = self.package_ops._suspend_heavy_viewports
        original_mode = self.package_ops._temporary_object_mode
        try:
            self.package_ops._suspend_heavy_viewports = _no_suspend
            self.package_ops._temporary_object_mode = _no_mode
            applied = self.package_ops.refresh_materials_for_package_root(types.SimpleNamespace(), package_root)
        finally:
            self.package_ops._suspend_heavy_viewports = original_suspend
            self.package_ops._temporary_object_mode = original_mode

        self.assertEqual(applied, 1)
        self.assertEqual(importer_stub.events, [("rebuild", "interior_panel", "palette/interior")])
        self.assertEqual(package_root["starbreaker_palette_id"], "palette/root")
        self.assertEqual(mesh["starbreaker_palette_id"], "palette/interior")

    def test_refresh_materials_flushes_orphans_and_runs_the_passes(self) -> None:
        # The blocking refresh path must flush the importer's pending-orphan-material queue (A7: previously
        # only MaterialRefreshSession._finish_objects did).
        @contextmanager
        def _no_suspend(_context):
            yield

        @contextmanager
        def _no_mode(_context):
            yield

        package_root = FakeObject(
            "StarBreaker RSI Aurora",
            starbreaker_package_root=True,
            starbreaker_scene_path=str(FAKE_ROOT / "aurora/scene.json"),
        )
        mesh = FakeObject(
            "interior_panel",
            starbreaker_material_sidecar="interior.materials.json",
        )
        mesh.type = "MESH"
        mesh.parent = package_root
        package_root.children.append(mesh)

        importer_stub = sys.modules["sb_pkg_test_runtime.importer"]
        importer_stub.events = []
        importer_stub.flush_calls = 0
        importer_stub.projector_calls = []
        importer_stub.env_probe_calls = []
        importer_stub.area_light_calls = []
        importer_stub.skin_media_calls = []
        original_suspend = self.package_ops._suspend_heavy_viewports
        original_mode = self.package_ops._temporary_object_mode
        try:
            self.package_ops._suspend_heavy_viewports = _no_suspend
            self.package_ops._temporary_object_mode = _no_mode
            self.package_ops.refresh_materials_for_package_root(
                types.SimpleNamespace(), package_root
            )
        finally:
            self.package_ops._suspend_heavy_viewports = original_suspend
            self.package_ops._temporary_object_mode = original_mode

        self.assertEqual(importer_stub.flush_calls, 1)
        # A rebuilt material lost its projector composition: the refresh puts it back.
        self.assertEqual(importer_stub.projector_calls, ["StarBreaker RSI Aurora"])
        self.assertEqual(importer_stub.env_probe_calls, ["StarBreaker RSI Aurora"])
        self.assertEqual(importer_stub.area_light_calls, ["StarBreaker RSI Aurora"])
        # The skin meshes of a skeleton scatter as one medium after every refresh (WOR-2292).
        self.assertEqual(importer_stub.skin_media_calls, ["StarBreaker RSI Aurora"])

    def test_session_finish_runs_the_passes(self) -> None:
        @contextmanager
        def _no_suspend(_context):
            yield

        @contextmanager
        def _no_mode(_context):
            yield

        package_root = FakeObject(
            "StarBreaker RSI Aurora",
            starbreaker_package_root=True,
            starbreaker_scene_path=str(FAKE_ROOT / "aurora/scene.json"),
        )

        importer_stub = sys.modules["sb_pkg_test_runtime.importer"]
        importer_stub.projector_calls = []
        importer_stub.env_probe_calls = []
        importer_stub.area_light_calls = []
        importer_stub.skin_media_calls = []
        original_suspend = self.package_ops._suspend_heavy_viewports
        original_mode = self.package_ops._temporary_object_mode
        try:
            self.package_ops._suspend_heavy_viewports = _no_suspend
            self.package_ops._temporary_object_mode = _no_mode
            context = types.SimpleNamespace(view_layer=FakeViewLayer())
            session = self.package_ops.MaterialRefreshSession(
                context,
                package_root,
                purge_orphans=False,
            )
            self.assertTrue(session.step())
        finally:
            self.package_ops._suspend_heavy_viewports = original_suspend
            self.package_ops._temporary_object_mode = original_mode

        self.assertEqual(importer_stub.projector_calls, ["StarBreaker RSI Aurora"])
        self.assertEqual(importer_stub.env_probe_calls, ["StarBreaker RSI Aurora"])
        self.assertEqual(importer_stub.area_light_calls, ["StarBreaker RSI Aurora"])
        # The skin meshes of a skeleton scatter as one medium after every refresh (WOR-2292).
        self.assertEqual(importer_stub.skin_media_calls, ["StarBreaker RSI Aurora"])

    def test_refresh_materials_uses_sidecar_default_palette_when_object_palette_missing(self) -> None:
        @contextmanager
        def _no_suspend(_context):
            yield

        @contextmanager
        def _no_mode(_context):
            yield

        package_root = FakeObject(
            "StarBreaker RSI Aurora",
            starbreaker_package_root=True,
            starbreaker_scene_path=str(FAKE_ROOT / "aurora/scene.json"),
        )
        mesh = FakeObject(
            "interior_panel",
            starbreaker_material_sidecar="interior.materials.json",
        )
        mesh.type = "MESH"
        mesh.parent = package_root
        package_root.children.append(mesh)
        sidecar = types.SimpleNamespace(
            raw={
                "authored_material_set": {
                    "attributes": [
                        {
                            "name": "DefaultPalette",
                            "value": "Libs/Foundry/Records/TintPalettes/Brand/RSI/rsi_interior/rsi_interior_default",
                        }
                    ]
                }
            }
        )
        fake_package = types.SimpleNamespace(
            scene_path=(FAKE_ROOT / "aurora/scene.json"),
            package_name="Test Package",
            load_material_sidecar=lambda _path: sidecar,
        )

        importer_stub = sys.modules["sb_pkg_test_runtime.importer"]
        importer_stub.events = []
        original_loader = self.package_ops._load_package_from_root
        original_suspend = self.package_ops._suspend_heavy_viewports
        original_mode = self.package_ops._temporary_object_mode
        try:
            self.package_ops._load_package_from_root = lambda _root: fake_package
            self.package_ops._suspend_heavy_viewports = _no_suspend
            self.package_ops._temporary_object_mode = _no_mode
            applied = self.package_ops.refresh_materials_for_package_root(types.SimpleNamespace(), package_root)
        finally:
            self.package_ops._load_package_from_root = original_loader
            self.package_ops._suspend_heavy_viewports = original_suspend
            self.package_ops._temporary_object_mode = original_mode

        self.assertEqual(applied, 1)
        self.assertEqual(importer_stub.events, [("rebuild", "interior_panel", "palette/rsi_interior_default")])

    def test_refresh_materials_sets_active_uv_without_localizing_mesh(self) -> None:
        @contextmanager
        def _no_suspend(_context):
            yield

        @contextmanager
        def _no_mode(_context):
            yield

        package_root = FakeObject(
            "StarBreaker RSI Aurora",
            starbreaker_package_root=True,
            starbreaker_scene_path=str(FAKE_ROOT / "aurora/scene.json"),
        )
        mesh = FakeObject("wing", starbreaker_material_sidecar="wing.materials.json")
        mesh.type = "MESH"
        mesh.data = FakeMeshData(FakeUVLayers(["UVMap.001", "UVMap"]))
        mesh.update_tags: list[object] = []
        mesh.update_tag = lambda refresh=None: mesh.update_tags.append(refresh)
        mesh.parent = package_root
        package_root.children.append(mesh)
        view_layer = FakeViewLayer()

        importer_stub = sys.modules["sb_pkg_test_runtime.importer"]
        importer_stub.events = []
        original_suspend = self.package_ops._suspend_heavy_viewports
        original_mode = self.package_ops._temporary_object_mode
        try:
            self.package_ops._suspend_heavy_viewports = _no_suspend
            self.package_ops._temporary_object_mode = _no_mode
            applied = self.package_ops.refresh_materials_for_package_root(
                types.SimpleNamespace(view_layer=view_layer),
                package_root,
            )
        finally:
            self.package_ops._suspend_heavy_viewports = original_suspend
            self.package_ops._temporary_object_mode = original_mode

        self.assertEqual(applied, 1)
        self.assertEqual(mesh.data.uv_layers.active.name, "UVMap")
        self.assertTrue(mesh.data.uv_layers.active.active_render)
        self.assertEqual(mesh.data.update_tags, [{"DATA"}])
        self.assertEqual(mesh.update_tags, [{"DATA"}])
        self.assertEqual(view_layer.update_count, 1)

    def test_package_root_needs_material_refresh_for_empty_or_linked_slots(self) -> None:
        package_root = FakeObject("Root", starbreaker_package_root=True)
        mesh = FakeObject("mesh", starbreaker_material_sidecar="mesh.materials.json")
        mesh.type = "MESH"
        mesh.data = FakeMeshData(vertex_count=3, polygon_count=1)
        mesh.parent = package_root
        package_root.children.append(mesh)
        sidecar = types.SimpleNamespace(
            submaterials=[types.SimpleNamespace(index=0, submaterial_name="local")]
        )
        package = types.SimpleNamespace(load_material_sidecar=lambda _path: sidecar)
        original_load = self.package_ops._load_package_from_root
        try:
            self.package_ops._load_package_from_root = lambda _root: package

            self.assertTrue(self.package_ops.package_root_needs_material_refresh(package_root))

            mesh.material_slots = [
                FakeSlot(FakeMaterial("mesh_mtl_local_00", library=object(), starbreaker_material_identity="id"))
            ]
            self.assertTrue(self.package_ops.package_root_needs_material_refresh(package_root))

            mesh.material_slots = [FakeSlot(FakeMaterial("mesh_mtl_local_00"))]
            self.assertTrue(self.package_ops.package_root_needs_material_refresh(package_root))

            local_built = FakeMaterial("local_built")
            local_built.node_tree = FakeNodeTree(1.0)
            mesh.material_slots = [FakeSlot(local_built)]
            self.assertFalse(self.package_ops.package_root_needs_material_refresh(package_root))

            local_managed = FakeMaterial("local_managed", starbreaker_material_identity="id")
            local_managed.node_tree = FakeNodeTree(1.0)
            mesh.material_slots = [FakeSlot(local_managed)]
            self.assertFalse(self.package_ops.package_root_needs_material_refresh(package_root))
        finally:
            self.package_ops._load_package_from_root = original_load

    def test_package_root_needs_material_refresh_ignores_unmappable_placeholder(self) -> None:
        package_root = FakeObject("Root", starbreaker_package_root=True)
        mesh = FakeObject("mesh", starbreaker_material_sidecar="mesh.materials.json")
        mesh.type = "MESH"
        mesh.parent = package_root
        package_root.children.append(mesh)
        mesh.material_slots = [FakeSlot(FakeMaterial("mesh_mtl_material_0_00"))]
        sidecar = types.SimpleNamespace(
            submaterials=[types.SimpleNamespace(index=0, submaterial_name="ActualMaterial")]
        )
        package = types.SimpleNamespace(load_material_sidecar=lambda _path: sidecar)
        original_load = self.package_ops._load_package_from_root
        try:
            self.package_ops._load_package_from_root = lambda _root: package
            self.assertFalse(self.package_ops.package_root_needs_material_refresh(package_root))
        finally:
            self.package_ops._load_package_from_root = original_load

    def test_refresh_materials_for_package_root_only_unloaded_skips_built_meshes(self) -> None:
        @contextmanager
        def _no_suspend(_context):
            yield

        @contextmanager
        def _no_mode(_context):
            yield

        package_root = FakeObject(
            "StarBreaker Test",
            starbreaker_package_root=True,
            starbreaker_scene_path=str(FAKE_ROOT / "test/scene.json"),
        )
        dirty_mesh = FakeObject("dirty", starbreaker_material_sidecar="mesh.materials.json")
        dirty_mesh.type = "MESH"
        dirty_mesh.data = FakeMeshData(FakeUVLayers(["UVMap"]))
        dirty_mesh.parent = package_root
        dirty_mesh.material_slots = [FakeSlot(FakeMaterial("mesh_mtl_Mat_A_00"))]
        package_root.children.append(dirty_mesh)

        built_mesh = FakeObject("built", starbreaker_material_sidecar="mesh.materials.json")
        built_mesh.type = "MESH"
        built_mesh.data = FakeMeshData(FakeUVLayers(["UVMap"]))
        built_mesh.parent = package_root
        built_material = FakeMaterial("mesh_mtl_Mat_A_00")
        built_material.node_tree = FakeNodeTree(1.0)
        built_mesh.material_slots = [FakeSlot(built_material)]
        package_root.children.append(built_mesh)

        sidecar = types.SimpleNamespace(
            submaterials=[types.SimpleNamespace(index=0, submaterial_name="Mat_A")]
        )
        package = types.SimpleNamespace(
            scene_path=(FAKE_ROOT / "test/scene.json"),
            package_name="Test Package",
            load_material_sidecar=lambda _path: sidecar,
        )
        importer_stub = sys.modules["sb_pkg_test_runtime.importer"]
        importer_stub.events = []
        original_load = self.package_ops._load_package_from_root
        original_suspend = self.package_ops._suspend_heavy_viewports
        original_mode = self.package_ops._temporary_object_mode
        try:
            self.package_ops._load_package_from_root = lambda _root: package
            self.package_ops._suspend_heavy_viewports = _no_suspend
            self.package_ops._temporary_object_mode = _no_mode
            applied = self.package_ops.refresh_materials_for_package_root(
                types.SimpleNamespace(view_layer=FakeViewLayer()),
                package_root,
                only_unloaded=True,
            )
        finally:
            self.package_ops._load_package_from_root = original_load
            self.package_ops._suspend_heavy_viewports = original_suspend
            self.package_ops._temporary_object_mode = original_mode

        self.assertEqual(applied, 1)
        self.assertEqual(importer_stub.events, [("rebuild", "dirty", None)])

    def test_refresh_materials_for_package_root_reports_coarse_progress(self) -> None:
        @contextmanager
        def _no_suspend(_context):
            yield

        @contextmanager
        def _no_mode(_context):
            yield

        package_root = FakeObject(
            "StarBreaker Test",
            starbreaker_package_root=True,
            starbreaker_scene_path=str(FAKE_ROOT / "test/scene.json"),
        )
        meshes = []
        for name in ("mesh_a", "mesh_b", "mesh_c"):
            mesh = FakeObject(name, starbreaker_material_sidecar=f"{name}.materials.json")
            mesh.type = "MESH"
            mesh.data = FakeMeshData(FakeUVLayers(["UVMap"]))
            mesh.parent = package_root
            package_root.children.append(mesh)
            meshes.append(mesh)

        package = types.SimpleNamespace(
            scene_path=(FAKE_ROOT / "test/scene.json"),
            package_name="Test Package",
            load_material_sidecar=lambda path: types.SimpleNamespace(submaterials=[types.SimpleNamespace(index=0, submaterial_name=path)]),
        )
        importer_stub = sys.modules["sb_pkg_test_runtime.importer"]
        importer_stub.events = []
        progress_updates: list[tuple[float, str]] = []
        clock_values = iter([0.0, 1.0, 2.0, 6.0, 7.0, 8.0, 9.0, 10.0])
        original_load = self.package_ops._load_package_from_root
        original_suspend = self.package_ops._suspend_heavy_viewports
        original_mode = self.package_ops._temporary_object_mode
        original_monotonic = self.package_ops.time.monotonic
        try:
            self.package_ops._load_package_from_root = lambda _root: package
            self.package_ops._suspend_heavy_viewports = _no_suspend
            self.package_ops._temporary_object_mode = _no_mode
            self.package_ops.time.monotonic = lambda: next(clock_values)
            applied = self.package_ops.refresh_materials_for_package_root(
                types.SimpleNamespace(view_layer=FakeViewLayer()),
                package_root,
                progress_callback=lambda fraction, description: progress_updates.append((fraction, description)),
                progress_interval_seconds=5.0,
            )
        finally:
            self.package_ops._load_package_from_root = original_load
            self.package_ops._suspend_heavy_viewports = original_suspend
            self.package_ops._temporary_object_mode = original_mode
            self.package_ops.time.monotonic = original_monotonic

        self.assertEqual(applied, 3)
        self.assertEqual(
            [description for _, description in progress_updates],
            [
                "Refreshing 0/3 objects",
                "Refreshing 3/3 objects",
                "Cleaning up...",
                "Done",
            ],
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

    def test_an_engine_glow_copy_of_another_build_of_the_material_is_made_again(self) -> None:
        ops = self.package_ops
        base = FakeMaterial("ship:Glow", starbreaker_material_source="translated", starbreaker_translated_variant="abc")
        stale = FakeMaterial("ship:Glow__engine_glow", starbreaker_material_source="hand_port")
        stale[ops._ENGINE_GLOW_OVERRIDE_PROP] = True
        original = ops._find_engine_glow_override_material
        self.addCleanup(setattr, ops, "_find_engine_glow_override_material", original)
        # The copy is of the hand-made build. The material is now the translated build.
        ops._find_engine_glow_override_material = lambda key, base_name: stale
        cache: dict = {}
        copy = ops._material_for_engine_glow_slot(base, "side", 4, cache)
        self.assertIsNot(copy, stale)
        self.assertIsNot(copy, base)
        self.assertEqual(copy.get("starbreaker_material_source"), "translated")
        self.assertEqual(copy.name, "ship:Glow__engine_glow")
        self.assertNotEqual(stale.name, copy.name)
        self.assertIs(cache[("side", 4)], copy)
        # A copy of the same build is used again.
        ops._find_engine_glow_override_material = lambda key, base_name: copy
        self.assertIs(ops._material_for_engine_glow_slot(base, "side", 4, {}), copy)
        # The other graph of the material (with or without parallax) is another build.
        base["starbreaker_translated_variant"] = "def"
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

    def test_a_shared_glow_copy_of_another_build_of_the_material_is_made_again(self) -> None:
        ops = self.package_ops
        base = FakeMaterial("ship:Glow", starbreaker_material_source="translated", starbreaker_translated_variant="abc")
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
        # The exporter's copy with the nodes of an older writer (WOR-3217).
        copy["starbreaker_material_writer"] = "exporter:0"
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
        try:
            self.package_ops._load_package_from_root = lambda _root: package
            enabled = self.package_ops.shared_glow_control_enabled(package_root)
        finally:
            self.package_ops._load_package_from_root = original_load

        self.assertTrue(enabled)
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

    def test_refresh_materials_for_package_root_reapplies_shared_glow(self) -> None:
        @contextmanager
        def _no_suspend(_context):
            yield

        @contextmanager
        def _no_mode(_context):
            yield

        package_root = FakeObject(
            "Root",
            starbreaker_package_root=True,
            starbreaker_material_sidecar="Data/Objects/Ships/Test/root.materials.json",
        )
        mesh = FakeObject(
            "mesh",
            starbreaker_material_sidecar="Data/Objects/Ships/Test/root.materials.json",
        )
        mesh.type = "MESH"
        mesh.parent = package_root
        mesh.material_slots = [FakeSlot(FakeMaterial("mat"))]
        package_root.children.append(mesh)
        package = types.SimpleNamespace(
            scene_path=(FAKE_ROOT / "test_scene.json"),
            package_name="Test Package",
            load_material_sidecar=lambda path: types.SimpleNamespace(submaterials=[types.SimpleNamespace(index=0, submaterial_name=path)]),
        )
        importer_stub = sys.modules["sb_pkg_test_runtime.importer"]
        importer_stub.events = []
        shared_glow_calls: list[tuple[object, float]] = []

        original_load = self.package_ops._load_package_from_root
        original_suspend = self.package_ops._suspend_heavy_viewports
        original_mode = self.package_ops._temporary_object_mode
        original_engine_enabled = self.package_ops.engine_glow_control_enabled
        original_shared_enabled = self.package_ops.shared_glow_control_enabled
        original_shared_strength = self.package_ops.shared_glow_strength
        original_apply_shared = self.package_ops.apply_shared_glow_to_package_root
        try:
            self.package_ops._load_package_from_root = lambda _root: package
            self.package_ops._suspend_heavy_viewports = _no_suspend
            self.package_ops._temporary_object_mode = _no_mode
            self.package_ops.engine_glow_control_enabled = lambda _root: False
            self.package_ops.shared_glow_control_enabled = lambda _root: True
            self.package_ops.shared_glow_strength = lambda _root: 2.5
            self.package_ops.apply_shared_glow_to_package_root = (
                lambda root, value: shared_glow_calls.append((root, value)) or 1
            )
            self.package_ops.refresh_materials_for_package_root(
                types.SimpleNamespace(view_layer=FakeViewLayer()),
                package_root,
            )
        finally:
            self.package_ops._load_package_from_root = original_load
            self.package_ops._suspend_heavy_viewports = original_suspend
            self.package_ops._temporary_object_mode = original_mode
            self.package_ops.engine_glow_control_enabled = original_engine_enabled
            self.package_ops.shared_glow_control_enabled = original_shared_enabled
            self.package_ops.shared_glow_strength = original_shared_strength
            self.package_ops.apply_shared_glow_to_package_root = original_apply_shared

        self.assertEqual(shared_glow_calls, [(package_root, 2.5)])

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

    def test_apply_paint_to_package_root_restores_base_sidecar_when_leaving_variant(self) -> None:
        @contextmanager
        def _no_suspend(_context):
            yield

        @contextmanager
        def _no_mode(_context):
            yield

        package_root = FakeObject(
            "StarBreaker RSI Scorpius",
            starbreaker_paint_variant_sidecar="variant.materials.json",
            starbreaker_palette_id="palette/skull",
        )
        package_root.type = "EMPTY"
        child = FakeObject(
            "livery_decal_body",
            starbreaker_material_sidecar="variant.materials.json",
            starbreaker_instance_json=json.dumps({"material_sidecar": "base.materials.json"}),
        )
        child.type = "MESH"
        child.parent = package_root
        package_root.children.append(child)

        fake_package = types.SimpleNamespace(
            paints={},
            liveries={"default": types.SimpleNamespace(material_sidecars=["base.materials.json"])},
            scene=types.SimpleNamespace(interiors=[], root_entity=types.SimpleNamespace(material_sidecar="base.materials.json", palette_id=None)),
        )

        rebuild_calls: list[tuple[str, str | None, str | None]] = []

        class FakeImporter:
            def __init__(self, context, package, package_root=None, create_template_collection=True):
                self.context = context
                self.package = package
                self.package_root = package_root

            def rebuild_object_materials(self, obj, palette_id):
                rebuild_calls.append((obj.name, obj.get("starbreaker_material_sidecar"), palette_id))
                return 1

            def publish_translation_report(self):
                return {}

            def drawn_host_slots(self, package_root) -> dict:
                return {}

            def repaint_decal_copies(self, package_root, slots_before) -> None:
                pass

            def apply_projected_decals(self, package_root):
                return []

            def apply_relief_pom_foreign_hosts(self, package_root):
                return 0

            def apply_raised_sheet_shadows(self, package_root):
                return 0

            def apply_environment_probes(self, package_root):
                return []

            def apply_holo_volumes(self, package_root):
                return []

            def apply_fog_volumes(self, package_root):
                return []

            def apply_area_lights(self, package_root):
                return {}

            def apply_skin_media(self, package_root):
                return None

        importer_stub = sys.modules["sb_pkg_test_runtime.importer"]
        original_importer = importer_stub.PackageImporter
        original_loader = self.package_ops._load_package_from_root
        original_scene_instance = self.package_ops._scene_instance_from_object
        original_suspend = self.package_ops._suspend_heavy_viewports
        original_mode = self.package_ops._temporary_object_mode
        try:
            importer_stub.PackageImporter = FakeImporter
            self.package_ops._load_package_from_root = lambda _root: fake_package
            self.package_ops._scene_instance_from_object = lambda obj: types.SimpleNamespace(material_sidecar="base.materials.json")
            self.package_ops._suspend_heavy_viewports = _no_suspend
            self.package_ops._temporary_object_mode = _no_mode

            applied = self.package_ops.apply_paint_to_package_root(
                types.SimpleNamespace(),
                package_root,
                "palette/rsi_scorpius",
            )
        finally:
            importer_stub.PackageImporter = original_importer
            self.package_ops._load_package_from_root = original_loader
            self.package_ops._scene_instance_from_object = original_scene_instance
            self.package_ops._suspend_heavy_viewports = original_suspend
            self.package_ops._temporary_object_mode = original_mode

        self.assertEqual(applied, 1)
        self.assertEqual(child.get("starbreaker_material_sidecar"), "base.materials.json")
        self.assertNotIn("starbreaker_paint_variant_sidecar", package_root)
        self.assertEqual(rebuild_calls, [("livery_decal_body", "base.materials.json", "palette/rsi_scorpius")])

    def test_iter_apply_paint_steps_per_object_and_stops_with_paint_recorded(self) -> None:
        """WOR-2490: the paint switch runs one object per step; a stop leaves the
        objects not rebuilt pointing at the new paint, so applying it again ends it."""

        @contextmanager
        def _no_cm(_context):
            yield

        package_root = FakeObject("StarBreaker RSI Scorpius", starbreaker_palette_id="palette/rsi_scorpius")
        package_root.type = "EMPTY"
        children = []
        for name in ("hull_a", "hull_b", "hull_c"):
            child = FakeObject(name, starbreaker_material_sidecar="base.materials.json")
            child.type = "MESH"
            child.parent = package_root
            package_root.children.append(child)
            children.append(child)

        fake_package = types.SimpleNamespace(
            paints={"palette/skull": types.SimpleNamespace(exterior_material_sidecar="variant.materials.json")},
            liveries={"default": types.SimpleNamespace(material_sidecars=["base.materials.json"])},
            scene=types.SimpleNamespace(
                interiors=[],
                root_entity=types.SimpleNamespace(material_sidecar="base.materials.json", palette_id="palette/rsi_scorpius"),
            ),
        )
        rebuilt: list[str] = []

        class FakeImporter:
            def __init__(self, context, package, package_root=None, create_template_collection=True):
                pass

            def rebuild_object_materials(self, obj, palette_id):
                rebuilt.append(obj.name)
                return 1

            def publish_translation_report(self):
                return {}

            def drawn_host_slots(self, package_root) -> dict:
                return {}

            def repaint_decal_copies(self, package_root, slots_before) -> None:
                pass

        importer_stub = sys.modules["sb_pkg_test_runtime.importer"]
        saved = (
            importer_stub.PackageImporter,
            self.package_ops._load_package_from_root,
            self.package_ops._scene_instance_from_object,
            self.package_ops._suspend_heavy_viewports,
            self.package_ops._temporary_object_mode,
        )
        stop = {"value": False}
        try:
            importer_stub.PackageImporter = FakeImporter
            self.package_ops._load_package_from_root = lambda _root: fake_package
            self.package_ops._scene_instance_from_object = lambda obj: types.SimpleNamespace(material_sidecar="base.materials.json")
            self.package_ops._suspend_heavy_viewports = _no_cm
            self.package_ops._temporary_object_mode = _no_cm
            steps = self.package_ops.iter_apply_paint_to_package_root(
                types.SimpleNamespace(), package_root, "palette/skull", should_stop=lambda: stop["value"]
            )
            self.assertEqual(next(steps)[1], "Painting 0/3 objects")
            self.assertEqual(next(steps)[1], "Painting 1/3 objects")
            self.assertEqual(len(rebuilt), 1)
            stop["value"] = True
            remaining = list(steps)
        finally:
            (
                importer_stub.PackageImporter,
                self.package_ops._load_package_from_root,
                self.package_ops._scene_instance_from_object,
                self.package_ops._suspend_heavy_viewports,
                self.package_ops._temporary_object_mode,
            ) = saved

        self.assertEqual(len(rebuilt), 1)
        self.assertEqual(remaining[-1][1], "Cleaning up...")
        self.assertEqual(
            [child.get("starbreaker_material_sidecar") for child in children], ["variant.materials.json"] * 3
        )
        self.assertEqual(package_root.get("starbreaker_paint_variant_sidecar"), "variant.materials.json")
        self.assertEqual(package_root.get("starbreaker_palette_id"), "palette/skull")

    def test_stopped_switch_from_variant_to_palette_paint_is_rebuilt_on_reapply(self) -> None:
        """WOR-2490 review: a stop while leaving a variant paint for a palette-only
        paint must not take the palette-only fast path on reapply, which would
        leave the objects not rebuilt on the old variant's materials."""

        @contextmanager
        def _no_cm(_context):
            yield

        package_root = FakeObject(
            "StarBreaker RSI Scorpius",
            starbreaker_palette_id="palette/skull",
            starbreaker_paint_variant_sidecar="variant.materials.json",
        )
        package_root.type = "EMPTY"
        for name in ("hull_a", "hull_b", "hull_c"):
            child = FakeObject(name, starbreaker_material_sidecar="variant.materials.json")
            child.type = "MESH"
            child.parent = package_root
            package_root.children.append(child)

        fake_package = types.SimpleNamespace(
            paints={"palette/skull": types.SimpleNamespace(exterior_material_sidecar="variant.materials.json")},
            liveries={"default": types.SimpleNamespace(material_sidecars=["base.materials.json"])},
            scene=types.SimpleNamespace(
                interiors=[],
                root_entity=types.SimpleNamespace(material_sidecar="base.materials.json", palette_id="palette/rsi_scorpius"),
            ),
        )
        rebuilt: list[str] = []
        fast_path: list[str] = []

        class FakeImporter:
            def __init__(self, context, package, package_root=None, create_template_collection=True):
                pass

            def rebuild_object_materials(self, obj, palette_id):
                rebuilt.append(obj.name)
                return 1

            def publish_translation_report(self):
                return {}

            def drawn_host_slots(self, package_root) -> dict:
                return {}

            def repaint_decal_copies(self, package_root, slots_before) -> None:
                pass

        importer_stub = sys.modules["sb_pkg_test_runtime.importer"]
        saved = (
            importer_stub.PackageImporter,
            self.package_ops._load_package_from_root,
            self.package_ops._scene_instance_from_object,
            self.package_ops._suspend_heavy_viewports,
            self.package_ops._temporary_object_mode,
            self.package_ops.apply_palette_to_package_root,
        )
        stop = {"value": False}
        try:
            importer_stub.PackageImporter = FakeImporter
            self.package_ops._load_package_from_root = lambda _root: fake_package
            self.package_ops._scene_instance_from_object = lambda obj: types.SimpleNamespace(
                material_sidecar="base.materials.json", palette_id=None
            )
            self.package_ops._suspend_heavy_viewports = _no_cm
            self.package_ops._temporary_object_mode = _no_cm
            self.package_ops.apply_palette_to_package_root = lambda _c, _r, pid: fast_path.append(pid) or 0
            steps = self.package_ops.iter_apply_paint_to_package_root(
                types.SimpleNamespace(), package_root, "palette/plain", should_stop=lambda: stop["value"]
            )
            next(steps)
            next(steps)
            stop["value"] = True
            list(steps)
            self.assertEqual(len(rebuilt), 1)
            rebuilt.clear()
            self.package_ops.apply_paint_to_package_root(types.SimpleNamespace(), package_root, "palette/plain")
        finally:
            (
                importer_stub.PackageImporter,
                self.package_ops._load_package_from_root,
                self.package_ops._scene_instance_from_object,
                self.package_ops._suspend_heavy_viewports,
                self.package_ops._temporary_object_mode,
                self.package_ops.apply_palette_to_package_root,
            ) = saved

        self.assertEqual(fast_path, [])
        self.assertEqual(sorted(rebuilt), ["hull_a", "hull_b", "hull_c"])
        self.assertIsNone(package_root.get("starbreaker_paint_variant_sidecar"))

    def test_apply_livery_to_package_root_exits_active_paint_variant(self) -> None:
        @contextmanager
        def _no_suspend(_context):
            yield

        @contextmanager
        def _no_mode(_context):
            yield

        package_root = FakeObject(
            "StarBreaker Behr P6LR",
            starbreaker_paint_variant_sidecar="variant.materials.json",
            starbreaker_palette_id="palette/store01",
        )
        package_root.type = "EMPTY"
        child = FakeObject(
            "p6lr_body",
            starbreaker_material_sidecar="variant.materials.json",
            starbreaker_instance_json=json.dumps({"material_sidecar": "base.materials.json"}),
        )
        child.type = "MESH"
        child.parent = package_root
        package_root.children.append(child)

        fake_package = types.SimpleNamespace(
            scene=types.SimpleNamespace(
                root_entity=types.SimpleNamespace(
                    material_sidecar="base.materials.json",
                    palette_id="palette/base",
                )
            )
        )

        resolver_calls: list[tuple[str, str | None]] = []
        rebuild_calls: list[tuple[str, str | None, str | None]] = []

        def _resolver(_package, livery_id, _instance, sidecar):
            resolver_calls.append((livery_id, sidecar))
            return "palette/base"

        class FakeImporter:
            def __init__(self, context, package, package_root=None, create_template_collection=True):
                self.context = context
                self.package = package
                self.package_root = package_root

            def rebuild_object_materials(self, obj, palette_id):
                rebuild_calls.append((obj.name, obj.get("starbreaker_material_sidecar"), palette_id))
                return 1

            def publish_translation_report(self):
                return {}

            def drawn_host_slots(self, package_root) -> dict:
                return {}

            def repaint_decal_copies(self, package_root, slots_before) -> None:
                pass

            def apply_projected_decals(self, package_root):
                return []

            def apply_relief_pom_foreign_hosts(self, package_root):
                return 0

            def apply_raised_sheet_shadows(self, package_root):
                return 0

            def apply_environment_probes(self, package_root):
                return []

            def apply_holo_volumes(self, package_root):
                return []

            def apply_fog_volumes(self, package_root):
                return []

            def apply_area_lights(self, package_root):
                return {}

            def apply_skin_media(self, package_root):
                return None

        importer_stub = sys.modules["sb_pkg_test_runtime.importer"]
        original_importer = importer_stub.PackageImporter
        original_loader = self.package_ops._load_package_from_root
        original_resolver = self.package_ops.palette_id_for_livery_instance
        original_scene_instance = self.package_ops._scene_instance_from_object
        original_suspend = self.package_ops._suspend_heavy_viewports
        original_mode = self.package_ops._temporary_object_mode
        try:
            importer_stub.PackageImporter = FakeImporter
            self.package_ops._load_package_from_root = lambda _root: fake_package
            self.package_ops.palette_id_for_livery_instance = _resolver
            self.package_ops._scene_instance_from_object = (
                lambda obj: types.SimpleNamespace(material_sidecar="base.materials.json")
                if obj is child
                else None
            )
            self.package_ops._suspend_heavy_viewports = _no_suspend
            self.package_ops._temporary_object_mode = _no_mode

            applied = self.package_ops.apply_livery_to_package_root(
                types.SimpleNamespace(),
                package_root,
                "palette/behr_sniper_ballistic_01",
            )
        finally:
            importer_stub.PackageImporter = original_importer
            self.package_ops._load_package_from_root = original_loader
            self.package_ops.palette_id_for_livery_instance = original_resolver
            self.package_ops._scene_instance_from_object = original_scene_instance
            self.package_ops._suspend_heavy_viewports = original_suspend
            self.package_ops._temporary_object_mode = original_mode

        self.assertEqual(applied, 1)
        self.assertEqual(child.get("starbreaker_material_sidecar"), "base.materials.json")
        self.assertNotIn("starbreaker_paint_variant_sidecar", package_root)
        self.assertEqual(
            resolver_calls,
            [
                ("palette/behr_sniper_ballistic_01", "base.materials.json"),
                ("palette/behr_sniper_ballistic_01", "base.materials.json"),
            ],
        )
        self.assertEqual(rebuild_calls, [("p6lr_body", "base.materials.json", "palette/base")])

    def test_unnamed_submaterial_is_refreshable_by_index(self) -> None:
        """A UIPlane-style submaterial with no name (e.g. screen_16x9_a) must
        still be matched to its sidecar entry by slot index so the load-post
        refresh rebuilds it instead of skipping it."""
        po = self.package_ops
        sidecar = types.SimpleNamespace(submaterials=[types.SimpleNamespace(index=0)])
        material = FakeMaterial("rtt_comms_opaque_hightech_mtl__00")  # node_tree=None
        obj = FakeObject("screen_16x9_a")
        obj.type = "MESH"
        obj.material_slots = [FakeSlot(material)]

        # Precondition: the exported name canonicalises to empty.
        self.assertEqual(
            po._canonical_source_name("rtt_comms_opaque_hightech_mtl__00"), ""
        )
        self.assertTrue(po._material_slot_can_refresh(obj, 0, material, sidecar))
        self.assertTrue(po._object_needs_material_refresh(obj, sidecar))

    def test_a_name_that_ends_with_a_space_is_refreshable(self) -> None:
        """The .mtl of a paint can name a submaterial with a space at the end (WOR-4045). An object with
        only that slot was skipped at the load and stayed white."""
        po = self.package_ops
        record = types.SimpleNamespace(index=20, submaterial_name="metal_Primary_Stencil ")
        sidecar = types.SimpleNamespace(submaterials=[record])
        material = FakeMaterial("ship_camo_mtl_metal_Primary_Stencil _08")
        obj = FakeObject("door")
        obj.type = "MESH"
        obj.material_slots = [FakeSlot(material)]

        self.assertTrue(po._object_needs_material_refresh(obj, sidecar))
        self.assertIs(po._source_submaterial_for_slot(obj, 0, material, sidecar), record)

    def test_mesh_without_slots_needs_a_refresh_only_with_faces(self) -> None:
        """The exporter gives a mesh with no faces no slot (WOR-4003): there is nothing to build."""
        po = self.package_ops
        sidecar = types.SimpleNamespace(submaterials=[types.SimpleNamespace(index=0)])
        obj = FakeObject("wheel_invisible")
        obj.type = "MESH"
        obj.data = FakeMeshData()
        self.assertFalse(po._object_needs_material_refresh(obj, sidecar))
        obj.data = FakeMeshData(vertex_count=3, polygon_count=1)
        self.assertTrue(po._object_needs_material_refresh(obj, sidecar))

    def test_unnamed_submaterial_without_matching_index_is_not_refreshable(self) -> None:
        """The index fallback must not green-light a slot whose index has no
        submaterial in the sidecar."""
        po = self.package_ops
        sidecar = types.SimpleNamespace(submaterials=[types.SimpleNamespace(index=0)])
        material = FakeMaterial("rtt_comms_opaque_hightech_mtl__00")
        obj = FakeObject("screen_16x9_a")
        obj.type = "MESH"
        obj.material_slots = [FakeSlot(material)]

        # Slot index 1 has no submaterial in the sidecar -> not refreshable.
        self.assertFalse(po._material_slot_can_refresh(obj, 1, material, sidecar))

    def test_unnamed_submaterial_index_fallback_gated_on_slot_map_none(self) -> None:
        """When a slot map sends this slot to None (a deliberate "no match"),
        the raw-slot_index fallback for an unnamed submaterial must not widen
        it back to refreshable."""
        po = self.package_ops
        sidecar = types.SimpleNamespace(submaterials=[types.SimpleNamespace(index=0)])
        material = FakeMaterial("rtt_comms_opaque_hightech_mtl__00")  # node_tree=None
        obj = FakeObject("screen_16x9_a")
        obj.type = "MESH"
        obj.material_slots = [FakeSlot(material)]
        # The mesh data carries a slot map that maps slot 0 to None.
        obj.data = {self.package_ops.PROP_IMPORTED_SLOT_MAP: "[null]"}

        self.assertFalse(po._material_slot_can_refresh(obj, 0, material, sidecar))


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
