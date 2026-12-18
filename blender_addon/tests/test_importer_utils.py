"""Unit tests for starbreaker_addon.runtime.importer.utils helpers.

Covers the nearest-index duplicate-name selection logic added in Phase 57
(``_remapped_submaterial_for_slot``) and the helper builders
``_submaterials_by_name`` / ``_unique_submaterials_by_name``.

These tests run without a live Blender process (``bpy`` is stubbed out).
"""

from __future__ import annotations

import json
import sys
import types
from typing import Any
import unittest
from pathlib import Path

ADDON_ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ADDON_ROOT))

# ---------------------------------------------------------------------------
# Stub bpy and mathutils so that utils.py can be imported outside Blender.
# ---------------------------------------------------------------------------

if "mathutils" not in sys.modules:
    mathutils = types.ModuleType("mathutils")

    class _Matrix(tuple):
        def __new__(cls, rows):
            return tuple.__new__(cls, rows)

        def inverted(self):
            return self

    class _Quaternion(tuple):
        def __new__(cls, values):
            return tuple.__new__(cls, values)

    mathutils.Matrix = _Matrix
    mathutils.Quaternion = _Quaternion
    sys.modules["mathutils"] = mathutils

if "bpy" not in sys.modules:
    bpy = types.ModuleType("bpy")
    bpy.types = types.SimpleNamespace(
        Context=object,
        Material=object,
        NodeLinks=object,
        Nodes=object,
        Object=object,
        ShaderNodeTexImage=object,
    )
    bpy.data = types.SimpleNamespace(node_groups=[], images=[])
    sys.modules["bpy"] = bpy

if "numpy" not in sys.modules:
    numpy = types.ModuleType("numpy")
    numpy.float32 = float
    numpy.empty = lambda length, dtype=None: [0.0] * length
    sys.modules["numpy"] = numpy

# Ensure package hierarchy is registered.
for _pkg in ("starbreaker_addon", "starbreaker_addon.runtime", "starbreaker_addon.runtime.importer"):
    if _pkg not in sys.modules:
        _mod = types.ModuleType(_pkg)
        _parts = _pkg.replace("starbreaker_addon", str(ADDON_ROOT / "starbreaker_addon"))
        _mod.__path__ = [str(ADDON_ROOT / Path(*_pkg.split(".")))]
        sys.modules[_pkg] = _mod

from starbreaker_addon.manifest import MaterialSidecar, SubmaterialRecord
from starbreaker_addon.runtime.importer.materials import MaterialsMixin
from starbreaker_addon.runtime.constants import PROP_SUBMATERIAL_JSON
from starbreaker_addon.runtime.importer.slot_ids import slot_mtl_ids
from starbreaker_addon.runtime.importer.utils import (
    _canonical_source_name,
    _material_identity,
    _managed_material_runtime_graph_is_sane,
    _remapped_submaterial_for_slot,
    _submaterials_by_name,
    _unique_submaterials_by_name,
)


# ---------------------------------------------------------------------------
# Helpers
# ---------------------------------------------------------------------------

def _make_submaterial(index: int, name: str) -> SubmaterialRecord:
    """Build a minimal SubmaterialRecord stub for use in unit tests."""
    return SubmaterialRecord.from_value({"index": index, "submaterial_name": name})


def _make_sidecar(*entries: tuple[int, str]) -> MaterialSidecar:
    """Build a MaterialSidecar whose submaterials are the given (index, name) pairs."""
    submaterials = [_make_submaterial(idx, name) for idx, name in entries]
    return MaterialSidecar(
        geometry_path=None,
        normalized_export_relative_path=None,
        source_material_path=None,
        palette_contract={},
        submaterials=submaterials,
        raw={},
    )


class _FakeImageNode:
    def __init__(self, path: str | None):
        self.path = path
        self.outputs = _FakeOutputs(path)


class _FakeOutputs(dict):
    def __init__(self, path: str | None):
        super().__init__(
            {
                "Color": f"{path}:Color",
                "Alpha": f"{path}:Alpha",
                0: f"{path}:Color",
            }
        )


