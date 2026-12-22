"""A paint switch keeps each face's .mtl ID (WOR-1333).

Engine rule: a face keeps its .mtl ID when the ship swaps its .mtl for a paint
.mtl. The slot resolves to that ID through the source sidecar (or the ID the
slot's material recorded), and the ID is looked up in the paint sidecar. An ID
the paint sidecar has no entry for is hidden there (the exporter drops NoDraw
records), so the slot gets a NoDraw material. Never a slot-position match.
"""
from __future__ import annotations

import contextlib
import io
import json
import unittest
from types import SimpleNamespace
from unittest.mock import patch

from test_decal_offset import (
    FakeMaterial,
    FakeMesh,
    FakeObject,
    FakePolygon,
    FakeSlot,
    OrchestrationImporterUnderTest,
)
from starbreaker_addon.manifest import SubmaterialRecord
from starbreaker_addon.runtime.constants import PROP_SUBMATERIAL_JSON

DEFAULT_SIDECAR = "Data/synthetic/ship_ext_TEX0.materials.json"
PAINT_SIDECAR = "Data/synthetic/ship_ext_paint_TEX0.materials.json"


def _record(index: int, name: str) -> SubmaterialRecord:
    return SubmaterialRecord.from_value(
        {"index": index, "submaterial_name": name, "shader": "HardSurface", "shader_family": "HardSurface"}
    )


class _Sidecar:
    def __init__(self, *records: SubmaterialRecord):
        self.submaterials = list(records)
        self.normalized_export_relative_path = None
        self.source_material_path = None
        self.raw = {"authored_material_set": {"attributes": [{"name": "MtlFlags", "value": "256"}]}}


# ID 1 exists in both; ID 30 only in the default (hidden in the paint);
# ID 29 only in the paint (hidden in the default); ID 43 in both.
SIDECARS = {
    DEFAULT_SIDECAR: _Sidecar(_record(1, "structure_alpha"), _record(30, "stencil_b"), _record(43, "trim")),
    PAINT_SIDECAR: _Sidecar(_record(1, "structure_alpha"), _record(29, "stencil"), _record(43, "trim")),
}


class _Package:
    palettes: dict = {}

    def __init__(self):
        self.scene = SimpleNamespace(
            root_entity=SimpleNamespace(palette_id=None, entity_name="synthetic_ship"), children=[]
        )

    def load_material_sidecar(self, path):
        return SIDECARS.get(path)


class _Importer(OrchestrationImporterUnderTest):
    def __init__(self):
        super().__init__(None)
        self.package = _Package()
        self.built: list[tuple[str, int, str, str]] = []

    def material_for_submaterial(self, sidecar_path, sidecar, submaterial, palette, ui_image_path=None):
        self.built.append(
            (sidecar_path, submaterial.index, submaterial.submaterial_name, submaterial.shader_family)
        )
        return FakeMaterial(
            f"built_{submaterial.index}",
            **{PROP_SUBMATERIAL_JSON: json.dumps(submaterial.raw, sort_keys=True)},
        )


class _Mesh(FakeMesh):
    """A mesh with no slot map and no slot names: the IDs come from the slots."""

    def get(self, _key, default=None):
        return default


def _built_material(name: str, index: int) -> FakeMaterial:
    return FakeMaterial(name, **{PROP_SUBMATERIAL_JSON: json.dumps({"index": index, "submaterial_name": name})})


def _object(slot_materials, current_sidecar: str) -> FakeObject:
    return FakeObject(
        material_slots=[FakeSlot(material) for material in slot_materials],
        mesh=_Mesh(polygons=[], vertex_count=0),
        name="synthetic_hull",
        starbreaker_material_sidecar=current_sidecar,
        starbreaker_instance_json=json.dumps(
            {"entity_name": "synthetic_hull", "mesh_asset": "Data/synthetic/ship.blend", "material_sidecar": DEFAULT_SIDECAR}
        ),
    )


def _rebuild(obj) -> list[tuple[str, int, str, str]]:
    importer = _Importer()
    with contextlib.redirect_stdout(io.StringIO()):
        importer.rebuild_object_materials(obj, None)
    return importer.built


