from __future__ import annotations

import importlib.util
import contextlib
import io
import json
import sys
import types
import unittest
from pathlib import Path
from types import SimpleNamespace

ADDON_ROOT = Path(__file__).resolve().parent.parent / "starbreaker_addon"


class _FakeObject(dict):
    def __init__(self, name: str, data: object | None):
        super().__init__()
        self.name = name
        self.data = data
        self.empty_display_type = None
        self.parent = None
        self.rotation_mode = None
        self.matrix_basis = None


def _load_orchestration() -> types.ModuleType:
    bpy = sys.modules.get("bpy")
    if bpy is None:
        bpy = types.ModuleType("bpy")
        sys.modules["bpy"] = bpy
    bpy.types = types.SimpleNamespace(Context=object, Object=object)

    class _Objects:
        def __iter__(self):
            return iter(())

        def new(self, name: str, data: object | None):
            return _FakeObject(name, data)

    bpy.data = types.SimpleNamespace(objects=_Objects(), materials=[])

    mathutils = sys.modules.get("mathutils")
    if mathutils is None:
        mathutils = types.ModuleType("mathutils")
        sys.modules["mathutils"] = mathutils

    class _Euler:
        def __init__(self, *args, **kwargs):
            pass

        def to_quaternion(self):
            return SimpleNamespace()

    class _Matrix:
        def __init__(self, *args, **kwargs):
            self.args = args

        def inverted(self):
            return self

    class _Quaternion:
        def __init__(self, *args, **kwargs):
            pass

    mathutils.Euler = _Euler
    mathutils.Matrix = _Matrix
    mathutils.Quaternion = _Quaternion

    def _load(name: str, path: Path) -> types.ModuleType:
        spec = importlib.util.spec_from_file_location(name, str(path))
        assert spec is not None and spec.loader is not None
        module = importlib.util.module_from_spec(spec)
        sys.modules[name] = module
        spec.loader.exec_module(module)
        return module

    constants = _load(
        "sb_scene_test_constants",
        ADDON_ROOT / "runtime" / "constants.py",
    )
    runtime_pkg = types.ModuleType("sb_scene_test_runtime")
    runtime_pkg.__path__ = [str(ADDON_ROOT / "runtime")]
    sys.modules["sb_scene_test_runtime"] = runtime_pkg
    sys.modules["sb_scene_test_runtime.constants"] = constants

    importer_pkg = types.ModuleType("sb_scene_test_runtime.importer")
    importer_pkg.__path__ = [str(ADDON_ROOT / "runtime" / "importer")]
    sys.modules["sb_scene_test_runtime.importer"] = importer_pkg

    addon_pkg = types.ModuleType("sb_scene_test_addon")
    addon_pkg.__path__ = [str(ADDON_ROOT)]
    sys.modules["sb_scene_test_addon"] = addon_pkg

    package_ops_stub = types.ModuleType("sb_scene_test_runtime.package_ops")
    package_ops_stub._effective_exterior_material_sidecars = lambda *args, **kwargs: None
    package_ops_stub._exterior_material_sidecars = lambda *args, **kwargs: None
    package_ops_stub._paint_variant_for_palette_id = lambda *args, **kwargs: None
    package_ops_stub._string_prop = lambda *args, **kwargs: None
    sys.modules["sb_scene_test_runtime.package_ops"] = package_ops_stub

    for submodule, names in {
        "manifest": ("MaterialSidecar", "PackageBundle", "SceneInstanceRecord", "SubmaterialRecord"),
        "palette": ("palette_for_id", "resolved_palette_id"),
    }.items():
        stub = types.ModuleType(f"sb_scene_test_addon.{submodule}")
        for name in names:
            if name[0].islower():
                setattr(stub, name, lambda *args, **kwargs: None)
            else:
                setattr(stub, name, type(name, (), {}))
        sys.modules[f"sb_scene_test_addon.{submodule}"] = stub

    for submodule, class_name in {
        "builders": "BuildersMixin",
        "glow_surfaces": "GlowSurfacesMixin",
        "decals": "DecalsMixin",
        "groups": "GroupsMixin",
        "layers": "LayersMixin",
        "materials": "MaterialsMixin",
        "palette": "PaletteMixin",
        "translated": "TranslatedMixin",
        "projected_decals": "ProjectedDecalsMixin",
        "environment_probes": "EnvironmentProbesMixin",
        "fog_volumes": "FogVolumesMixin",
        "holo_volumes": "HoloVolumesMixin",
        "area_lights": "AreaLightsMixin",
        "skin_medium": "SkinMediumMixin",
    }.items():
        stub = types.ModuleType(f"sb_scene_test_runtime.importer.{submodule}")
        setattr(stub, class_name, type(class_name, (), {}))
        sys.modules[f"sb_scene_test_runtime.importer.{submodule}"] = stub
    sys.modules["sb_scene_test_runtime.importer.materials"]._material_datablock_is_valid = (
        lambda material: material is not None
    )

    missing_data_stub = types.ModuleType("sb_scene_test_runtime.importer.missing_data")
    missing_data_stub.submaterial_for_ui_object = lambda submaterial: submaterial
    sys.modules["sb_scene_test_runtime.importer.missing_data"] = missing_data_stub

    nodraw_faces_stub = types.ModuleType("sb_scene_test_runtime.importer.nodraw_faces")
    nodraw_faces_stub.hide_nodraw_faces = lambda obj: None
    sys.modules["sb_scene_test_runtime.importer.nodraw_faces"] = nodraw_faces_stub
    glass_panes_stub = types.ModuleType("sb_scene_test_runtime.importer.glass_panes")
    glass_panes_stub.separate_glass_panes = lambda obj: None
    sys.modules["sb_scene_test_runtime.importer.glass_panes"] = glass_panes_stub

    types_stub = types.ModuleType("sb_scene_test_runtime.importer.types")
    types_stub.ImportedTemplate = type("ImportedTemplate", (), {})
    types_stub._bake_bitangent_sign_attribute = lambda *args, **kwargs: None
    types_stub.BITANGENT_SIGN_ATTRIBUTE = "starbreaker_bitangent_sign"
    sys.modules["sb_scene_test_runtime.importer.types"] = types_stub

    slot_ids_stub = types.ModuleType("sb_scene_test_runtime.importer.slot_ids")
    slot_ids_stub.authored_slot_ids = lambda *args, **kwargs: None
    slot_ids_stub.report_unresolved_slots = lambda *args, **kwargs: False
    slot_ids_stub.hidden_submaterial = lambda *args, **kwargs: None
    slot_ids_stub.unresolved_placeholder_submaterial = lambda *args, **kwargs: None
    slot_ids_stub.is_decal_host_variant = lambda *args, **kwargs: False
    slot_ids_stub.slot_mtl_ids = lambda *args, **kwargs: None
    slot_ids_stub.release_generated_slot_overrides = lambda *args, **kwargs: 0
    sys.modules["sb_scene_test_runtime.importer.slot_ids"] = slot_ids_stub

    utils_stub = types.ModuleType("sb_scene_test_runtime.importer.utils")
    utils_stub._canonical_material_sidecar_path = lambda *args, **kwargs: None
    utils_stub._canonical_source_name = lambda *args, **kwargs: None
    utils_stub._gltf_matrix_to_blender_basis = lambda matrix: ("gltf", matrix)
    utils_stub._remapped_submaterial_for_slot = lambda *args, **kwargs: None
    utils_stub._scene_attachment_offset_to_blender = lambda *args, **kwargs: None
    utils_stub._scene_light_quaternion_to_blender = lambda *args, **kwargs: None
    utils_stub._scene_matrix_to_blender = lambda matrix: ("converted", matrix)
    utils_stub._scene_container_matrix_to_blender = lambda matrix: ("container", matrix)
    utils_stub._scene_position_to_blender = lambda *args, **kwargs: None
    utils_stub._scene_quaternion_to_blender = lambda *args, **kwargs: None
    utils_stub._slot_mapping_for_object = lambda *args, **kwargs: None
    utils_stub._slot_mapping_source_sidecar_path = lambda *args, **kwargs: None
    utils_stub._slot_names_for_object = lambda *args, **kwargs: None
    utils_stub._should_neutralize_axis_root = lambda *args, **kwargs: False
    utils_stub._unique_submaterials_by_name = lambda *args, **kwargs: []
    sys.modules["sb_scene_test_runtime.importer.utils"] = utils_stub

    source = (ADDON_ROOT / "runtime" / "importer" / "orchestration.py").read_text()
    source = source.replace("from ...", "from sb_scene_test_addon.")
    source = source.replace("from ..constants import", "from sb_scene_test_runtime.constants import")
    source = source.replace("from ..package_ops import", "from sb_scene_test_runtime.package_ops import")
    source = source.replace("from ..container_scope import", "from sb_scene_test_runtime.container_scope import")
    source = source.replace("from ..instance_glow import", "from sb_scene_test_runtime.instance_glow import")
    source = source.replace("from ..light_specular import", "from sb_scene_test_runtime.light_specular import")
    source = source.replace("from ..lamp_fog import", "from sb_scene_test_runtime.lamp_fog import")
    source = source.replace("from ..lighting_mode import", "from sb_scene_test_runtime.lighting_mode import")
    source = source.replace("from ..material_handoff import", "from sb_scene_test_runtime.material_handoff import")
    source = source.replace("from ..paint_table import", "from sb_scene_test_runtime.paint_table import")
    source = source.replace("from ..decal_offset import", "from sb_scene_test_runtime.decal_offset import")
    source = source.replace("from ..render_rule import", "from sb_scene_test_runtime.render_rule import")
    source = source.replace("from .", "from sb_scene_test_runtime.importer.")
    module = types.ModuleType("sb_scene_test_runtime.importer.orchestration")
    module.__file__ = str(ADDON_ROOT / "runtime" / "importer" / "orchestration.py")
    exec(compile(source, module.__file__, "exec"), module.__dict__)
    return module


class InstantiateSceneInstanceTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.orchestration = _load_orchestration()

    def test_resolved_no_rotation_keeps_parent_node_parenting(self) -> None:
        linked: list[object] = []

        class _Importer:
            def __init__(self) -> None:
                self.collection = SimpleNamespace(objects=SimpleNamespace(link=linked.append))

            def _effective_palette_id(self, palette_id):
                return palette_id

            def _palette_id_for_instance(self, record):
                return None

            def ensure_template(self, mesh_asset):
                raise RuntimeError("missing template")

            def _apply_instance_metadata(self, objects, record, effective_palette_id):
                self.metadata = (objects, record, effective_palette_id)

            def _flush_pending_view_layer_update(self):
                pass

        importer = _Importer()
        parent = SimpleNamespace(name="root")
        parent_node = SimpleNamespace(name="hardpoint")
        record = SimpleNamespace(
            entity_name="child",
            parent_entity_name="root",
            parent_node_name="hardpoint",
            resolved_no_rotation=True,
            local_transform_sc=((1.0, 0.0, 0.0, 0.0), (0.0, 1.0, 0.0, 0.0), (0.0, 0.0, 1.0, 0.0), (0.0, 0.0, 0.0, 1.0)),
            source_transform_basis="cryengine_z_up",
            offset_position=(0.0, 0.0, 0.0),
            offset_rotation=(0.0, 0.0, 0.0),
            no_rotation=True,
            mesh_asset="missing.glb",
            raw={"landing_gear_index": 0},
        )

        anchor, clones = self.orchestration.OrchestrationMixin.instantiate_scene_instance(
            importer,
            record,
            parent,
            parent_node,
        )

        self.assertIs(anchor.parent, parent_node)
        self.assertEqual(anchor.matrix_basis, ("converted", record.local_transform_sc))
        self.assertEqual(anchor["starbreaker_attachment_owner"], "root")
        self.assertEqual(anchor["starbreaker_attachment_node"], "hardpoint")
        self.assertEqual(anchor["starbreaker_landing_gear_index"], 0)
        self.assertEqual(clones, [anchor])
        self.assertEqual(linked, [anchor])

    def test_gltf_transform_basis_uses_direct_matrix_payload(self) -> None:
        linked: list[object] = []

        class _Importer:
            def __init__(self) -> None:
                self.collection = SimpleNamespace(objects=SimpleNamespace(link=linked.append))

            def _effective_palette_id(self, palette_id):
                return palette_id

            def _palette_id_for_instance(self, record):
                return None

            def ensure_template(self, mesh_asset):
                raise RuntimeError("missing template")

            def _apply_instance_metadata(self, objects, record, effective_palette_id):
                self.metadata = (objects, record, effective_palette_id)

            def _flush_pending_view_layer_update(self):
                pass

        importer = _Importer()
        parent = SimpleNamespace(name="root")
        parent_node = SimpleNamespace(name="hardpoint")
        record = SimpleNamespace(
            entity_name="child",
            parent_entity_name=None,
            parent_node_name=None,
            resolved_no_rotation=False,
            local_transform_sc=((1.0, 0.0, 0.0, 0.0), (0.0, 1.0, 0.0, 0.0), (0.0, 0.0, 1.0, 0.0), (0.0, 0.0, 0.0, 1.0)),
            source_transform_basis="gltf_y_up",
            offset_position=(0.0, 0.0, 0.0),
            offset_rotation=(0.0, 0.0, 0.0),
            no_rotation=False,
            mesh_asset="missing.glb",
        )

        anchor, clones = self.orchestration.OrchestrationMixin.instantiate_scene_instance(
            importer,
            record,
            parent,
            parent_node,
        )

        self.assertIs(anchor.parent, parent_node)
        self.assertEqual(anchor.matrix_basis, ("gltf", record.local_transform_sc))
        self.assertEqual(clones, [anchor])
        self.assertEqual(linked, [anchor])