class _MaterialSocketProbe(MaterialsMixin):
    def __init__(self) -> None:
        self.image_paths: list[tuple[str | None, bool]] = []

    def _image_node(self, nodes, image_path, *, x, y, is_color, **_kwargs):
        self.image_paths.append((image_path, is_color))
        if image_path is None:
            return None
        return _FakeImageNode(image_path)


class _FakeGroupTree(dict):
    def __init__(self, name: str, signature: str, nodes: list[object] | None = None) -> None:
        super().__init__(starbreaker_runtime_built_signature=signature)
        self.name = name
        self.nodes = nodes or []


class _FakeGroupNode:
    bl_idname = "ShaderNodeGroup"

    def __init__(self, node_tree: _FakeGroupTree, inputs: tuple[str, ...] = ()) -> None:
        self.node_tree = node_tree
        self.inputs = {name: object() for name in inputs}


class _FakeNodeTree:
    def __init__(self, nodes: list[object]) -> None:
        self.nodes = nodes
        self.links = []


class _FakeManagedMaterial(dict):
    def __init__(self, template_key: str, node_tree: _FakeNodeTree | None) -> None:
        super().__init__(starbreaker_template_key=template_key)
        self.node_tree = node_tree


class _FakeMaterial(dict):
    def __init__(self, name: str) -> None:
        super().__init__()
        self.name = name


class _FakeMaterialSlots(list):
    pass


class _FakeMesh(dict):
    def __init__(self, names: list[str]) -> None:
        super().__init__()
        self.materials = _FakeMaterialSlots(_FakeMaterial(name) for name in names)

    def as_pointer(self) -> int:
        return 1


class _FakeMeshObject:
    type = "MESH"

    def __init__(self, names: list[str]) -> None:
        self.data = _FakeMesh(names)


# ---------------------------------------------------------------------------
# Tests for _submaterials_by_name
# ---------------------------------------------------------------------------

class TestCanonicalSourceName(unittest.TestCase):
    def test_strips_blender_numeric_suffix(self) -> None:
        self.assertEqual(_canonical_source_name("paint.001"), "paint")

    def test_native_blend_material_slot_name_maps_to_submaterial_name(self) -> None:
        self.assertEqual(
            _canonical_source_name("rsi_aurora_mk2_mtl_Decal_POM_07"),
            "Decal_POM",
        )

    def test_native_blend_material_slot_preserves_internal_numbers(self) -> None:
        self.assertEqual(
            _canonical_source_name("ship_mtl_screen_1x1_10"),
            "screen_1x1",
        )

    def test_decomposed_host_variant_maps_to_submaterial_name(self) -> None:
        self.assertEqual(
            _canonical_source_name(
                "esmg_fps_volt_quartz_collector_03_mat:pom_mat__host_primary"
            ),
            "pom_mat",
        )

    def test_decomposed_hashed_host_variant_maps_to_submaterial_name(self) -> None:
        self.assertEqual(
            _canonical_source_name(
                "drak_clipper_ext:Decal_POM_A#03e817cc__host_tertiary"
            ),
            "Decal_POM_A",
        )

    def test_decomposed_rgb_host_variant_strips_blender_numeric_suffix(self) -> None:
        self.assertEqual(
            _canonical_source_name("drak_vulture:pom_decals__host_rgb_1a2b3c.001"),
            "pom_decals",
        )


class TestManagedScreenMaterialGraph(unittest.TestCase):
    def test_screen_material_requires_current_runtime_group_signature(self) -> None:
        runtime_group = _FakeGroupTree("StarBreaker Runtime Screen", "screen_v1")
        material = _FakeManagedMaterial(
            "screen_hud",
            _FakeNodeTree([_FakeGroupNode(runtime_group, inputs=("Base Color",))]),
        )

        self.assertFalse(_managed_material_runtime_graph_is_sane(material))

    def test_screen_material_requires_material_level_pixelate_group(self) -> None:
        runtime_group = _FakeGroupTree("StarBreaker Runtime Screen", "screen_v4")
        material = _FakeManagedMaterial(
            "screen_hud",
            _FakeNodeTree([
                _FakeGroupNode(
                    runtime_group,
                    inputs=("Base Color", "Emission Strength", "Use CRT", "Vector", "X pixels", "Y pixels"),
                )
            ]),
        )

        self.assertFalse(_managed_material_runtime_graph_is_sane(material))

    def test_screen_material_accepts_current_crt_runtime_group(self) -> None:
        runtime_group = _FakeGroupTree(
            "StarBreaker Runtime Screen",
            "screen_v4",
            nodes=[
                _FakeGroupNode(_FakeGroupTree("RGB_grid", "")),
            ],
        )
        material = _FakeManagedMaterial(
            "screen_hud",
            _FakeNodeTree([
                _FakeGroupNode(
                    runtime_group,
                    inputs=("Base Color", "Emission Strength", "Use CRT", "Vector", "X pixels", "Y pixels"),
                ),
                _FakeGroupNode(_FakeGroupTree("Pixelate", "")),
            ]),
        )

        self.assertTrue(_managed_material_runtime_graph_is_sane(material))


