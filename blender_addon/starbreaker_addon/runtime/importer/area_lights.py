"""Lamp shadows and area containment of a package (WOR-1863, found on WOR-1860).

The engine draws a lamp's shadow only when ``shadowParams.shadowCasting`` is set (``shadow_casting``;
in the Clipper cockpit 5 of 21 lamps have a shadow mask). A lamp flagged ``affects_this_area_only``
is confined to the area it sits in by the stencil test (each surface writes its area id; the lamp
lights only pixels of its own area), not by a shadow. Before WOR-1863 the add-on gave every such lamp
a shadow instead, which darkened the lit cockpit to about half of the game.

``apply_area_lights`` runs when the scene's lighting mode changes (``runtime/lighting_mode.py``), after a change of the
outfit, and after an append into a scene of the other mode or over the light limit (``runtime/package_passes.py``). In the Realistic mode
(WOR-1897) it turns every lamp's shadow on, with local blocker exclusions for authored non-shadow
lamps (WOR-2644). In both modes it first switches the
lamps' game-only terms (radius fade, clip box, specular split; ``runtime/lamp_game_terms.py``,
WOR-1994). In Game match it:

1. sorts every mesh of the package into the room (``interiors[].room_volumes[]``, any container:
   the volumes meet in world space) that holds its world bounding-box centre, an object-level
   approximation of the stencil test; a mesh in no room is outside;
2. links each ``affects_this_area_only`` lamp (Cycles light linking, receivers) to the meshes of the
   room that holds the lamp, or to the meshes outside every room for a lamp outside every room. One
   receiver collection (``SB Area <room>``, not in the scene) per placed interior and room GUID;
3. sets ``use_shadow`` from each lamp record's ``shadow_casting``. When room data is missing and
   placement cannot resolve an area-limited lamp's room, it keeps the shadow as a containment
   approximation and links the lamp to package meshes outside the known rooms;
3a. builds each matched lamp's camera-distance fade from its record (``runtime/lamp_camera_fade.py``,
   WOR-1966; report ``lamps_camera_faded``);
4. links each ``affects_this_area_only`` environment probe box (WOR-1956; built by
   ``environment_probes`` before this pass, the flag in its ``starbreaker_env_probe_source``) to the
   meshes of the room that holds the probe, by the same rule as a lamp. The engine multiplies a probe's
   weight by its clip-volume weight (``TiledLight_ProcessEnvProbe``, ``CalcClipVolumeBlendWeight``),
   0 on a pixel of another area or outside (``IsOutsidePixel``). Without it the cargo, habitation and
   engineering fills lit the Clipper's hull from inside their boxes (deep-space shadow side 1.68x the
   game). A box in an unresolved or over-limit room stays unlinked and fills its whole box.

Cycles allows 64 receiver collections and 64 light sets in a whole scene, all packages together
(``runtime/light_link_budget.py``, WOR-1892). Rooms get sets in order of their lamp count while the
scene stays within that; the lamps of a room left over are not linked and keep their shadow, as an
unresolved lamp does (report ``lamps_over_link_limit``, ``rooms_over_link_limit``). In the Realistic mode the
same limit holds for the blocker collections; the report has ``lamps_over_link_limit`` only when a lamp
got none because of other packages. A package that is over the limit alone has the report of the exporter (WOR-4057).

A ship that the user duplicates in Game match has the links of the first one (``has_links_of_another_ship``). ``ui.py`` runs this
pass on the copy (WOR-4289). The pass takes only the objects of its own ship (``own_objects``): a ship parented under another
one has its own pass and its own links.

Each run first removes the receiver and blocker collections of the last run, but not the blocker collections of the
paint table: a paint change in the Realistic mode takes those and does not run this pass (``paint_lamps.py``, WOR-3916).
The package root holds the report (``starbreaker_area_light_report``).

Not modelled: a mesh that spans two rooms is lit by the lamps of its centre's room only (as an object
registered in one area), and portals between areas are not read. A receiver collection holds its meshes
as a second collection user.
"""

from __future__ import annotations

import json
from collections import Counter
from typing import Any

