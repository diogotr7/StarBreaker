"""Lamp shadows and area containment for :class:`PackageImporter` (WOR-1863, found on WOR-1860).

The engine draws a lamp's shadow only when ``shadowParams.shadowCasting`` is set (``shadow_casting``;
in the Clipper cockpit 5 of 21 lamps have a shadow mask). A lamp flagged ``affects_this_area_only``
is confined to the area it sits in by the stencil test (each surface writes its area id; the lamp
lights only pixels of its own area), not by a shadow. Before WOR-1863 the add-on gave every such lamp
a shadow instead, which darkened the lit cockpit to about half of the game.

``apply_area_lights`` runs at the end of an import and of each material refresh (``package_ops``):

1. sets ``use_shadow`` of each lamp from its record's ``shadow_casting`` (``scene.blend`` lamps are
   written with a shadow; ``create_light`` already sets it);
2. sorts every mesh of the package into the room (``interiors[].room_volumes[]``, any container:
   the volumes meet in world space) that holds its world bounding-box centre, an object-level
   approximation of the stencil test; a mesh in no room is outside;
3. links each ``affects_this_area_only`` lamp (Cycles light linking, receivers) to the meshes of the
   room that holds the lamp, or to the meshes outside every room for a lamp outside every room. One
   receiver collection (``SB Area <room>``, not in the scene) per room in use.

Each run first unlinks the lamps and removes the receiver collections of the last run. A package
without room volumes links nothing (every point is outside). The package root holds the report
(``starbreaker_area_light_report``).

Not modelled: a mesh that spans two rooms is lit by the lamps of its centre's room only (as an object
registered in one area), and portals between areas are not read. A receiver collection holds its meshes
as a second collection user; ``projected_decal_meshes.decal_object`` skips it when it picks a collection.
"""

from __future__ import annotations

import json
from typing import Any

import bpy
import numpy as np
import mathutils

from .. import area_light_records as alr
from .. import room_containment as rooms
from ..constants import (
    PROP_AREA_EMPTY_RECEIVER,
    PROP_AREA_LIGHT_REPORT,
    PROP_AREA_LIGHT_ROOM,
    PROP_AREA_RECEIVERS,
    PROP_ENV_PROBE_ID,
    PROP_SOURCE_NODE_NAME,
    SCENE_AXIS_CONVERSION,
)

AREA_COLLECTION_PREFIX = "SB Area "
OUTSIDE = ""


def remove_area_lights(package_root: Any) -> None:
    """Unlink the lamps the last run linked and remove its receiver collections."""
    for obj in package_root.children_recursive:
        if obj.type == "LIGHT" and PROP_AREA_LIGHT_ROOM in obj:
            obj.light_linking.receiver_collection = None
            del obj[PROP_AREA_LIGHT_ROOM]
    # Prototype scenes recorded the package name. An object reference also survives renames.
    owners = (package_root, package_root.name)
    owned_collections = [c for c in bpy.data.collections if c.get(PROP_AREA_RECEIVERS) in owners]
    for collection in owned_collections:
        empty_receiver = collection.get(PROP_AREA_EMPTY_RECEIVER)
        if empty_receiver is not None:
            bpy.data.objects.remove(empty_receiver, do_unlink=True)
        bpy.data.collections.remove(collection)


def _world_centre(obj: Any) -> tuple[float, float, float]:
    corners = [obj.matrix_world @ mathutils.Vector(corner) for corner in obj.bound_box]
    return tuple(0.5 * (min(c[k] for c in corners) + max(c[k] for c in corners)) for k in range(3))