# ---------------------------------------------------------------------------
# Tests for _submaterials_by_name
# ---------------------------------------------------------------------------

class TestSubmaterialsByName(unittest.TestCase):
    def test_groups_duplicate_names(self) -> None:
        sidecar = _make_sidecar((0, "paint"), (1, "glass"), (2, "paint"))
        grouped = _submaterials_by_name(sidecar)
        self.assertIn("paint", grouped)
        self.assertEqual(len(grouped["paint"]), 2)
        self.assertEqual([r.index for r in grouped["paint"]], [0, 2])

    def test_single_entry_per_unique_name(self) -> None:
        sidecar = _make_sidecar((0, "paint"), (1, "glass"))
        grouped = _submaterials_by_name(sidecar)
        self.assertEqual(len(grouped["paint"]), 1)
        self.assertEqual(len(grouped["glass"]), 1)

    def test_skips_blank_names(self) -> None:
        sidecar = _make_sidecar((0, ""), (1, "  "), (2, "metal"))
        grouped = _submaterials_by_name(sidecar)
        self.assertNotIn("", grouped)
        self.assertNotIn("  ", grouped)
        self.assertIn("metal", grouped)

    def test_native_blend_slot_names_map_to_sparse_sidecar_indices(self) -> None:
        sidecar = _make_sidecar(
            (1, "poms"),
            (2, "decals"),
            (3, "glow_mat"),
            (17, "stencil_decal"),
        )
        mapping = slot_mtl_ids(
            [None, None, None, None],
            None,
            [
                "bsnp_fps_behr_p6lr_mat_mtl_poms_00",
                "bsnp_fps_behr_p6lr_mat_mtl_decals_01",
                "bsnp_fps_behr_p6lr_mat_mtl_glow_mat_02",
                "bsnp_fps_behr_p6lr_mat_mtl_stencil_decal_014",
            ],
            _unique_submaterials_by_name(sidecar),
            _submaterials_by_name(sidecar),
        )
        self.assertEqual(mapping, [1, 2, 3, 17])

    def test_generated_decal_host_clone_slot_has_no_mtl_id(self) -> None:
        # WOR-1549: a relief clone is a copy of its host material, so it carries the
        # host's recorded .mtl ID. Its slot is generated, not authored: mapping it to
        # the host ID makes a repaint draw the host there and strands the decal faces.
        class _Material(dict):
            def __init__(self, name: str, **props: Any) -> None:
                super().__init__(props)
                self.name = name

        host = _Material("test:Panel_A", **{PROP_SUBMATERIAL_JSON: json.dumps({"index": 2})})
        clone = _Material(
            "test:Decal_POM_A__host_relief_0a1b2c3d",
            **{
                PROP_SUBMATERIAL_JSON: json.dumps({"index": 2}),
                "starbreaker_decal_host_material_key": "0a1b2c3d",
            },
        )
        sidecar = _make_sidecar((1, "Decal_POM_A"), (2, "Panel_A"))
        mapping = slot_mtl_ids(
            [None, host, clone],
            None,
            ["test_mtl_Decal_POM_A_01", "test_mtl_Panel_A_02", None],
            _unique_submaterials_by_name(sidecar),
            _submaterials_by_name(sidecar),
        )
        self.assertEqual(mapping, [1, 2, None])

    def test_authored_slot_overridden_by_a_generated_variant_keeps_its_mesh_id(self) -> None:
        # WOR-1580: an older build left a channel variant as the OBJECT override of the
        # authored decal slot; the mesh still holds the exporter's placeholder. The slot
        # is authored: it resolves from its mesh material and is rebuilt. Unmapped, the
        # stale variant stayed the decal source, resolved as its own base (the decal is
        # not in the file) and removed itself mid-refresh (ReferenceError).
        class _Material(dict):
            def __init__(self, name: str, **props: Any) -> None:
                super().__init__(props)
                self.name = name

        variant = _Material(
            "test:Decal_POM_A__host_secondary",
            **{
                PROP_SUBMATERIAL_JSON: json.dumps({"index": 1}),
                "starbreaker_decal_host_channel": "secondary",
            },
        )
        placeholder = _Material("test_mtl_Decal_POM_A_00")
        host = _Material("test:Panel_A", **{PROP_SUBMATERIAL_JSON: json.dumps({"index": 2})})
        sidecar = _make_sidecar((1, "Decal_POM_A"), (2, "Panel_A"))
        mapping = slot_mtl_ids(
            [variant, host, variant],
            [placeholder, host, variant],
            None,
            _unique_submaterials_by_name(sidecar),
            _submaterials_by_name(sidecar),
        )
        self.assertEqual(mapping, [1, 2, None])

    def test_clear_template_material_bindings_preserves_native_blend_slot_names(self) -> None:
        obj = _FakeMeshObject(
            [
                "bsnp_fps_behr_p6lr_mat_mtl_poms_00",
                "bsnp_fps_behr_p6lr_mat_mtl_stencil_decal_014",
            ]
        )

        MaterialsMixin._clear_template_material_bindings(object(), [obj])

        self.assertEqual(
            obj.data.get("starbreaker_imported_slot_names"),
            '["bsnp_fps_behr_p6lr_mat_mtl_poms_00", "bsnp_fps_behr_p6lr_mat_mtl_stencil_decal_014"]',
        )
        self.assertEqual(list(obj.data.materials), [None, None])