import bpy
import numpy as np
import mathutils

from .. import area_light_records as alr
from .. import light_link_budget as budget
from .. import room_containment as rooms
from ..lamp_camera_fade import apply_camera_fade
from ..lamp_game_terms import apply_lamp_game_terms
from ..lighting_mode import is_game_match, lighting_mode
from ..paint_lamps import table_collections
from .lamp_blockers import link_local_blockers
from ..container_scope import interior_anchor, own_objects
from ..constants import (
    PROP_AREA_EMPTY_RECEIVER,
    PROP_AREA_LIGHT_REPORT,
    PROP_AREA_LIGHT_ROOM,
    PROP_AREA_RECEIVERS,
    PROP_ENV_PROBE_ID,
    PROP_ENV_PROBE_SOURCE,
    PROP_SOURCE_NODE_NAME,
    SCENE_AXIS_CONVERSION,
)

AREA_COLLECTION_PREFIX = "SB Area "
OUTSIDE = "outside"
UNRESOLVED = "unresolved"


def remove_area_lights(package_root: Any, keep: Any = frozenset()) -> None:
    """Remove the last run's receiver and blocker collections and clear receiver marks. The lamps leave the
    collections in ``keep``, which stay in the file."""
    for obj in own_objects(package_root):
        if keep and obj.type == "LIGHT" and obj.light_linking.blocker_collection in keep:
            obj.light_linking.blocker_collection = None
        if PROP_AREA_LIGHT_ROOM in obj:
            obj.light_linking.receiver_collection = None
            del obj[PROP_AREA_LIGHT_ROOM]
    # Prototype scenes recorded the package name. An object reference also survives renames.
    owners = (package_root, package_root.name)
    owned_collections = [c for c in bpy.data.collections if c.get(PROP_AREA_RECEIVERS) in owners and c not in keep]
    for collection in owned_collections:
        empty_receiver = collection.get(PROP_AREA_EMPTY_RECEIVER)
        if empty_receiver is not None:
            bpy.data.objects.remove(empty_receiver, do_unlink=True)
        bpy.data.collections.remove(collection)


def has_links_of_another_ship(package_root: Any) -> bool:
    """True for a ship that the user duplicated in Game match: its lamps and probe boxes light the rooms of the first one."""
    linked = (obj.light_linking.receiver_collection for obj in own_objects(package_root) if PROP_AREA_LIGHT_ROOM in obj)
    owners = {collection.get(PROP_AREA_RECEIVERS) for collection in linked if collection is not None}
    return bool(owners - {None, package_root, package_root.name})


def _probe_affects_this_area_only(box: Any) -> bool:
    return bool(json.loads(box.get(PROP_ENV_PROBE_SOURCE) or "{}").get("affects_this_area_only"))


def _world_centre(obj: Any) -> tuple[float, float, float]:
    corners = [obj.matrix_world @ mathutils.Vector(corner) for corner in obj.bound_box]
    return tuple(0.5 * (min(c[k] for c in corners) + max(c[k] for c in corners)) for k in range(3))