class ParentPartFallbackTests(unittest.TestCase):
    """WOR-3512: a child whose parent node does not exist hangs on its parent part."""

    def _import(self, children: list[dict]) -> list[tuple[str, object, bool]]:
        """``(entity name, parent node, keep_gltf_frame)`` per child; each entity has one
        axis wrapper and the nodes listed in ``nodes``."""
        from starbreaker_addon.manifest import SceneManifest
        module = _load_orchestration()
        module._canonical_source_name = lambda name: name
        scene = SceneManifest.from_value({
            "root_entity": {"entity_name": "ship", "nodes": ["hull_port"]}, "children": children, "interiors": []})
        placed: list[tuple[str, object, bool]] = []
        self.hidden: list[list[str]] = []

        class _Importer(module.OrchestrationMixin):
            def __init__(self) -> None:
                self.package = SimpleNamespace(scene=scene, package_name="synthetic")
                self.package_root = _FakeObject("package", None)
                self.node_index_by_entity_name = {}
                self.context = SimpleNamespace(scene={})

            def __getattr__(self, name):  # every other step of the import does nothing
                if name.startswith("__"):
                    raise AttributeError(name)
                return lambda *args, **kwargs: None

            def instantiate_scene_instance(self, record, parent, parent_node=None, keep_gltf_frame=False):
                if record.entity_name != "ship":
                    placed.append((record.entity_name, parent_node and parent_node.name, keep_gltf_frame))
                nodes = ["CryEngine_Z_up", *record.raw.get("nodes", [])]
                objects = [_FakeObject(name, None) for name in nodes]
                for obj, name in zip(objects, nodes):
                    obj["starbreaker_source_node_name"] = name
                    obj.name = f"{record.raw.get('label', record.entity_name)}:{name}"
                return _FakeObject(record.entity_name, None), objects

            def _hide_objects(self, objects):
                hidden.append([obj.name for obj in objects])

        hidden = self.hidden
        for step in ("_advance_progress", "_emit_progress", "_start_progress", "_ensure_runtime_shared_groups",
                     "_bake_pom_mesh_bitangent_signs", "_apply_deferred_pom_background_bias",
                     "_flush_pending_view_layer_update", "_flush_pending_orphan_materials"):
            setattr(_Importer, step, lambda self, *args, **kwargs: None)
        _Importer._create_package_root = lambda self, palette_id=None: _FakeObject("package", None)
        _Importer().import_scene(prefer_cycles=False)
        return placed

    def test_unknown_node_hangs_on_the_parent_part(self) -> None:
        placed = self._import([
            {"entity_name": "turret", "parent_entity_name": "ship", "parent_node_name": "hull_port"},
            {"entity_name": "ring", "parent_entity_name": "turret", "parent_node_name": "no_such_node"},
        ])
        self.assertEqual(placed[1], ("ring", "turret:CryEngine_Z_up", True))

    def test_known_node_and_ship_children_keep_their_parent(self) -> None:
        placed = self._import([
            {"entity_name": "turret", "parent_entity_name": "ship", "parent_node_name": "hull_port", "nodes": ["gun_port"]},
            {"entity_name": "gun", "parent_entity_name": "turret", "parent_node_name": "gun_port"},
            {"entity_name": "relay", "parent_entity_name": "ship", "parent_node_name": "no_such_node"},
            {"entity_name": "loose", "parent_entity_name": "never_exported", "parent_node_name": "no_such_node"},
        ])
        self.assertEqual(placed, [("turret", "ship:hull_port", False), ("gun", "turret:gun_port", False),
                                  ("relay", None, False), ("loose", None, False)])

    def test_node_of_a_part_further_up_wins_over_the_parent_part(self) -> None:
        # A wheel of a tread names a node of the hull; a part may also have its parent's name.
        placed = self._import([
            {"entity_name": "tread", "parent_entity_name": "ship", "parent_node_name": "hull_port", "nodes": ["laser_port"]},
            {"entity_name": "wheel", "parent_entity_name": "tread", "parent_node_name": "hull_port"},
            {"entity_name": "laser", "parent_entity_name": "tread", "parent_node_name": "laser_port"},
            {"entity_name": "laser", "parent_entity_name": "laser", "parent_node_name": "laser_port"},
            {"entity_name": "tip", "parent_entity_name": "laser", "parent_node_name": "no_such_node"},
        ])
        self.assertEqual(placed[1], ("wheel", "ship:hull_port", False))
        self.assertEqual(placed[3], ("laser", "tread:laser_port", False))
        self.assertEqual(placed[4], ("tip", "laser:CryEngine_Z_up", True))

    def test_node_name_that_differs_only_in_case_is_found(self) -> None:
        # WOR-3540: the ship itself, a parent part, and a node further up.
        placed = self._import([
            {"entity_name": "turret", "parent_entity_name": "ship", "parent_node_name": "Hull_Port", "nodes": ["gun_port"]},
            {"entity_name": "gun", "parent_entity_name": "turret", "parent_node_name": "Gun_Port"},
            {"entity_name": "wheel", "parent_entity_name": "turret", "parent_node_name": "HULL_PORT"},
        ])
        self.assertEqual(placed, [("turret", "ship:hull_port", False), ("gun", "turret:gun_port", False),
                                  ("wheel", "ship:hull_port", False)])

    def test_nodes_that_differ_only_in_case_need_the_exact_name(self) -> None:
        placed = self._import([
            {"entity_name": "wing", "parent_entity_name": "ship", "parent_node_name": "hull_port",
             "nodes": ["Rudder_Left", "rudder_left"]},
            {"entity_name": "upper", "parent_entity_name": "wing", "parent_node_name": "Rudder_Left"},
            {"entity_name": "lower", "parent_entity_name": "wing", "parent_node_name": "rudder_left"},
            {"entity_name": "neither", "parent_entity_name": "wing", "parent_node_name": "RUDDER_LEFT"},
        ])
        self.assertEqual([row[1] for row in placed[1:]],
                         ["wing:Rudder_Left", "wing:rudder_left", "wing:CryEngine_Z_up"])

    def test_two_parts_with_one_name_each_get_their_own_child(self) -> None:
        placed = self._import([
            {"entity_name": "head", "label": "left", "parent_entity_name": "ship", "parent_node_name": "hull_port"},
            {"entity_name": "scraper", "parent_entity_name": "head", "parent_node_name": "no_such_node"},
            {"entity_name": "head", "label": "right", "parent_entity_name": "ship", "parent_node_name": "hull_port"},
            {"entity_name": "scraper", "parent_entity_name": "head", "parent_node_name": "no_such_node"},
        ])
        self.assertEqual([row[1] for row in placed if row[0] == "scraper"],
                         ["left:CryEngine_Z_up", "right:CryEngine_Z_up"])

    def test_missile_with_no_node_and_no_offset_is_hidden(self) -> None:
        # WOR-3680: the game data do not say where it goes; the log names the rack and the port.
        def child(name: str, node: str, item_type: str | None = "Missile", **extra) -> dict:
            return {"entity_name": name, "parent_entity_name": "rack", "parent_node_name": node,
                    "item_type": item_type, **extra}

        log = io.StringIO()
        with contextlib.redirect_stdout(log):
            placed = self._import([
                {"entity_name": "rack", "parent_entity_name": "ship", "parent_node_name": "hull_port",
                 "nodes": ["missile_01_attach"]},
                child("on_node", "Missile_01_Attach"),
                child("on_hull_node", "hull_port"),
                child("lost", "missile_02_attach"),
                child("moved", "missile_02_attach", offset_position=[0, 1, 0]),
                child("turned", "missile_02_attach", offset_rotation=[0, 0, 90]),
                child("ring", "no_such_node", "TurretBase"),
                child("old_package", "no_such_node", None),
            ])
        self.assertEqual(len(placed), 8)
        self.assertEqual(self.hidden, [["lost", "lost:CryEngine_Z_up"]])
        lines = [line for line in log.getvalue().splitlines() if "not shown" in line]
        self.assertEqual(len(lines), 1)
        self.assertIn("rack", lines[0])
        self.assertIn("missile_02_attach", lines[0])