# ---------------------------------------------------------------------------
# Tests for _unique_submaterials_by_name
# ---------------------------------------------------------------------------

class TestUniqueSubmaterialsByName(unittest.TestCase):
    def test_excludes_duplicate_names(self) -> None:
        sidecar = _make_sidecar((0, "paint"), (1, "glass"), (2, "paint"))
        unique = _unique_submaterials_by_name(sidecar)
        self.assertNotIn("paint", unique)
        self.assertIn("glass", unique)

    def test_includes_unique_names(self) -> None:
        sidecar = _make_sidecar((0, "paint"), (1, "glass"))
        unique = _unique_submaterials_by_name(sidecar)
        self.assertIn("paint", unique)
        self.assertIn("glass", unique)

    def test_returns_first_record_for_unique(self) -> None:
        sidecar = _make_sidecar((3, "metal"))
        unique = _unique_submaterials_by_name(sidecar)
        self.assertEqual(unique["metal"].index, 3)


# ---------------------------------------------------------------------------
# Tests for _remapped_submaterial_for_slot  (Phase 57 fix)
# ---------------------------------------------------------------------------

class TestRemappedSubmaterialForSlot(unittest.TestCase):

    def _slot(
        self,
        source: SubmaterialRecord | None,
        fallback: int,
        by_index: dict[int, SubmaterialRecord],
        by_name: dict[str, SubmaterialRecord],
        by_name_all: dict[str, list[SubmaterialRecord]] | None = None,
    ) -> SubmaterialRecord | None:
        return _remapped_submaterial_for_slot(source, fallback, by_index, by_name, by_name_all)

    def test_unique_name_match_takes_priority_over_index(self) -> None:
        source = _make_submaterial(0, "glass")
        target_0 = _make_submaterial(0, "metal")
        target_1 = _make_submaterial(1, "glass")
        by_index = {0: target_0, 1: target_1}
        by_name = {"glass": target_1}
        result = self._slot(source, 0, by_index, by_name)
        self.assertIs(result, target_1)

    def test_falls_back_to_index_when_name_absent(self) -> None:
        source = _make_submaterial(0, "nonexistent")
        target_5 = _make_submaterial(5, "something_else")
        by_index = {5: target_5}
        by_name: dict[str, SubmaterialRecord] = {}
        result = self._slot(source, 5, by_index, by_name)
        self.assertIs(result, target_5)

    def test_none_source_falls_back_to_index(self) -> None:
        target_2 = _make_submaterial(2, "paint")
        by_index = {2: target_2}
        result = self._slot(None, 2, by_index, {})
        self.assertIs(result, target_2)

    def test_duplicate_names_picks_nearest_by_index(self) -> None:
        """Phase 57 fix: when a name maps to multiple submaterials, pick the one
        whose index is closest to fallback_index."""
        dup_near = _make_submaterial(3, "paint")
        dup_far = _make_submaterial(9, "paint")
        source = _make_submaterial(4, "paint")  # source index doesn't matter; fallback=4
        by_index: dict[int, SubmaterialRecord] = {}
        by_name: dict[str, SubmaterialRecord] = {}   # name absent from unique map (duplicate)
        by_name_all = {"paint": [dup_near, dup_far]}
        result = self._slot(source, 4, by_index, by_name, by_name_all)
        # |3-4| = 1 < |9-4| = 5 → should pick dup_near
        self.assertIs(result, dup_near)

    def test_duplicate_names_picks_nearest_when_far_is_closer(self) -> None:
        dup_near = _make_submaterial(1, "paint")
        dup_far = _make_submaterial(10, "paint")
        source = _make_submaterial(0, "paint")
        by_name_all = {"paint": [dup_near, dup_far]}
        result = self._slot(source, 9, {}, {}, by_name_all)
        # |1-9| = 8 vs |10-9| = 1 → should pick dup_far
        self.assertIs(result, dup_far)

    def test_by_name_all_not_queried_when_unique_match_exists(self) -> None:
        """If by_name has a unique match, by_name_all should be irrelevant."""
        unique = _make_submaterial(2, "paint")
        dup_a = _make_submaterial(0, "paint")
        dup_b = _make_submaterial(5, "paint")
        source = _make_submaterial(0, "paint")
        by_name = {"paint": unique}
        by_name_all = {"paint": [dup_a, dup_b]}
        result = self._slot(source, 0, {}, by_name, by_name_all)
        self.assertIs(result, unique)

    def test_blank_source_name_falls_back_to_index(self) -> None:
        source = _make_submaterial(0, "   ")  # blank name after strip
        target_7 = _make_submaterial(7, "anything")
        by_index = {7: target_7}
        result = self._slot(source, 7, by_index, {})
        self.assertIs(result, target_7)

    def test_returns_none_when_index_also_missing(self) -> None:
        source = _make_submaterial(0, "ghost")
        result = self._slot(source, 99, {}, {})
        self.assertIsNone(result)