class AreaLightsMixin:
    """Lamp shadows from ``shadow_casting``; ``affects_this_area_only`` lamps linked to their room."""

    def apply_area_lights(self) -> dict[str, Any]:
        package_root = self.package_root
        objects = own_objects(package_root)
        remove_area_lights(package_root, keep=table_collections(objects))
        game_match = is_game_match(self.context)
        lamps = [obj for obj in objects if obj.type == "LIGHT"]
        game_terms = apply_lamp_game_terms(lamps, game_match)
        view_layer = getattr(self.context, "view_layer", None)
        if view_layer is not None:
            view_layer.update()  # fresh matrix_world
        scene = self.package.scene
        anchors = {index: interior_anchor(objects, index, interior) for index, interior in enumerate(scene.interiors)}
        records = alr.light_records_by_owner(scene)
        matched_lamps = []
        for lamp in lamps:
            owner = self._lamp_owner(lamp, anchors)
            name = alr.source_name(lamp.get(PROP_SOURCE_NODE_NAME), lamp.name)
            record = alr.lamp_record(records, owner, name)
            if record is not None:
                # A root-entity lamp may be parented to a roomless interior anchor.
                record_owner = owner if name in records[owner] else alr.ENTITIES
                matched_lamps.append((lamp, record_owner, record))
        if not game_match:
            return self._realistic_lamps(package_root, lamps, matched_lamps, anchors, game_terms)

        room_names = {}
        frames: dict[int, tuple[np.ndarray, list[dict[str, Any]], list[str]]] = {}
        has_unplaced_rooms = False
        for index, interior in enumerate(scene.interiors):
            volumes = interior.raw.get("room_volumes") or []
            if not volumes:
                continue
            if anchors[index] is None:
                has_unplaced_rooms = True
                continue
            to_local = np.array((anchors[index].matrix_world @ SCENE_AXIS_CONVERSION).inverted())
            keys = []
            for volume in volumes:
                guid = volume["room"]
                key = f"{index}/{guid}"
                name = volume.get("room_name") or guid
                room_names[key] = f"{interior.name}/{name}"
                keys.append(key)
            frames[index] = (to_local, volumes, keys)

        def room_of(points: np.ndarray) -> list[str]:
            keys = [OUTSIDE] * len(points)
            for to_local, volumes, segment_keys in frames.values():
                local = points @ to_local[:3, :3].T + to_local[:3, 3]
                hit = rooms.room_index_of_points(volumes, local)
                for row, found in enumerate(hit):
                    if found >= 0 and keys[row] == OUTSIDE:
                        keys[row] = segment_keys[found]
            return keys

        area_lamps = [(lamp, owner) for lamp, owner, record in matched_lamps if record.get("affects_this_area_only")]
        area_probes = [(box, self._lamp_owner(box, anchors)) for box in objects
                       if box.get(PROP_ENV_PROBE_ID) and _probe_affects_this_area_only(box)]
        area_lamps += area_probes  # an area-only probe is confined like an area-only lamp
        lamp_points = np.array([tuple(lamp.matrix_world.translation) for lamp, _ in area_lamps],
                               dtype=np.float64).reshape(-1, 3)
        lamp_rooms = {}
        for (lamp, owner), key in zip(area_lamps, room_of(lamp_points)):
            room_data_missing = not frames or has_unplaced_rooms or (owner is not None and owner not in frames)
            lamp_rooms[lamp] = UNRESOLVED if key == OUTSIDE and room_data_missing else key

        meshes = [obj for obj in objects if obj.type == "MESH" and not obj.get(PROP_ENV_PROBE_ID)]
        mesh_rooms = room_of(np.array([_world_centre(obj) for obj in meshes], dtype=np.float64).reshape(-1, 3))
        receivers: dict[str, Any] = {}
        receiver_counts: dict[str, int] = {}
        lamps_per_room = Counter(lamp_rooms.values())
        members = {key: [obj for obj, room in zip(meshes, mesh_rooms) if room == (OUTSIDE if key == UNRESOLVED else key)]
                   for key in lamps_per_room}
        # The Empty of an empty room counts as an object of its set.
        planned = [(key, members[key] or [("empty receiver", key)])
                   for key in sorted(lamps_per_room, key=lambda key: (-lamps_per_room[key], key))]
        memberships, in_use = budget.scene_links(self.context.scene.objects, "receiver_collection") if planned else ({}, ())
        granted = set(budget.grant_receivers(memberships, len(in_use), planned))
        over_limit = sorted(key for key in lamps_per_room if key not in granted)
        for key in sorted(granted):
            collection = bpy.data.collections.new(f"{AREA_COLLECTION_PREFIX}{room_names.get(key, key)}")
            collection[PROP_AREA_RECEIVERS] = package_root
            for obj in members[key]:
                collection.objects.link(obj)
            receiver_counts[key] = len(collection.objects)
            if not collection.objects:
                # Cycles treats a collection with no include members as unrestricted.
                # An Empty in the receiver set admits no geometry.
                empty_receiver = bpy.data.objects.new("SB Empty Area Receiver", None)
                collection.objects.link(empty_receiver)
                collection[PROP_AREA_EMPTY_RECEIVER] = empty_receiver
            receivers[key] = collection
        for lamp, key in lamp_rooms.items():
            if key in receivers:
                lamp.light_linking.receiver_collection = receivers[key]
                lamp[PROP_AREA_LIGHT_ROOM] = key
        camera_faded = sum(apply_camera_fade(lamp, record) for lamp, _, record in matched_lamps)
        shadow_on = shadow_off = 0
        for lamp, _, record in matched_lamps:
            # A lamp with no receiver set lights every surface; its shadow is the only containment left.
            room = lamp_rooms.get(lamp)
            uncontained = room is not None and (room == UNRESOLVED or room not in receivers)
            shadow = True if uncontained else record.get("shadow_casting")
            if shadow is not None:
                lamp.data.use_shadow = bool(shadow)
                shadow_on += bool(shadow)
                shadow_off += not shadow
        report = {
            "lighting_mode": lighting_mode(self.context),
            "shadow_on": shadow_on,
            "shadow_off": shadow_off,
            "rooms": len(room_names),
            "meshes": len(meshes),
            "meshes_outside": mesh_rooms.count(OUTSIDE) if frames and not has_unplaced_rooms else None,
            "lamps_linked": len(area_lamps) - len(area_probes) - sum(
                lamp_rooms[lamp] in over_limit for lamp, _ in area_lamps if lamp.type == "LIGHT"),
            "probes_linked": sum(lamp_rooms[box] in receivers for box, _ in area_probes),
            "lamps_per_room": dict(lamps_per_room),
            "receivers_per_room": receiver_counts,
            "lamps_over_link_limit": sum(lamp_rooms[lamp] in over_limit for lamp, _ in area_lamps if lamp.type == "LIGHT"),
            "rooms_over_link_limit": over_limit,
            "lamps_camera_faded": camera_faded,
            **game_terms,
        }
        package_root[PROP_AREA_LIGHT_REPORT] = json.dumps(report, sort_keys=True)
        print(f"StarBreaker area lights: {report['lamps_linked']} lamps linked to {len(receivers)} receiver sets, "
              f"shadows on {shadow_on} / off {shadow_off}")
        if over_limit:
            print(f"StarBreaker area lights: Cycles light linking limit reached; {report['lamps_over_link_limit']} "
                  f"lamps of {len(over_limit)} rooms keep their shadow and light every surface")
        return report

    def _realistic_lamps(self, package_root, lamps, matched_lamps, anchors, game_terms):
        """Keep whole-scene lighting and shadows, with exceptions for buried lamp origins."""
        for lamp in lamps:
            lamp.data.use_shadow = True
        non_shadow_lamps = [(lamp, owner, record) for lamp, owner, record in matched_lamps
                            if record.get("shadow_casting") is False]
        linked, over_limit = link_local_blockers(self.context, package_root, self.package.scene, anchors, non_shadow_lamps)
        report = {"lighting_mode": lighting_mode(self.context), "shadow_on": len(lamps), "shadow_off": 0,
                  "lamps_linked": 0, "lamps_with_shadow_exclusions": linked, **game_terms}
        if over_limit:
            report["lamps_over_link_limit"] = over_limit
            print(f"StarBreaker area lights: Cycles light linking limit reached; {over_limit} lamps have no "
                  "shadow exclusion because of other packages")
        package_root[PROP_AREA_LIGHT_REPORT] = json.dumps(report, sort_keys=True)
        print(f"StarBreaker area lights: realistic lighting, {len(lamps)} lamps cast shadows, "
              f"{linked} with local exclusions")
        return report

    @staticmethod
    def _lamp_owner(lamp: Any, anchors: dict[int, Any]) -> int | None:
        """Find the nearest interior anchor in the lamp's parent chain."""
        parent = lamp.parent
        while parent is not None:
            owner = next((index for index, anchor in anchors.items() if anchor is not None and anchor == parent), None)
            if owner is not None:
                return owner
            parent = parent.parent
        return None
