"""Authored projected decals for :class:`PackageImporter` (WOR-1065).

``apply_projected_decals`` runs at the end of an import and of each material
refresh (``package_ops``). For each ``interiors[].projectors[]`` record it:

1. creates or updates an Empty (display ``CUBE``: it shows the projection box)
   under the interior's container anchor. Its local matrix is the projector's
   frame (``projected_decal_utils.projector_container_matrix``) placed exactly as a
   mesh placement and its template mesh (``_scene_matrix_to_blender(...) @
   SCENE_AXIS_CONVERSION``), so the Empty's local unit cube is the projector box.
   The Empty records its source, the refusals, the assumptions and the receivers.
2. when the scene setting ``starbreaker_projected_decals`` is on (the default), finds the receiver
   objects (world AABB against the box, separating axes) and composes the projector
   into each translated material of theirs: ``SB Projected Decal`` goes between the
   existing links and the Albedo, Normal, Smoothness and Reflectance inputs of
   ``SB To Principled <type>``, in scene.json order. Each inserted node is tagged
   with its projector; a material whose chain is already the wanted one is left
   alone, so a second run adds nothing. A hand-port receiver is not changed (noted
   on the Empty). A material composes at most ``PROJECTOR_COMPOSE_LIMIT`` projectors (a
   longer chain overflows the Cycles shader stack and renders black, WOR-1623); the others
   get the receiver note ``projector_receiver_compose_limit``. Off: the composition is
   removed from the package's materials.

The composition is only in the receiver material: no plane, no offset. It rests on the
owner's compatibility rule (WOR-1078 Option A): each composed decal names its assumptions
(``projected_decal_utils.projector_assumptions``), and the package root holds the run's
counts (``starbreaker_projector_report``) apart from the translated routes.
"""

from __future__ import annotations

import json
import re
import zlib
from pathlib import Path
from typing import Any

import bpy

from .. import projected_decal_utils as pdu
from ..constants import (
    PROP_INTERIOR_INDEX,
    PROP_PROJECTOR_ASSUMPTIONS,
    PROP_PROJECTOR_ID,
    PROP_PROJECTOR_RECEIVER_NOTES,
    PROP_PROJECTOR_RECEIVERS,
    PROP_PROJECTOR_REFUSALS,
    PROP_PROJECTOR_REPORT,
    PROP_PROJECTOR_SOURCE,
    PROP_PROJECTOR_SOURCE_REFUSALS,
    PROJECTOR_COMPOSE_LIMIT,
    SCENE_AXIS_CONVERSION,
    SCENE_PROJECTED_DECALS_DEFAULT,
    SCENE_PROJECTED_DECALS_PROP,
)
from .projected_decal_nodes import ensure_projected_decal_group, ensure_projected_decal_layer_group
from .to_principled import TO_PRINCIPLED_PREFIX, to_principled_name
from .utils import _scene_matrix_to_blender

#: On an inserted node: the projector it belongs to, and its role.
PROP_NODE_PROJECTOR = "starbreaker_projector"
PROP_NODE_ROLE = "starbreaker_projector_role"
ROLE_COMPOSE = "compose"
#: Receiver note of a projector past ``PROJECTOR_COMPOSE_LIMIT`` in one material.
NOTE_COMPOSE_LIMIT = "projector_receiver_compose_limit"
#: ``SB To Principled`` types the game lights in a forward pass: no G-buffer, no decal.
FORWARD_LIGHTING = {to_principled_name("glass"), to_principled_name("unlit")}
_BLENDER_SUFFIX = re.compile(r"\.\d{3,}$")


def projector_key(interior_index: int, projector: Any) -> str:
    """Unique in a package: a repeated container instance has its own projectors."""
    soc = zlib.crc32(projector.source_soc.encode("utf-8"))
    return f"{interior_index}.{soc:08x}.{projector.source_chunk_id}.{projector.record_offset}"


def writer_anchor_name(interior: Any, index: int) -> str:
    """The name the Rust ``.blend`` writer gives a container anchor (``interior_parent_empty_name``)."""
    parent = interior.parent_entity_name
    base = f"interior_{parent}_{interior.name}" if parent else f"interior_{interior.name}"
    return f"{base}_{index:03d}"