# ---------------------------------------------------------------------------
# Tests for MeshDecal emission gating
# ---------------------------------------------------------------------------

class TestMaterialAlphaSources(unittest.TestCase):
    def test_stencil_decal_alpha_prefers_texslot7_stencil_texture(self) -> None:
        submaterial = SubmaterialRecord.from_value(
            {
                "shader_family": "MeshDecal",
                "decoded_feature_flags": {"has_stencil_map": True, "tokens": ["STENCIL_MAP"]},
                "texture_slots": [
                    {
                        "slot": "TexSlot1",
                        "role": "opacity",
                        "export_path": "Data/Textures/test/transparent_opacity.png",
                    },
                    {
                        "slot": "TexSlot7",
                        "role": "stencil",
                        "export_path": "Data/Textures/test/stencil.png",
                    },
                ],
            }
        )
        probe = _MaterialSocketProbe()

        alpha = probe._alpha_source_socket(
            object(),
            submaterial,
            {"opacity": "Data/Textures/test/transparent_opacity.png", "base_color": None},
            x=0,
            y=0,
        )

        self.assertEqual(alpha, "Data/Textures/test/stencil.png:Alpha")
        self.assertEqual(probe.image_paths, [("Data/Textures/test/stencil.png", True)])

    def test_non_stencil_decal_alpha_uses_generic_opacity(self) -> None:
        submaterial = SubmaterialRecord.from_value(
            {
                "shader_family": "MeshDecal",
                "decoded_feature_flags": {"has_decal": True, "tokens": ["DECAL"]},
                "texture_slots": [
                    {
                        "slot": "TexSlot7",
                        "role": "stencil",
                        "export_path": "Data/Textures/test/stencil.png",
                    },
                ],
            }
        )
        probe = _MaterialSocketProbe()

        alpha = probe._alpha_source_socket(
            object(),
            submaterial,
            {"opacity": "Data/Textures/test/opacity.png", "base_color": None},
            x=0,
            y=0,
        )

        self.assertEqual(alpha, "Data/Textures/test/opacity.png:Color")
        self.assertEqual(probe.image_paths, [("Data/Textures/test/opacity.png", False)])

