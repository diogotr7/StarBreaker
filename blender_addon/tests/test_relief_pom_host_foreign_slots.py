"""Which of its added slots the pass over other objects can use again. bpy-free."""

from __future__ import annotations

import unittest
from types import SimpleNamespace

import test_decal_offset  # noqa: F401  (sets up the stub modules)
from starbreaker_addon.runtime.constants import PROP_DECAL_FOREIGN_HOST_SLOTS
from starbreaker_addon.runtime.importer import relief_pom_host_foreign as foreign
from starbreaker_addon.runtime.importer.relief_pom_host_binding import PROP_DECAL_VARIANT_MODE, RELIEF_POM_CLEAR_MODE

DECAL, STAYS, STALE, WANTED = {}, {}, {}, {}  # materials: only ``is`` and the custom properties count
CLEAR = {PROP_DECAL_VARIANT_MODE: RELIEF_POM_CLEAR_MODE}


class Mesh(dict):
    """The custom properties of a mesh, and the slot of each face."""

    def __init__(self, faces, added):
        super().__init__({PROP_DECAL_FOREIGN_HOST_SLOTS: added})
        self.polygons = [SimpleNamespace(index=index, material_index=slot) for index, slot in enumerate(faces)]


def free(slots, faces, wanted):
    """The first slot is that of the decal; the pass or the exporter added the others."""
    mesh = Mesh(faces, list(range(1, len(slots))))
    obj = SimpleNamespace(data=mesh, material_slots=[SimpleNamespace(material=material) for material in slots])
    return foreign._free_added_slots(obj, mesh, wanted)


class FreeAddedSlotsTests(unittest.TestCase):
    def test_a_slot_with_a_face_that_stays_is_not_free(self) -> None:
        # WOR-4186: the paint of the Golem adds a slot for a host of the object itself.
        self.assertEqual(free([DECAL, STAYS], [0, 1], {0: WANTED}), [])

    def test_a_slot_that_all_faces_leave_is_free(self) -> None:
        self.assertEqual(free([DECAL, STALE], [1, 1], {0: WANTED, 1: WANTED}), [1])
        self.assertEqual(free([DECAL, STALE], [0, 0], {0: WANTED}), [1])

    def test_a_slot_with_a_wanted_clone_and_a_clear_slot_with_faces_are_not_free(self) -> None:
        self.assertEqual(free([DECAL, WANTED, CLEAR], [1, 2], {0: WANTED, 1: WANTED}), [])


if __name__ == "__main__":
    unittest.main()