def _rows(matrix: Any) -> tuple:
    return tuple(tuple(float(matrix[r][c]) for c in range(4)) for r in range(4))


class _Projector:
    """One projector of this run: its Empty, frame, decision and decal material."""

    def __init__(self, key: str, record: Any, empty: Any, world: tuple | None, refusals: list[str], material: Any) -> None:
        self.key, self.record, self.empty, self.world = key, record, empty, world
        self.refusals, self.material = refusals, material
        self.assumptions: list[str] = list(material.assumptions) if material is not None else []
        self.receivers: dict[str, list[str]] = {}
        self.notes: list[dict[str, str]] = []
        self.axes = tuple(pdu.normalized(pdu.transform_vector(world, axis)) for axis in ((1, 0, 0), (0, 1, 0), (0, 0, 1))) if world else None


class ProjectedDecalsMixin:
    """Projector Empties and their composition into receiver materials."""

    def _projected_decals_enabled(self) -> bool:
        scene = getattr(getattr(self, "context", None), "scene", None)
        return bool(getattr(scene, SCENE_PROJECTED_DECALS_PROP, SCENE_PROJECTED_DECALS_DEFAULT))

    # -- Empties ---------------------------------------------------------------

    def _interior_anchor(self, objects: list[Any], index: int, interior: Any) -> Any:
        for obj in objects:
            if obj.get(PROP_INTERIOR_INDEX) == index:
                return obj
        name = writer_anchor_name(interior, index)
        return next((obj for obj in objects if obj.type == "EMPTY" and _BLENDER_SUFFIX.sub("", obj.name) == name), None)

    def _ensure_projector_empty(self, existing: dict[str, Any], anchor: Any, key: str, record: Any) -> tuple[Any, Any]:
        """The Empty and its local matrix (``Object.matrix_local`` reads back from a world
        matrix that a new object does not have yet)."""
        empty = existing.get(key)
        if empty is None:
            stem = Path(record.source_soc).stem
            empty = bpy.data.objects.new(f"projector_{stem}_c{record.source_chunk_id}_o{record.record_offset}", None)
            collections = list(getattr(anchor, "users_collection", ()) or ()) or [self.collection]
            collections[0].objects.link(empty)
            empty[PROP_PROJECTOR_ID] = key
        empty.empty_display_type = "CUBE"
        empty.empty_display_size = 1.0
        empty.parent = anchor
        empty.matrix_parent_inverse.identity()
        frame = pdu.projector_container_matrix(record)
        if frame is None:  # no proved box: the Empty marks the point and its rotation only
            empty.empty_display_type = "PLAIN_AXES"
            transform = record.source_to_container_transform
            frame = pdu.mat_mul(pdu.translation(record.position), pdu.rotation_from_xyzw(record.rotation_xyzw))
            if transform is not None:
                frame = pdu.mat_mul(pdu.scene_rows_to_matrix(transform), frame)
        # As a mesh placement plus the axis conversion its template mesh carries.
        local = _scene_matrix_to_blender(pdu.matrix_to_scene_rows(frame)) @ SCENE_AXIS_CONVERSION
        empty.matrix_local = local
        empty[PROP_PROJECTOR_SOURCE] = json.dumps({
            "source_soc": record.source_soc, "source_chunk_id": record.source_chunk_id,
            "record_offset": record.record_offset, "material_path": record.material_path,
            "material_sidecar": record.material_sidecar,
            "projection_box": None if record.projection_box is None else vars(record.projection_box),
        }, sort_keys=True)
        empty[PROP_PROJECTOR_SOURCE_REFUSALS] = json.dumps(list(record.refusals))
        return empty, local

    def _projectors(self, package_root: Any, objects: list[Any]) -> list[_Projector]:
        existing = {obj.get(PROP_PROJECTOR_ID): obj for obj in objects if obj.get(PROP_PROJECTOR_ID)}
        found: list[_Projector] = []
        for index, interior in enumerate(self.package.scene.interiors):
            if not interior.projectors:
                continue
            anchor = self._interior_anchor(objects, index, interior)
            if anchor is None:
                print(f"StarBreaker projectors: no container anchor for interior {index} ({interior.name}); "
                      f"{len(interior.projectors)} projector(s) refused: projector_container_anchor_missing")
                continue
            for record in interior.projectors:
                key = projector_key(index, record)
                empty, local = self._ensure_projector_empty(existing, anchor, key, record)
                # The Empty's world matrix maps the unit cube onto the box.
                world = _rows(anchor.matrix_world @ local) if record.projection_box is not None else None
                found.append(self._decide(key, record, empty, world))
        if self._projected_decals_enabled():  # the compatibility rule's assumptions, for composed decals only
            for projector, tags in zip(found, pdu.projector_assumptions([p.world if not p.refusals else None for p in found])):
                projector.assumptions.extend(tags)
        return found

    def _decide(self, key: str, record: Any, empty: Any, world: tuple | None) -> _Projector:
        sidecar = self.package.load_material_sidecar(record.material_sidecar) if record.material_sidecar else None
        submaterials = [item.raw for item in sidecar.submaterials] if sidecar is not None else None
        refusals = pdu.projector_refusals(record, submaterials)
        material = pdu.decal_material(submaterials[0])[0] if not refusals else None
        if material is not None:
            for role, path in (("base_color", material.base_color), ("normal_gloss", material.normal_gloss),
                               ("specular_support", material.specular_map), ("opacity", material.opacity_map)):
                resolved = self.package.resolve_path(path) if path else None
                if path and (resolved is None or not resolved.is_file()):
                    refusals.append(f"projector_texture_file_missing:{role}")
        return _Projector(key, record, empty, world, refusals, None if refusals else material)

    # -- composition ----------------------------------------------------------

    def apply_projected_decals(self, package_root: Any = None) -> list[dict[str, Any]]:
        """Create the projector Empties and (setting on) compose them. Returns a report row
        for each projector."""
        package_root = package_root or self.package_root
        if package_root is None:
            return []
        if not any(interior.projectors for interior in self.package.scene.interiors):
            package_root.pop(PROP_PROJECTOR_REPORT, None)
            return []
        view_layer = getattr(self.context, "view_layer", None)
        if view_layer is not None:
            view_layer.update()  # fresh matrix_world for anchors and receivers
        objects = [package_root, *package_root.children_recursive]
        projectors = self._projectors(package_root, objects)
        enabled = self._projected_decals_enabled()
        wanted: dict[Any, list[_Projector]] = {}
        if enabled:
            meshes = [obj for obj in objects if obj.type == "MESH"]
            boxes = {id(obj): pdu.world_aabb(_rows(obj.matrix_world), [tuple(c) for c in obj.bound_box]) for obj in meshes}
            for projector in projectors:
                if projector.refusals:
                    continue
                for obj in meshes:
                    if pdu.obb_intersects_aabb(projector.world, *boxes[id(obj)]):
                        self._collect_receiver(projector, obj, wanted)
            for material, chain in wanted.items():
                _limit_chain(material, chain)
        materials = {m for m in wanted}
        for obj in objects:
            for slot in getattr(obj, "material_slots", ()):
                material = slot.material
                if material is not None and material.node_tree is not None and _has_projector_nodes(material.node_tree):
                    materials.add(material)
        for material in materials:
            self._sync_material(material, wanted.get(material, []))
        for projector in projectors:
            # Channel refusals (a target composed with weight 0) are listed with the refusals.
            channel = list(projector.material.channel_refusals) if projector.material is not None else []
            projector.empty[PROP_PROJECTOR_REFUSALS] = json.dumps(projector.refusals + channel)
            projector.empty[PROP_PROJECTOR_ASSUMPTIONS] = json.dumps(sorted(set(projector.assumptions)))
            projector.empty[PROP_PROJECTOR_RECEIVERS] = json.dumps(
                [{"object": name, "materials": sorted(set(mats))} for name, mats in sorted(projector.receivers.items())])
            projector.empty[PROP_PROJECTOR_RECEIVER_NOTES] = json.dumps(projector.notes)
        rows = [{"key": p.key, "empty": p.empty.name, "refusals": p.refusals,
                 "channel_refusals": list(p.material.channel_refusals) if p.material is not None else [], "assumptions": sorted(set(p.assumptions)),
                 "receivers": p.receivers, "notes": p.notes, "composed": enabled and not p.refusals} for p in projectors]
        # Counted apart from the translated (proved) routes: every composed decal rests on the
        # owner's compatibility rule (WOR-1078 Option A).
        report = pdu.projector_report(rows, enabled)
        package_root[PROP_PROJECTOR_REPORT] = json.dumps(report, sort_keys=True)
        print(f"StarBreaker projected decals: {report['compatibility_rule']} composed under the compatibility rule "
              f"(not proved, {report['channel_refused']} with a channel refused), {report['refused']} refused, "
              f"of {report['projectors']}")
        return rows

    def _collect_receiver(self, projector: _Projector, obj: Any, wanted: dict[Any, list[_Projector]]) -> None:
        for slot in obj.material_slots:
            material = slot.material
            if material is None or material.node_tree is None:
                continue
            groups = [n for n in material.node_tree.nodes if _to_principled_node(n)]
            note = None
            if getattr(material, "library", None) is not None:
                note = "projector_receiver_linked"
            elif not groups:
                note = "projector_receiver_hand_port"
            elif all(n.node_tree.name in FORWARD_LIGHTING for n in groups):
                note = "projector_receiver_forward"
            if note is not None:
                entry = {"reason": note, "material": material.name}
                if entry not in projector.notes:
                    projector.notes.append(entry)
                continue
            projector.receivers.setdefault(obj.name, []).append(material.name)
            chain = wanted.setdefault(material, [])
            if projector not in chain:
                chain.append(projector)

    def _sync_material(self, material: Any, chain: list[_Projector]) -> None:
        tree = material.node_tree
        targets = [n for n in tree.nodes if _to_principled_node(n) and n.node_tree.name not in FORWARD_LIGHTING]
        want = [p.key for p in chain]
        if targets and all(_present_chain(node) == want for node in targets):
            return
        _strip(tree)
        for node in targets:
            for projector in chain:
                self._insert(tree, node, projector)

    def _insert(self, tree: Any, target: Any, projector: _Projector) -> None:
        nodes, links = tree.nodes, tree.links
        material = projector.material
        x_axis, y_axis, z_axis = projector.axes

        column = [target.location.x - 400.0, target.location.y + 600.0]

        def tag(node: Any, role: str) -> Any:
            node[PROP_NODE_PROJECTOR], node[PROP_NODE_ROLE] = projector.key, role
            node.label = f"Projector {projector.empty.name} {role}"
            node.location = (column[0], column[1])
            column[1] -= 220.0
            return node

        coords = tag(nodes.new("ShaderNodeTexCoord"), "coordinates")
        coords.object = projector.empty
        uv = tag(nodes.new("ShaderNodeVectorMath"), "uv")
        uv.operation = "MULTIPLY_ADD"  # Blender image UV of the clip coordinates: (u, 1 - v)
        links.new(coords.outputs["Object"], uv.inputs[0])
        uv.inputs[1].default_value = uv.inputs[2].default_value = (0.5, 0.5, 0.0)
        layer = tag(nodes.new("ShaderNodeGroup"), "layer")
        layer.node_tree = ensure_projected_decal_layer_group()
        for name, value in (("Diffuse", material.diffuse), ("Specular", material.specular), ("Gloss", material.gloss),
                            ("Projector X", x_axis), ("Projector Y", y_axis), ("Projector Z", z_axis)):
            layer.inputs[name].default_value = value
        for path, is_color, sockets in (
            (material.base_color, True, (("Base Color", 0), ("Base Alpha", 1))),
            (material.normal_gloss, False, (("Normal Texel", 0), ("Smoothness Texel", 1))),
            (material.specular_map, True, (("Specular Texel", 0),)),
            (material.opacity_map, False, (("Opacity Texel", 0),)),
        ):
            if path is None:
                continue
            image = tag(self._image_node(nodes, path, x=0, y=0, is_color=is_color, alpha_mode="CHANNEL_PACKED"), "texture")
            image.extension = "REPEAT"
            links.new(uv.outputs[0], image.inputs[0])
            for socket, output in sockets:
                links.new(image.outputs[output], layer.inputs[socket])
        compose = tag(nodes.new("ShaderNodeGroup"), ROLE_COMPOSE)
        compose.node_tree = ensure_projected_decal_group()
        links.new(coords.outputs["Object"], compose.inputs["Projector Local"])
        compose.inputs["Projector Z"].default_value = z_axis
        for name in ("Albedo", "Alpha", "Normal", "Smoothness", "Reflectance"):
            links.new(layer.outputs[name], compose.inputs[f"Decal {name}"])
        for name, value in (("Alpha Falloff", material.alpha_falloff), ("Angle Fade Threshold", material.angle_fade_threshold),
                            ("Material Opacity", material.opacity), ("Color Blend Factor", material.color_blend_factor),
                            ("Normal Blend Factor", material.normal_blend_factor),
                            ("Glossy Specular Blend Factor", material.glossy_specular_blend_factor),
                            ("Albedo Blend Mode", material.albedo_blend_mode), ("Normal Blend Mode", material.normal_blend_mode),
                            ("Spec Gloss Blend Mode", material.spec_gloss_blend_mode)):
            compose.inputs[name].default_value = float(value)
        # Instance Opacity keeps the group default 1.0: ``projector_instance_opacity_assumed`` (WOR-1078).
        for name in ("Albedo", "Normal", "Smoothness", "Reflectance"):
            socket = target.inputs[name]
            if socket.is_linked:
                links.new(socket.links[0].from_socket, compose.inputs[name])
            elif name == "Normal":  # an unlinked normal is the shading normal
                geometry = tag(nodes.new("ShaderNodeNewGeometry"), "normal")
                links.new(geometry.outputs["Normal"], compose.inputs[name])
            else:
                compose.inputs[name].default_value = socket.default_value
            links.new(compose.outputs[name], socket)


