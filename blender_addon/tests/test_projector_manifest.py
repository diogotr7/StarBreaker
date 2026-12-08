"""``interiors[].projectors[]`` of scene.json -> ``ProjectorRecord`` (WOR-1065).

All values are synthetic. The shape follows ``docs/decomposed-export-contract.md``
("Preserved authored projectors") plus the WOR-1065 fields ``projection_box``,
``material_sidecar`` and ``refusals``.
"""

from __future__ import annotations

import sys
import unittest
from pathlib import Path

ADDON_ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ADDON_ROOT))

from starbreaker_addon.manifest import InteriorContainerRecord, ProjectionBox, ProjectorRecord  # noqa: E402

IDENTITY_ROWS = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]]


def _authored(offset: int = 136) -> dict:
    return {
        "authoring_bounds": [[-1.0, -1.0, -1.0], [1.0, 1.0, 1.0]],
        "material_index": 2,
        "material_path": "materials/synthetic/decal_x",
        "position": [1.5, -2.5, 0.25],
        "record_offset": offset,
        "rotation_xyzw": [0.0, 0.0, 0.5, 0.8660254037844386],
        "source_size": 0.75,
        "unknown_header": [0] * 12,
        "unknown_tail": [0] * 6,
    }


def _projector(**extra: object) -> dict:
    value = {
        "authored": _authored(),
        "refusals": ["projector_unknown_fields"],
        "source_chunk_id": 7,
        "source_soc": "synthetic_room.soc",
        "source_to_container_transform": [[0.0, 1.0, 0.0, 0.0], [-1.0, 0.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [2.0, 3.0, 4.0, 1.0]],
    }
    value.update(extra)
    return value


class ProjectorManifestTests(unittest.TestCase):
    def test_current_projector_fields_parse(self) -> None:
        record = ProjectorRecord.from_value(_projector(
            projection_box={"half_extent": 0.75, "evidence": "direct"},
            material_sidecar="Data/Materials/synthetic/decal_x_TEX0.materials.json",
            refusals=["projector_unknown_fields", "projector_draw_order_unproved"],
        ))
        self.assertEqual(record.source_soc, "synthetic_room.soc")
        self.assertEqual(record.source_chunk_id, 7)
        self.assertEqual(record.record_offset, 136)
        self.assertEqual(record.position, (1.5, -2.5, 0.25))
        self.assertEqual(record.rotation_xyzw, (0.0, 0.0, 0.5, 0.8660254037844386))
        self.assertEqual(record.source_size, 0.75)
        self.assertEqual(record.material_path, "materials/synthetic/decal_x")
        self.assertEqual(record.source_to_container_transform[3], (2.0, 3.0, 4.0, 1.0))
        self.assertEqual(record.projection_box, ProjectionBox(half_extent=0.75, evidence="direct"))
        self.assertEqual(record.material_sidecar, "Data/Materials/synthetic/decal_x_TEX0.materials.json")
        self.assertEqual(record.refusals, ("projector_unknown_fields", "projector_draw_order_unproved"))

    def test_null_box_and_sidecar_stay_none(self) -> None:
        record = ProjectorRecord.from_value(_projector(projection_box=None, material_sidecar=None))
        self.assertIsNone(record.projection_box)
        self.assertIsNone(record.material_sidecar)

    def test_wor_1064_scene_without_new_fields_still_parses(self) -> None:
        record = ProjectorRecord.from_value(_projector())
        self.assertIsNone(record.projection_box)
        self.assertIsNone(record.material_sidecar)
        self.assertEqual(record.refusals, ("projector_unknown_fields",))

    def test_missing_transform_is_none_not_a_zero_matrix(self) -> None:
        value = _projector()
        del value["source_to_container_transform"]
        self.assertIsNone(ProjectorRecord.from_value(value).source_to_container_transform)

    def test_interior_keeps_projector_order(self) -> None:
        interior = InteriorContainerRecord.from_value({
            "name": "synthetic_room",
            "container_transform": IDENTITY_ROWS,
            "projectors": [_projector(authored=_authored(offset)) for offset in (408, 136, 272)],
        })
        self.assertEqual([p.record_offset for p in interior.projectors], [408, 136, 272])

    def test_interior_without_projectors_has_an_empty_list(self) -> None:
        interior = InteriorContainerRecord.from_value({"name": "old", "container_transform": IDENTITY_ROWS})
        self.assertEqual(interior.projectors, [])


if __name__ == "__main__":
    unittest.main()