class EntityLightImportTests(unittest.TestCase):
    def test_entity_helper_frames_and_missing_helper_fallback(self):
        from starbreaker_addon.manifest import SceneInstanceRecord
        module = _load_orchestration()
        anchor, joint = object(), object()
        calls = []
        importer = SimpleNamespace(_index_nodes=lambda _: {"Joint": joint},
                                   create_light=lambda light, parent: calls.append((light, parent)))
        record = SceneInstanceRecord.from_value({"lights": [
            {"name": "attached", "parent_node_name": "joint", "position": [8,9,10],
             "direction_sc": [0,1,0], "parent_local_position": [1,2,3], "parent_local_rotation": [1,0,0,0]},
            {"name": "unresolved", "parent_node_name": "absent", "position": [4,5,6]},
        ]})
        module.import_entity_lights(importer, record, anchor, [])
        self.assertEqual(len(calls), 2)
        self.assertIs(calls[0][1], joint)
        self.assertEqual(calls[0][0].position, (1,2,3))
        self.assertEqual(calls[0][0].rotation, (1,0,0,0))
        self.assertIsNone(calls[0][0].direction_sc)
        self.assertIs(calls[1][1], anchor)
        self.assertEqual(calls[1][0].position, (4,5,6))

    def test_scene_import_keeps_root_child_and_interior_lights_once(self):
        from starbreaker_addon.manifest import SceneManifest
        module = _load_orchestration()
        scene = SceneManifest.from_value({"root_entity": {"entity_name": "root", "lights": [{"name": "root-light"}]},
            "children": [{"entity_name": "child", "lights": [{"name": "child-light"}]}],
            "interiors": [{"name": "room", "lights": [{"name": "interior-light"}]}]})
        calls = []
        noop = lambda *a, **k: None
        importer = SimpleNamespace(package=SimpleNamespace(scene=scene, package_name="synthetic"),
            package_root=_FakeObject("package", None), node_index_by_entity_name={},
            _create_package_root=lambda _: _FakeObject("package", None),
            _start_progress=noop, _ensure_runtime_shared_groups=noop, _advance_progress=noop,
            instantiate_scene_instance=lambda *a, **k: (_FakeObject("anchor", None), []),
            _index_nodes=lambda _: {}, _scene_root_parent=lambda _: None,
            create_light=lambda light, parent: calls.append(light.name),
            import_interior_container=lambda interior, *_: (calls.extend(l.name for l in interior.lights), _FakeObject("anchor", None))[1],
            apply_relief_pom_foreign_hosts=lambda root: 0,
            apply_raised_sheet_shadows=lambda root: 0,
            apply_projected_decals=lambda root: calls.append(f"projectors:{root.name}"),
            apply_environment_probes=lambda root: calls.append(f"env_probes:{root.name}"),
            apply_fog_volumes=lambda root: calls.append(f"fog:{root.name}"),
            apply_holo_volumes=lambda root: calls.append(f"holo:{root.name}"),
            apply_area_lights=lambda root: calls.append(f"area_lights:{root.name}"),
            apply_skin_media=lambda root: calls.append(f"skin_media:{root.name}"),
            _bake_pom_mesh_bitangent_signs=noop, _apply_deferred_pom_background_bias=noop,
            _flush_pending_view_layer_update=noop, _flush_pending_orphan_materials=noop, _emit_progress=noop,
            context=SimpleNamespace(scene={}))
        module.OrchestrationMixin.import_scene(importer, prefer_cycles=False)
        self.assertEqual(importer.context.scene, {"starbreaker_game_match": 0.0})  # the emission gate (WOR-1973)
        self.assertEqual(calls, ["root-light", "child-light", "interior-light", "projectors:package", "holo:package", "env_probes:package",
                                 "fog:package", "area_lights:package", "skin_media:package"])


    def test_interior_container_anchor_undoes_axis_conversion(self):
        # WOR-847: the container anchor must use the container conversion,
        # not the plain scene conversion, or the interior turns +90 deg on X.
        module = _load_orchestration()
        linked = []
        collection = SimpleNamespace(objects=SimpleNamespace(link=linked.append))
        importer = SimpleNamespace(node_index_by_entity_name={},
            _ensure_interior_collection=lambda: collection,
            _flush_pending_view_layer_update=lambda: None)
        matrix = ((1.0, 0.0, 0.0, 0.0), (0.0, 1.0, 0.0, 0.0), (0.0, 0.0, 1.0, 0.0), (0.0, 5.0, 0.0, 1.0))
        interior = SimpleNamespace(name="cabin", parent_entity_name=None, parent_node_name=None,
            container_transform=matrix, placements=[], lights=[])
        package_root = _FakeObject("package", None)
        anchor = module.OrchestrationMixin.import_interior_container(importer, interior, package_root)
        self.assertEqual(anchor.name, "interior_cabin")
        self.assertIs(anchor.parent, package_root)
        self.assertEqual(anchor.matrix_local, ("container", matrix))

    def test_interior_uses_exact_authored_default_registered_as_regular_palette(self):
        module = _load_orchestration()
        module.SceneInstanceRecord = lambda **fields: SimpleNamespace(**fields)
        unrelated_id = "palette/another_placement"
        default_id = "palette/authored_default"
        palettes = {unrelated_id: object(), default_id: object()}
        root = SimpleNamespace(palette_id=None)
        package = SimpleNamespace(palettes=palettes, scene=SimpleNamespace(root_entity=root))
        collection = SimpleNamespace(objects=SimpleNamespace(link=lambda _: None))
        requests = []
        importer = SimpleNamespace(
            package=package,
            node_index_by_entity_name={},
            _ensure_interior_collection=lambda: collection,
            _flush_pending_view_layer_update=lambda: None,
            _sidecar_default_palette_id=lambda _: default_id,
            _effective_palette_id=lambda request: request or unrelated_id,
            _advance_progress=lambda _: None,
            ensure_template=lambda _: "template",
            instantiate_template=lambda *args, **kwargs: [],
            _apply_instance_metadata=lambda objects, instance, palette: requests.append(palette),
        )
        placement = SimpleNamespace(
            raw={}, entity_class_guid="guid", cgf_path=None, material_path=None,
            material_sidecar="component.materials.json", mesh_asset="component",
            ui_bindings=[], transform=None,
        )
        interior = SimpleNamespace(
            name="cabin", parent_entity_name=None, parent_node_name=None,
            palette_id=None, container_transform=None, placements=[placement], lights=[],
        )
        for root_id, explicit, expected in [
            (None, None, default_id),
            (None, unrelated_id, unrelated_id),
            (unrelated_id, None, unrelated_id),
        ]:
            with self.subTest(root=root_id, explicit=explicit):
                root.palette_id = root_id
                placement.raw = {"palette_id": explicit}
                module.OrchestrationMixin.import_interior_container(
                    importer, interior, _FakeObject("package", None)
                )
                self.assertEqual(requests.pop(), expected)

    def test_a_linked_placement_gets_the_instance_glow_of_its_lights(self):
        # WOR-1382: import_package gives the clones of a GeomLink-linked brush the
        # property scene.blend carries, before their materials are built.
        module = _load_orchestration()
        collection = SimpleNamespace(objects=SimpleNamespace(link=lambda _: None))
        seen = []
        # A planar light of 1 x 3 m: its geometry term (WOR-1524) is 3 x (1 + 1/1)^2 = 12.
        light = {"geom_link_brush_key": "7", "source_container_index": 0, "glow_multiplier": 2.0,
                 "light_type": "Planar", "plane_width_m": 1.0, "plane_height_m": 3.0, "active_state": "on", "states": {"on": {"color": [1.0, 0.5, 0.25], "intensity_raw": 3.0}}}
        scene_raw = {"interiors": [{"lights": [light]}]}
        placements = [SimpleNamespace(raw={"brush_key": brush}, entity_class_guid="guid", cgf_path=None,
                                      material_path=None, material_sidecar=None, mesh_asset="m", ui_bindings=[],
                                      transform=None) for brush in ("7", "8")]
        importer = SimpleNamespace(node_index_by_entity_name={}, _ensure_interior_collection=lambda: collection,
            _flush_pending_view_layer_update=lambda: None, _effective_palette_id=lambda _: None,
            _advance_progress=lambda _: None, ensure_template=lambda _: "template",
            instantiate_template=lambda *a, **k: [_FakeObject("clone", None)],
            _apply_instance_metadata=lambda *a: None,
            _linked_instance_glows=lambda: module.linked_instance_glows(scene_raw),
            rebuild_object_materials=lambda obj, _: seen.append(obj.get("starbreaker_instance_glow")))
        module.SceneInstanceRecord = lambda **fields: SimpleNamespace(**fields)
        interior = SimpleNamespace(name="cabin", parent_entity_name=None, parent_node_name=None, palette_id=None,
            container_transform=None, placements=placements, lights=[])
        module.OrchestrationMixin.import_interior_container(importer, interior, _FakeObject("package", None), 0)
        self.assertEqual(len(seen), 2)
        self.assertEqual(json.loads(seen[0]), {"active": [72.0, 36.0, 18.0], "states": {"on": [72.0, 36.0, 18.0]}})
        self.assertIsNone(seen[1])


if __name__ == "__main__":  # pragma: no cover
    unittest.main()
