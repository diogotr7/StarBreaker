"""Build the Realistic-mode shadow exclusions for authored non-shadow lamps."""

from itertools import product
from math import isclose

import bpy
import mathutils

from .. import constants as C
from ..container_scope import own_objects
from ..light_link_budget import grant_receivers, scene_links


def _geom_link_meshes(scene, anchors, container, brush_key):
    if brush_key is None or (anchor := anchors.get(container)) is None:
        return set()

    placement = next((p for p in scene.interiors[container].placements if p.raw.get("brush_key") == brush_key), None)
    if placement is None or placement.mesh_asset is None:
        return set()
    # `scene.json` stores the columns as rows, in the axes of the game.
    transform = C.SCENE_AXIS_CONVERSION @ mathutils.Matrix(placement.transform).transposed() @ C.SCENE_AXIS_CONVERSION.inverted()
    meshes = set()
    # The manifest holds the brush key. Existing scene.blend files identify the
    # placed instance by its asset and container-local transform.
    for child in anchor.children:
        if child.get(C.PROP_MESH_ASSET) != placement.mesh_asset:
            continue
        if all(isclose(actual, source, abs_tol=C.BRUSH_TRANSFORM_ROUNDTRIP_TOLERANCE)
               for local_row, source_row in zip(child.matrix_local, transform)
               for actual, source in zip(local_row, source_row)):
            meshes.update(obj for obj in (child, *child.children_recursive) if obj.type == "MESH")
    return meshes


def link_local_blockers(context, package_root, scene, anchors, lamps):
    """Exclude the GeomLink brush and mesh hits strictly inside the lamp-origin tolerance.
    The number of lamps with an exclusion, and of those that got none only because other packages use the light sets
    of the scene. A lamp that gets none with its package alone in the scene does not count: another run of the pass cannot help it."""
    if not lamps:
        return 0, 0
    depsgraph = context.evaluated_depsgraph_get()
    # Probe toward the faces, edges and corners of a cube centered on the origin.
    directions = [mathutils.Vector(axis).normalized() for axis in product((-1, 0, 1), repeat=3) if any(axis)]
    planned = {}
    for lamp, owner, record in lamps:
        if lamp.light_linking.blocker_collection is not None:
            continue  # preserve a user-authored blocker collection
        blockers = _geom_link_meshes(scene, anchors, record.get("source_container_index", owner),
                                    record.get("geom_link_brush_key"))
        world = lamp.matrix_world
        origin = world.translation
        forward = (world.to_quaternion() @ mathutils.Vector((0, 0, -1))).normalized()
        for direction in (*directions, forward):
            hit, location, _, _, obj, _ = context.scene.ray_cast(
                depsgraph, origin, direction, distance=C.LAMP_ORIGIN_SHADOW_TOLERANCE_M)
            if hit and (location - origin).length < C.LAMP_ORIGIN_SHADOW_TOLERANCE_M:
                if obj.type == "MESH" and obj.visible_shadow and not obj.hide_render:
                    blockers.add(obj.original)
        if blockers:
            planned.setdefault(frozenset(blockers), []).append(lamp)
    if not planned:
        return 0, 0

    memberships, collections = scene_links(context.scene.objects, "blocker_collection")
    # Cycles applies its collection and set limits independently to shadow links.
    granted = grant_receivers(memberships, len(collections), ((blockers, blockers) for blockers in planned))
    package = set(own_objects(package_root))
    memberships, collections = scene_links([obj for obj in context.scene.objects if obj in package], "blocker_collection")
    granted_alone = grant_receivers(memberships, len(collections), ((blockers, blockers) for blockers in planned))
    for blockers in granted:
        lamps_for_set = planned[blockers]
        collection = bpy.data.collections.new(f"SB Shadow Exclusions {lamps_for_set[0].name}")
        collection[C.PROP_AREA_RECEIVERS] = package_root
        for obj in sorted(blockers, key=lambda obj: obj.name):
            collection.objects.link(obj)
        for entry in collection.collection_objects:
            entry.light_linking.link_state = "EXCLUDE"
        for lamp in lamps_for_set:
            lamp.light_linking.blocker_collection = collection
    linked = sum(len(planned[blockers]) for blockers in granted)
    return linked, sum(len(planned[blockers]) for blockers in set(granted_alone).difference(granted))