class PaintSwitchKeepsMtlIdTests(unittest.TestCase):
    def test_slot_hidden_in_paint_gets_nodraw_not_the_record_at_its_position(self) -> None:
        # Slot 1 holds ID 30. The paint has no ID 30; it has ID 1 at the slot's position.
        obj = _object(
            [_built_material("ship_ext:trim", 43), _built_material("ship_ext:stencil_b", 30)],
            PAINT_SIDECAR,
        )

        built = _rebuild(obj)

        self.assertEqual(
            built,
            [
                (PAINT_SIDECAR, 43, "trim", "HardSurface"),
                (PAINT_SIDECAR, 30, "stencil_b", "NoDraw"),
            ],
        )

    def test_exporter_placeholder_resolves_its_id_through_the_source_sidecar(self) -> None:
        # Placeholder slot materials carry only the default .mtl name.
        obj = _object([FakeMaterial("ship_ext:trim"), FakeMaterial("ship_ext:stencil_b")], PAINT_SIDECAR)

        built = _rebuild(obj)

        self.assertEqual([entry[1:] for entry in built], [(43, "trim", "HardSurface"), (30, "stencil_b", "NoDraw")])

    def test_return_to_default_restores_the_id_the_nodraw_slot_recorded(self) -> None:
        obj = _object([FakeMaterial("ship_ext:trim"), FakeMaterial("ship_ext:stencil_b")], PAINT_SIDECAR)
        importer = _Importer()
        with contextlib.redirect_stdout(io.StringIO()):
            importer.rebuild_object_materials(obj, None)
        obj._props["starbreaker_material_sidecar"] = DEFAULT_SIDECAR

        built = _rebuild(obj)

        self.assertEqual(built, [(DEFAULT_SIDECAR, 43, "trim", "HardSurface"), (DEFAULT_SIDECAR, 30, "stencil_b", "HardSurface")])

    def test_authored_ids_win_over_names_and_object_overrides(self) -> None:
        obj = _object(
            [
                FakeMaterial("ship_ext:trim", starbreaker_source_material_id=29),
                FakeMaterial("ship_ext:stencil_b", starbreaker_source_material_id=30),
                FakeMaterial("ship_ext:trim", starbreaker_source_material_id=29),
            ],
            PAINT_SIDECAR,
        )
        obj.material_slots[0].material = _built_material("ship_ext:trim", 43)
        obj.material_slots[2].material = _built_material("trim__host_channel", 43)

        self.assertEqual(
            [entry[1:] for entry in _rebuild(obj)],
            [(29, "stencil", "HardSurface"), (30, "stencil_b", "NoDraw"), (29, "stencil", "HardSurface")],
        )

    def test_target_name_cannot_replace_an_authored_id(self) -> None:
        target = _Sidecar(_record(43, "renamed_trim"), _record(44, "trim"), _record(45, "stencil_b"))
        obj = _object(
            [
                FakeMaterial("ship_ext:trim", starbreaker_source_material_id=43),
                FakeMaterial("ship_ext:stencil_b", starbreaker_source_material_id=30),
            ],
            PAINT_SIDECAR,
        )
        with patch.dict(SIDECARS, {PAINT_SIDECAR: target}):
            built = _rebuild(obj)

        self.assertEqual([entry[1:] for entry in built], [(43, "renamed_trim", "HardSurface"), (30, "stencil_b", "NoDraw")])

    def test_unknown_slot_in_authored_library_is_reported_and_preserved(self) -> None:
        unknown = FakeMaterial("ship_ext:trim")
        obj = _object(
            [FakeMaterial("ship_ext:trim", starbreaker_source_material_id=43), unknown],
            DEFAULT_SIDECAR,
        )
        obj.data.polygons = [FakePolygon(0, []), FakePolygon(1, []), FakePolygon(1, [])]
        importer = _Importer()
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            importer.rebuild_object_materials(obj, None)

        self.assertEqual(importer.built, [(DEFAULT_SIDECAR, 43, "trim", "HardSurface")])
        self.assertIs(obj.material_slots[1].material, unknown)
        self.assertIn(
            "unresolved material binding: ship='synthetic_ship' object='synthetic_hull' "
            "slot=1 name='ship_ext:trim' faces=2",
            output.getvalue(),
        )

    def test_versioned_library_with_no_ids_does_not_fall_back_to_names(self) -> None:
        material = FakeMaterial("ship_ext:trim")
        obj = _object([material], DEFAULT_SIDECAR)
        obj.data.library = SimpleNamespace(filepath="//ship__m1-0123456789abcdef01234567_LOD0__child.blend")
        obj.data.polygons = [FakePolygon(0, [])]
        importer = _Importer()
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            importer.rebuild_object_materials(obj, None)

        self.assertEqual(importer.built, [])
        self.assertIs(obj.material_slots[0].material, material)
        self.assertIn("slot=0 name='ship_ext:trim' faces=1", output.getvalue())

    def test_placeholder_the_source_sidecar_dropped_gets_nodraw(self) -> None:
        # WOR-2725: the Greycat UTV bonnet's decal_tint is NoDraw in its own .mtl, so the
        # exporter drops it from the sidecar and the slot has no ID. The glTF placeholder
        # rendered as a white square; the game draws nothing there.
        obj = _object([FakeMaterial("ship_ext:trim"), FakeMaterial("ship_ext_mtl_decal_tint_07")], DEFAULT_SIDECAR)

        built = _rebuild(obj)

        self.assertEqual(built, [(DEFAULT_SIDECAR, 43, "trim", "HardSurface"), (DEFAULT_SIDECAR, -1, "", "NoDraw")])
        self.assertEqual(obj.material_slots[1].material.name, "built_-1")

    def test_only_slot_the_target_sidecar_has_no_record_of_gets_nodraw(self) -> None:
        # WOR-3113: the X1 Velocity's decal meshes have one slot, named after a submaterial
        # of another variant's .mtl. The sidecar has a record at ID 1 and an unnamed one;
        # neither may land on the mesh by position.
        obj = _object([FakeMaterial("ship_ext_a_mtl_Tint_Decal_A_011")], DEFAULT_SIDECAR)

        built = _rebuild(obj)

        self.assertEqual(built, [(DEFAULT_SIDECAR, -1, "", "NoDraw")])
        self.assertEqual([slot.material.name for slot in obj.material_slots], ["built_-1"])
        self.assertEqual(len(obj.data.materials), 1)

    def test_mtl_without_submaterials_serves_every_unresolved_slot(self) -> None:
        # WOR-3113: the Nox retro thrusters draw a Scythe mesh with a .mtl that has no
        # <SubMaterials>. The engine draws every slot with it (GetSafeSubMtl).
        single = _Sidecar(_record(0, ""))
        single.raw = {"authored_material_set": {"attributes": [], "child_blocks": [], "public_params": []}}
        obj = _object(
            [FakeMaterial("other_ship_mtl_panels_a_00"), FakeMaterial("other_ship_mtl_panels_b_01")], DEFAULT_SIDECAR
        )
        with patch.dict(SIDECARS, {DEFAULT_SIDECAR: single}):
            built = _rebuild(obj)

        self.assertEqual(built, [(DEFAULT_SIDECAR, 0, "", "HardSurface")] * 2)

    def test_mesh_with_no_slot_material_is_filled_by_position(self) -> None:
        obj = _object([None, None], DEFAULT_SIDECAR)

        built = _rebuild(obj)

        self.assertIn((DEFAULT_SIDECAR, 1, "structure_alpha", "HardSurface"), built)
        self.assertNotIn("NoDraw", [entry[3] for entry in built])

    def test_placeholder_name_matches_the_sidecar_without_case(self) -> None:
        # WOR-2725: the Ironclad turret's placeholder says `Trim`, its sidecar says `trim`.
        obj = _object([FakeMaterial("ship_ext_mtl_Trim_04")], DEFAULT_SIDECAR)

        built = _rebuild(obj)

        self.assertEqual(built, [(DEFAULT_SIDECAR, 43, "trim", "HardSurface")])

    def test_built_material_with_no_id_is_left_alone(self) -> None:
        # The NoDraw fallback is for unbuilt placeholders only: a slot whose material
        # already carries its submaterial record keeps that material.
        built_material = FakeMaterial(
            "ship_ext:custom", **{PROP_SUBMATERIAL_JSON: json.dumps({"submaterial_name": "custom"})}
        )
        obj = _object([FakeMaterial("ship_ext:trim"), built_material], DEFAULT_SIDECAR)

        built = _rebuild(obj)

        self.assertEqual(built, [(DEFAULT_SIDECAR, 43, "trim", "HardSurface")])
        self.assertIs(obj.material_slots[1].material, built_material)


if __name__ == "__main__":
    unittest.main()