# ---------------------------------------------------------------------------
# Tests for _material_identity  (Phase 57 cache-key dedup)
# ---------------------------------------------------------------------------

class TestMaterialIdentityCacheKey(unittest.TestCase):
    """Verify that _material_identity uses the canonical sidecar path, not the
    raw sidecar_path argument, so two callers with different path strings but
    the same underlying sidecar produce the same cache key (Phase 57 fix)."""

    def _make_minimal_sidecar(self, normalized_path: str | None) -> MaterialSidecar:
        return MaterialSidecar(
            geometry_path=None,
            normalized_export_relative_path=normalized_path,
            source_material_path="Data/hull.mtl",
            palette_contract={},
            submaterials=[],
            raw={},
        )

    def _make_submaterial_record(self) -> SubmaterialRecord:
        return SubmaterialRecord.from_value({
            "index": 0,
            "submaterial_name": "hull_panel",
        })

    def test_different_sidecar_paths_with_same_normalized_path_produce_same_key(self) -> None:
        """Two different sidecar_path values (e.g. hash-variant vs canonical)
        with the same normalized_export_relative_path must produce the same
        identity hash — the Phase 57 dedup fix."""
        sidecar = self._make_minimal_sidecar("Data/Objects/Ships/hull_TEX0.materials.json")
        submaterial = self._make_submaterial_record()
        key_a = _material_identity(
            "Data/Objects/Ships/hull_TEX0.materials.json",
            sidecar,
            submaterial,
            None,
            "none",
        )
        key_b = _material_identity(
            "Data/Objects/Ships/hull-7735c1b7.materials.json",  # hash-variant path
            sidecar,
            submaterial,
            None,
            "none",
        )
        self.assertEqual(key_a, key_b, "different sidecar_path strings must produce the same key when normalized_export_relative_path is set")

    def test_same_path_produces_same_key_deterministically(self) -> None:
        sidecar = self._make_minimal_sidecar("Data/Objects/Ships/hull_TEX0.materials.json")
        submaterial = self._make_submaterial_record()
        key1 = _material_identity("Data/Objects/Ships/hull_TEX0.materials.json", sidecar, submaterial, None, "none")
        key2 = _material_identity("Data/Objects/Ships/hull_TEX0.materials.json", sidecar, submaterial, None, "none")
        self.assertEqual(key1, key2)

    def test_different_submaterials_produce_different_keys(self) -> None:
        sidecar = self._make_minimal_sidecar("Data/Objects/Ships/hull_TEX0.materials.json")
        sub_a = SubmaterialRecord.from_value({"index": 0, "submaterial_name": "hull_panel"})
        sub_b = SubmaterialRecord.from_value({"index": 1, "submaterial_name": "glass_pane"})
        key_a = _material_identity("Data/hull.materials.json", sidecar, sub_a, None, "none")
        key_b = _material_identity("Data/hull.materials.json", sidecar, sub_b, None, "none")
        self.assertNotEqual(key_a, key_b)

    def test_different_palette_scopes_produce_different_keys(self) -> None:
        sidecar = self._make_minimal_sidecar("Data/Objects/Ships/hull_TEX0.materials.json")
        submaterial = self._make_submaterial_record()
        key_none = _material_identity("Data/hull.materials.json", sidecar, submaterial, None, "none")
        key_primary = _material_identity("Data/hull.materials.json", sidecar, submaterial, None, "primary")
        self.assertNotEqual(key_none, key_primary)

    def test_fallback_to_sidecar_path_when_no_normalized_path(self) -> None:
        """When normalized_export_relative_path is None, sidecar_path itself
        is used as the canonical key, so identical sidecar_path values still
        deduplicate correctly."""
        sidecar = self._make_minimal_sidecar(None)
        submaterial = self._make_submaterial_record()
        key1 = _material_identity("Data/hull.materials.json", sidecar, submaterial, None, "none")
        key2 = _material_identity("Data/hull.materials.json", sidecar, submaterial, None, "none")
        self.assertEqual(key1, key2)