def _limit_chain(material: Any, chain: list[_Projector]) -> None:
    """Keep the first ``PROJECTOR_COMPOSE_LIMIT`` projectors of a material (scene.json order):
    a longer chain overflows the Cycles shader stack and the material renders black (WOR-1623).
    The others note the material and stop listing it as received."""
    for projector in chain[PROJECTOR_COMPOSE_LIMIT:]:
        projector.notes.append({"reason": NOTE_COMPOSE_LIMIT, "material": material.name})
        for name in [name for name, mats in projector.receivers.items() if material.name in mats]:
            projector.receivers[name] = [m for m in projector.receivers[name] if m != material.name]
            if not projector.receivers[name]:
                del projector.receivers[name]
    del chain[PROJECTOR_COMPOSE_LIMIT:]


def _to_principled_node(node: Any) -> bool:
    tree = getattr(node, "node_tree", None)
    return node.bl_idname == "ShaderNodeGroup" and tree is not None and tree.name.startswith(TO_PRINCIPLED_PREFIX)


def _has_projector_nodes(tree: Any) -> bool:
    return any(node.get(PROP_NODE_PROJECTOR) for node in tree.nodes)


def _present_chain(target: Any) -> list[str]:
    """The projector keys composed into ``target`` (upstream first)."""
    keys: list[str] = []
    socket = target.inputs["Albedo"]
    while socket.is_linked:
        node = socket.links[0].from_node
        if node.get(PROP_NODE_ROLE) != ROLE_COMPOSE:
            break
        keys.append(str(node.get(PROP_NODE_PROJECTOR)))
        socket = node.inputs["Albedo"]
    return keys[::-1]


def _strip(tree: Any) -> None:
    """Remove every projector node and restore the links they sat between."""
    nodes, links = tree.nodes, tree.links
    for compose in [n for n in nodes if n.get(PROP_NODE_ROLE) == ROLE_COMPOSE]:
        for output in compose.outputs:
            source = compose.inputs.get(output.name)
            if source is None:
                continue
            upstream = source.links[0].from_socket if source.is_linked else None
            if upstream is not None and upstream.node.get(PROP_NODE_PROJECTOR) and upstream.node.get(PROP_NODE_ROLE) != ROLE_COMPOSE:
                upstream = None  # the shading-normal node of this insertion: the input was unlinked
            for link in list(output.links):
                target = link.to_socket
                links.remove(link)
                if upstream is not None:
                    links.new(upstream, target)
    for node in [n for n in nodes if n.get(PROP_NODE_PROJECTOR)]:
        nodes.remove(node)