class AreaLightsMixin:
    """Lamp shadows from ``shadow_casting``; ``affects_this_area_only`` lamps linked to their room."""

    def apply_area_lights(self, package_root: Any = None) -> dict[str, Any]:
        package_root = package_root or self.package_root
        if package_root is None:
            return {}
        remove_area_lights(package_root)
        view_layer = getattr(self.context, "view_layer", None)
        if view_layer is not None:
            view_layer.update()  # fresh matrix_world
        scene = self.package.scene
        objects = [package_root, *package_root.children_recursive]
        anchors = {index: self._interior_anchor(objects, index, interior) for index, interior in enumerate(scene.interiors)}
        records = alr.light_records_by_owner(scene)
        lamps = [obj for obj in objects if obj.type == "LIGHT"]
        shadows = self._apply_record_shadows(lamps, records, anchors)

        segments: list[tuple[str, dict[str, Any]]] = []  # (room key, segment) in container order
        frames: list[tuple[np.ndarray, list[int]]] = []  # world -> container-local, segment indices
        for index, interior in enumerate(scene.interiors):
            volumes = interior.raw.get("room_volumes") or []
            if not volumes or anchors.get(index) is None:
                continue
            to_local = np.array((anchors[index].matrix_world @ SCENE_AXIS_CONVERSION).inverted())
            first = len(segments)
            segments.extend((f"{interior.name}/{volume.get('room_name') or volume.get('room')}", volume) for volume in volumes)
            frames.append((to_local, list(range(first, len(segments)))))
        report: dict[str, Any] = {"shadow_on": shadows[0], "shadow_off": shadows[1], "rooms": len({k for k, _ in segments})}
        if not segments:
            package_root[PROP_AREA_LIGHT_REPORT] = json.dumps(report, sort_keys=True)
            return report

        def room_of(points: np.ndarray) -> list[str]:
            keys = [OUTSIDE] * len(points)
            for to_local, indices in frames:
                local = points @ to_local[:3, :3].T + to_local[:3, 3]
                hit = rooms.room_index_of_points([segments[i][1] for i in indices], local)
                for row, found in enumerate(hit):
                    if found >= 0 and keys[row] == OUTSIDE:
                        keys[row] = segments[indices[found]][0]
            return keys

        meshes = [obj for obj in objects if obj.type == "MESH" and not obj.get(PROP_ENV_PROBE_ID)]
        mesh_rooms = room_of(np.array([_world_centre(obj) for obj in meshes], dtype=np.float64).reshape(-1, 3))
        area_lamps = [lamp for lamp in lamps if (self._lamp_record(lamp, records, anchors) or {}).get("affects_this_area_only")]
        lamp_rooms = room_of(np.array([tuple(lamp.matrix_world.translation) for lamp in area_lamps],
                                      dtype=np.float64).reshape(-1, 3))
        receivers: dict[str, Any] = {}
        receiver_counts: dict[str, int] = {}
        for key in sorted(set(lamp_rooms)):
            collection = bpy.data.collections.new(f"{AREA_COLLECTION_PREFIX}{key or 'outside'}")
            collection[PROP_AREA_RECEIVERS] = package_root
            for obj, room in zip(meshes, mesh_rooms):
                if room == key:
                    collection.objects.link(obj)
            receiver_counts[key or "outside"] = len(collection.objects)
            if not collection.objects:
                # Cycles treats a collection with no include members as unrestricted.
                # An Empty in the receiver set admits no geometry.
                empty_receiver = bpy.data.objects.new("SB Empty Area Receiver", None)
                collection.objects.link(empty_receiver)
                collection[PROP_AREA_EMPTY_RECEIVER] = empty_receiver
            receivers[key] = collection
        for lamp, key in zip(area_lamps, lamp_rooms):
            lamp.light_linking.receiver_collection = receivers[key]
            lamp[PROP_AREA_LIGHT_ROOM] = key
        report.update({
            "meshes": len(meshes),
            "meshes_outside": mesh_rooms.count(OUTSIDE),
            "lamps_linked": len(area_lamps),
            "lamps_per_room": {key or "outside": lamp_rooms.count(key) for key in receivers},
            "receivers_per_room": receiver_counts,
        })
        package_root[PROP_AREA_LIGHT_REPORT] = json.dumps(report, sort_keys=True)
        print(f"StarBreaker area lights: {len(area_lamps)} lamps linked to {len(receivers)} receiver sets, "
              f"shadows on {shadows[0]} / off {shadows[1]}")
        return report

    @staticmethod
    def _lamp_record(lamp: Any, records: dict, anchors: dict[int, Any]) -> dict[str, Any] | None:
        """The record of a lamp: the interior whose anchor holds it, else the entities."""
        owner = None
        parent = lamp.parent
        while parent is not None and owner is None:
            owner = next((index for index, anchor in anchors.items() if anchor is not None and anchor == parent), None)
            parent = parent.parent
        return alr.lamp_record(records, owner, alr.source_name(lamp.get(PROP_SOURCE_NODE_NAME), lamp.name))

    def _apply_record_shadows(self, lamps: list[Any], records: dict, anchors: dict[int, Any]) -> tuple[int, int]:
        on = off = 0
        for lamp in lamps:
            shadow = (self._lamp_record(lamp, records, anchors) or {}).get("shadow_casting")
            if shadow is None:
                continue
            lamp.data.use_shadow = bool(shadow)
            on, off = on + bool(shadow), off + (not shadow)
        return on, off
