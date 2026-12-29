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


def _throws_shadow(obj):
    return obj.type == "MESH" and obj.visible_shadow and not obj.hide_render


def _shadow_meshes(context, depsgraph):
    """The meshes that `Scene.ray_cast` can meet and that throw a shadow, in its order, each with the box around it in the world."""
    meshes = []
    for obj in context.view_layer.objects:
        if not (_throws_shadow(obj) and obj.visible_get()):
            continue
        evaluated = obj.evaluated_get(depsgraph)
        corners = [evaluated.matrix_world @ mathutils.Vector(corner) for corner in evaluated.bound_box]
        meshes.append((evaluated, [min(axis) for axis in zip(*corners)], [max(axis) for axis in zip(*corners)]))
    return meshes


def _near(meshes, origin):
    reach = 2 * C.LAMP_ORIGIN_SHADOW_TOLERANCE_M  # with room for the rounding of the boxes
    return [evaluated for evaluated, low, high in meshes
            if all(least - reach <= at <= most + reach for least, at, most in zip(low, origin, high))]


def _first_on_ray(meshes, origin, direction):
    """The first of the evaluated `meshes` that the ray meets inside the lamp-origin tolerance, or None."""
    nearest, first = C.LAMP_ORIGIN_SHADOW_TOLERANCE_M, None
    for obj in meshes:
        inverse = obj.matrix_world.inverted_safe()
        along = inverse.to_3x3() @ direction
        # `Object.ray_cast` takes the ray and its length in the space of the object.
        hit, location, _, _ = obj.ray_cast(inverse @ origin, along, distance=nearest * along.length)
        if hit and (distance := (obj.matrix_world @ location - origin).length) < nearest:
            nearest, first = distance, obj
    return first


def link_local_blockers(context, package_root, scene, anchors, lamps):
    """Exclude the GeomLink brush and mesh hits strictly inside the lamp-origin tolerance.
    A ray goes through what throws no shadow, such as a decal mesh, to the first mesh that throws one.
    The number of lamps with an exclusion, and of those that got none only because other packages use the light sets
    of the scene. A lamp that gets none with its package alone in the scene does not count: another run of the pass cannot help it."""
    if not lamps:
        return 0, 0
    depsgraph = context.evaluated_depsgraph_get()
    # Probe toward the faces, edges and corners of a cube centered on the origin.
    directions = [mathutils.Vector(axis).normalized() for axis in product((-1, 0, 1), repeat=3) if any(axis)]
    planned = {}
    shadow_meshes = None
    for lamp, owner, record in lamps:
        if lamp.light_linking.blocker_collection is not None:
            continue  # preserve a user-authored blocker collection
        blockers = _geom_link_meshes(scene, anchors, record.get("source_container_index", owner),
                                    record.get("geom_link_brush_key"))
        world = lamp.matrix_world
        origin = world.translation
        forward = (world.to_quaternion() @ mathutils.Vector((0, 0, -1))).normalized()
        near = None
        for direction in (*directions, forward):
            hit, location, _, _, obj, _ = context.scene.ray_cast(
                depsgraph, origin, direction, distance=C.LAMP_ORIGIN_SHADOW_TOLERANCE_M)
            if not hit or (location - origin).length >= C.LAMP_ORIGIN_SHADOW_TOLERANCE_M:
                continue
            if not _throws_shadow(obj):
                # `Scene.ray_cast` stops here. A second one from this place would miss a mesh at the same place.
                if shadow_meshes is None:
                    shadow_meshes = _shadow_meshes(context, depsgraph)
                if near is None:
                    near = _near(shadow_meshes, origin)
                obj = _first_on_ray(near, origin, direction)
            if obj is not None:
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