class TestReliefPomHostCloneRebuild(unittest.TestCase):
    """WOR-1580: a relief clone from an earlier import is rebuilt, and every mesh slot that
    used it gets the new one. Clone names are shared across meshes, so the first object to
    reach a clone must not leave another mesh's decal faces on an empty slot."""

    NAME = "m:Decal_POM_A__host_relief_93ce2c70"

    def _ensure(self, builds: bool, illum_relief: bool = False):
        from starbreaker_addon.runtime.importer import relief_pom_host_binding as binding

        meshes: list[list[Any]] = []
        removed: list[Any] = []

        class _Mat(dict):
            def __init__(self, name: str) -> None:
                super().__init__()
                self.name = name

            def copy(self):
                return _Mat(self.name + ".001")

            def user_remap(self, new) -> None:
                for mesh_slots in meshes:
                    for i, material in enumerate(mesh_slots):
                        if material is self:
                            mesh_slots[i] = new

        class _Materials(dict):
            def remove(self, material, do_unlink=True):
                removed.append(material)
                for mesh_slots in meshes:
                    for i, m in enumerate(mesh_slots):
                        if m is material:
                            mesh_slots[i] = None

        stale = _Mat(self.NAME)
        other_mesh = [stale]  # another mesh still drawing the stale clone
        meshes.append(other_mesh)

        class _Importer:
            _decal_host_variant_base_material = staticmethod(lambda decal: decal)
            _decal_host_material_key = staticmethod(lambda material: "93ce2c70")
            _decal_host_variant_base_name = staticmethod(lambda decal: "m:Decal_POM_A")
            _decal_host_variant_was_issued = staticmethod(lambda *args: False)
            _set_decal_host_variant_identity = staticmethod(lambda *args: None)
            _issue_decal_host_variant = staticmethod(lambda clone: None)
            _illum_pom_is_relief_only = staticmethod(lambda material: illum_relief)

        blend_normals: list[bool] = []

        def build(clone, decal, *, blend_normal=True):
            blend_normals.append(blend_normal)
            return builds

        saved_bpy, saved_build = binding.bpy, binding.build_relief_pom_host_material
        binding.bpy = types.SimpleNamespace(data=types.SimpleNamespace(materials=_Materials({self.NAME: stale})))
        binding.build_relief_pom_host_material = build
        try:
            clone = binding.ensure_relief_pom_host_clone(_Importer(), _Mat("m:Decal_POM_A"), _Mat("m:Panel_LF_Metal_A"))
        finally:
            binding.bpy, binding.build_relief_pom_host_material = saved_bpy, saved_build
        self.blend_normals = blend_normals
        return clone, stale, other_mesh, removed

    def test_mesh_decal_clone_blends_the_decal_normal(self) -> None:
        self._ensure(builds=True)
        self.assertEqual(self.blend_normals, [True])

    def test_illum_relief_clone_keeps_the_host_normal(self) -> None:
        # WOR-2435: IllumDecalPS with _RT_MULTIPLYBLEND returns the albedo only.
        self._ensure(builds=True, illum_relief=True)
        self.assertEqual(self.blend_normals, [False])

    def test_stale_clone_users_move_to_the_rebuilt_clone(self) -> None:
        clone, stale, other_mesh, removed = self._ensure(builds=True)
        self.assertIsNot(clone, stale)
        self.assertEqual(clone.name, self.NAME)
        self.assertTrue(any(m is stale for m in removed))
        self.assertIs(other_mesh[0], clone)

    def test_stale_clone_stays_when_no_clone_builds(self) -> None:
        # Its users' own refresh folds their faces back to the decal slot; removing it
        # here would leave those faces on an empty slot.
        clone, stale, other_mesh, removed = self._ensure(builds=False)
        self.assertIsNone(clone)
        self.assertFalse(any(m is stale for m in removed))
        self.assertIs(other_mesh[0], stale)


class TestReliefPomHostBindingCopiesOnlyOnChange(unittest.TestCase):
    """WOR-2501: a linked mesh is copied (made local) only when a decal face gets a clone."""

    def _bind(self, clone_builds: bool):
        from starbreaker_addon.runtime.importer import relief_pom_host_binding as binding

        decal, host, clone = _FakeMaterial("m:Decal_POM_A"), _FakeMaterial("m:Panel_A"), _FakeMaterial("m:clone")
        polygons = [types.SimpleNamespace(index=0, material_index=0), types.SimpleNamespace(index=1, material_index=1)]
        mesh = types.SimpleNamespace(polygons=polygons, library="Data/test.blend")
        obj = types.SimpleNamespace(
            data=mesh,
            material_slots=[types.SimpleNamespace(material=host), types.SimpleNamespace(material=decal)],
        )
        copies: list[Any] = []

        class _Importer:
            _material_is_mesh_decal_host_candidate = staticmethod(lambda m: m is host)
            _id_pointer = staticmethod(id)
            _object_material_index_for_variant = staticmethod(lambda o, m: 2)

            def _local_mesh_for_edit(self, o):
                copies.append(o)
                return o.data

        saved = (binding.nearest_host_triangles, binding.move_host_values, binding.restore_decal_values,
                 binding.ensure_relief_pom_host_clone)
        binding.nearest_host_triangles = lambda m, decal_faces, host_faces: {1: (0, (0, 1, 2), (0, 1, 2))}
        binding.move_host_values = lambda m, triangles: None
        binding.restore_decal_values = lambda m, faces: len(faces)
        binding.ensure_relief_pom_host_clone = lambda importer, d, h: clone if clone_builds else None
        try:
            changed = binding.bind_relief_pom_host_clones(_Importer(), obj, {1: decal})
        finally:
            (binding.nearest_host_triangles, binding.move_host_values, binding.restore_decal_values,
             binding.ensure_relief_pom_host_clone) = saved
        return changed, copies, polygons

    def test_no_copy_when_no_clone_builds(self) -> None:
        changed, copies, polygons = self._bind(clone_builds=False)
        self.assertEqual(changed, 0)
        self.assertEqual(copies, [])
        self.assertEqual(polygons[1].material_index, 1)

    def test_copy_when_a_face_moves_to_its_clone(self) -> None:
        changed, copies, polygons = self._bind(clone_builds=True)
        self.assertEqual(changed, 1)
        self.assertEqual(len(copies), 1)
        self.assertEqual(polygons[1].material_index, 2)


class TestReleaseGeneratedSlotOverrides(unittest.TestCase):
    """WOR-1580: before WOR-1549 a repaint overrode a relief clone's slot on the object
    with the plain host. A refresh hands such a slot back to the mesh's clone."""

    def test_object_override_on_a_generated_mesh_slot_goes_back_to_data(self) -> None:
        from starbreaker_addon.runtime.importer.slot_ids import release_generated_slot_overrides

        class _Mat(dict):
            def __init__(self, name: str) -> None:
                super().__init__()
                self.name = name

        host = _Mat("m:Panel_LF_Metal_A")
        clone = _Mat("m:Decal_POM_A__host_relief_93ce2c70")
        override = types.SimpleNamespace(link="OBJECT", material=host)
        authored = types.SimpleNamespace(link="OBJECT", material=host)
        obj = types.SimpleNamespace(
            material_slots=[authored, override],
            data=types.SimpleNamespace(materials=[host, clone]),
        )

        self.assertEqual(release_generated_slot_overrides(obj), 1)
        self.assertEqual(override.link, "DATA")
        self.assertEqual(authored.link, "OBJECT")


if __name__ == "__main__":
    unittest.main()
