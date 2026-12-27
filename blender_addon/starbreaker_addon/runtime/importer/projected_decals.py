"""Authored projected decals for :class:`PackageImporter` (WOR-1065, WOR-1630).

``apply_projected_decals`` runs at the end of an import and of each material
refresh (``package_ops``). For each ``interiors[].projectors[]`` record it:

1. creates or updates an Empty (display ``CUBE``: it shows the projection box)
   under the interior's container anchor. Its local matrix is the projector's
   frame (``projected_decal_utils.projector_container_matrix``) placed exactly as a
   mesh placement and its template mesh (``_scene_matrix_to_blender(...) @
   SCENE_AXIS_CONVERSION``), so the Empty's local unit cube is the projector box.
   The Empty records its source, the refusals, the assumptions and the receivers.
2. draws the projector on decal geometry (WOR-1630, the owner's option B on WOR-1627): for
   each receiver object (world AABB against the box, separating axes), the faces of
   its translated materials inside the box become a decal mesh object, parented to
   the receiver (``projected_decal_meshes``). Its material is the receiver material, with
   the nodes that only make its values in one group that all its decals share
   (``receiver_groups.py``), and with the projector's chain group (``SB Decal <empty>``, a copy of
   ``SB Projected Decal Chain``) between the existing links and the Albedo, Normal,
   Smoothness and Reflectance inputs of ``SB To Principled <type>``. The group holds
   one ``SB Projected Decal`` for the projector and, under it, for each earlier
   projector whose box overlaps its box (scene.json order, at most
   ``PROJECTOR_COMPOSE_LIMIT``; past it the note ``projector_overlap_compose_limit``).
   It is built once per projector: each node change in a large material tree updates
   the whole tree, so the material copy gets one node. The mesh is lifted
   ``depth * PROJECTOR_DECAL_LIFT`` along the face normals, above those earlier
   decals (``projected_decal_geometry.decal_layers``). The receiver materials stay
   as they are, so no shared material grows with the projector count.
   A hand-port, forward-lit or linked receiver material is not drawn on (noted on
   the Empty). Each run removes the decal geometry of the last and builds it again.
   The scene setting ``starbreaker_projected_decals`` only shows and hides it (``projected_decal_control.py``).

The decal rests on the owner's compatibility rule (WOR-1078): each composed decal names
its assumptions (``projected_decal_utils.projector_assumptions``), and the package root
holds the run's counts (``starbreaker_projector_report``) apart from the translated routes.
"""

from __future__ import annotations

import json
import re
import zlib
from pathlib import Path
from typing import Any

import bpy

from .. import projected_decal_geometry as pdg
from .. import projected_decal_utils as pdu
from ..container_scope import writer_anchor_name
from ..constants import (
    PROP_DECAL_PROJECTOR,
    PROP_DECAL_RECEIVER,
    PROP_FOG_VOLUME_ID,
    PROP_HOLO_VOLUME_ID,
    PROP_INTERIOR_INDEX,
    PROP_PAINT_DECALS,
    PROP_PROJECTOR_ASSUMPTIONS,
    PROP_PROJECTOR_ID,
    PROP_PROJECTOR_RECEIVER_NOTES,
    PROP_PROJECTOR_RECEIVERS,
    PROP_PROJECTOR_REFUSALS,
    PROP_PROJECTOR_REPORT,
    PROP_PROJECTOR_SOURCE,
    PROP_PROJECTOR_SOURCE_REFUSALS,
    PROJECTOR_COMPOSE_LIMIT,
    PROJECTOR_DECAL_LIFT,
    SCENE_AXIS_CONVERSION,
)
from ..material_handoff import copy_for_addon
from ..projected_decal_control import sync_projected_decals
from .projected_decal_meshes import ReceiverSource, decal_object, remove_decal_geometry
from .projected_decal_nodes import (
    RECEIVER_SOCKETS,
    ensure_projected_decal_chain_group,
    ensure_projected_decal_group,
    ensure_projected_decal_layer_group,
)
from .relief_pom_host_material import copy_nodes
from .shared_groups import group_base_name
from .to_principled import TO_PRINCIPLED_PREFIX, to_principled_name
from .utils import _scene_matrix_to_blender

#: On an inserted node: the projector it belongs to, and its role.
PROP_NODE_PROJECTOR = "starbreaker_projector"
PROP_NODE_ROLE = "starbreaker_projector_role"
ROLE_COMPOSE = "compose"
#: The node of a decal material that holds its projector's chain group.
ROLE_CHAIN = "chain"
#: Note of a projector whose chain (it and the earlier overlapping projectors) passes
#: ``PROJECTOR_COMPOSE_LIMIT``: the earliest ones are not composed under it.
NOTE_OVERLAP_LIMIT = "projector_overlap_compose_limit"
#: ``SB To Principled`` types the game lights in a forward pass: no G-buffer, no decal.
FORWARD_LIGHTING = {to_principled_name("glass"), to_principled_name("unlit")}
_BLENDER_SUFFIX = re.compile(r"\.\d{3,}$")


def projector_key(interior_index: int, projector: Any) -> str:
    """Unique in a package: a repeated container instance has its own projectors."""
    soc = zlib.crc32(projector.source_soc.encode("utf-8"))
    return f"{interior_index}.{soc:08x}.{projector.source_chunk_id}.{projector.record_offset}"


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
        self.meshes: list[Any] = []  # its decal mesh objects
        self.layer: pdg.DecalLayer | None = None
        self.chain: list[_Projector] = []  # composed in its decal material, scene.json order
        self.axes = tuple(pdu.normalized(pdu.transform_vector(world, axis)) for axis in ((1, 0, 0), (0, 1, 0), (0, 0, 1))) if world else None


class ProjectedDecalsMixin:
    """Projector Empties and their composition into receiver materials."""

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
        # The compatibility rule's assumptions, for composed decals only.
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

    # -- decal geometry --------------------------------------------------------

    def apply_projected_decals(self, package_root: Any = None) -> list[dict[str, Any]]:
        """Create the projector Empties and their decal meshes, hidden when the setting is off. Returns
        a report row for each projector."""
        package_root = package_root or self.package_root
        if package_root is None:
            return []
        remove_decal_geometry(package_root)
        if not any(interior.projectors for interior in self.package.scene.interiors):
            package_root.pop(PROP_PROJECTOR_REPORT, None)
            return []
        package_root.pop(PROP_PAINT_DECALS, None)  # those of the other paints are gone too (``paint_table.py``)
        view_layer = getattr(self.context, "view_layer", None)
        if view_layer is not None:
            view_layer.update()  # fresh matrix_world for anchors and receivers
        objects = [package_root, *package_root.children_recursive]
        projectors = self._projectors(package_root, objects)
        # A file composed before WOR-1630 chained the projectors into the receiver materials.
        for material in {slot.material for obj in objects for slot in getattr(obj, "material_slots", ())}:
            if material is not None and material.node_tree is not None and _has_projector_nodes(material.node_tree):
                _strip(material.node_tree)
        # Not a hidden receiver (a damage_ copy, an "invisible" port): Blender does not hide a
        # child with its parent, so its decal mesh would draw on geometry that does not.
        # Not a fog volume or a hologram card: they are no surfaces, and a file that the
        # exporter finished has them before this pass.
        self._build_decal_geometry(projectors, [
            obj for obj in objects if obj.type == "MESH" and not (obj.hide_render or obj.hide_viewport)
            and PROP_FOG_VOLUME_ID not in obj and PROP_HOLO_VOLUME_ID not in obj])
        sync_projected_decals(getattr(self.context, "scene", None))
        for projector in projectors:
            # Channel refusals (a target composed with weight 0) are listed with the refusals.
            channel = list(projector.material.channel_refusals) if projector.material is not None else []
            projector.empty[PROP_PROJECTOR_REFUSALS] = json.dumps(projector.refusals + channel)
            projector.empty[PROP_PROJECTOR_ASSUMPTIONS] = json.dumps(sorted(set(projector.assumptions)))
            projector.empty[PROP_PROJECTOR_RECEIVERS] = json.dumps(
                [{"object": name, "materials": sorted(set(mats))} for name, mats in sorted(projector.receivers.items())])
            projector.empty[PROP_PROJECTOR_RECEIVER_NOTES] = json.dumps(projector.notes)
        rows = [{"key": p.key, "empty": p.empty.name, "refusals": p.refusals,
                 "channel_refusals": list(p.material.channel_refusals) if p.material is not None else [],
                 "assumptions": sorted(set(p.assumptions)), "receivers": p.receivers, "notes": p.notes,
                 "meshes": len(p.meshes), "composed": not p.refusals} for p in projectors]
        # Counted apart from the translated (proved) routes: every composed decal rests on the
        # owner's compatibility rule (WOR-1078).
        report = pdu.projector_report(rows)
        package_root[PROP_PROJECTOR_REPORT] = json.dumps(report, sort_keys=True)
        print(f"StarBreaker projected decals: {report['compatibility_rule']} composed under the compatibility rule "
              f"(not proved, {report['channel_refused']} with a channel refused) on {report['decal_meshes']} decal meshes, "
              f"{report['refused']} refused, of {report['projectors']}")
        return rows

    def _build_decal_geometry(self, projectors: list[_Projector], meshes: list[Any]) -> None:
        """A decal mesh for each projector and receiver whose faces reach its box. Receivers
        outer: each is read once."""
        composable = [p for p in projectors if not p.refusals]
        layers = pdg.decal_layers([p.world for p in composable], PROJECTOR_COMPOSE_LIMIT)
        for projector, layer in zip(composable, layers):
            projector.layer = layer
            projector.chain = [composable[i] for i in layer.chain]
            if layer.dropped:
                projector.notes.append({"reason": NOTE_OVERLAP_LIMIT, "dropped": str(layer.dropped)})
        depsgraph = self.context.evaluated_depsgraph_get()
        self._projector_images: dict[tuple[str, bool], Any] = {}  # this run's textures (``_insert``)
        # Each node change costs time in proportion to the node trees in the file, and this
        # adds thousands of materials: cut first, build the node groups while the file is
        # small, then copy a material per receiver material and change one pointer in it.
        pieces: list[tuple[Any, _Projector, Any, list[int]]] = []
        bounds = [pdu.box_bounds(p.world) for p in composable]
        for obj in meshes:
            lo, hi = pdu.world_aabb(_rows(obj.matrix_world), [tuple(c) for c in obj.bound_box])
            reaching = [p for p, (box_lo, box_hi) in zip(composable, bounds)
                        if all(box_lo[k] <= hi[k] and box_hi[k] >= lo[k] for k in range(3))
                        and pdu.obb_intersects_aabb(p.world, lo, hi)]
            if not reaching:
                continue
            slots = self._receiver_slots(obj, reaching)
            if not slots:
                continue
            source = ReceiverSource(obj, depsgraph)
            for projector in reaching:
                built = source.cut(f"decal {projector.empty.name} {obj.name}", projector.world, slots,
                                   projector.layer.depth * PROJECTOR_DECAL_LIFT)
                if built is not None:
                    pieces.append((obj, projector, *built))
        groups = {p.key: self._chain_group(p) for p in dict.fromkeys(piece[1] for piece in pieces)}
        materials: dict[tuple[int, str], Any] = {}
        templates: dict[int, Any] = {}  # receiver material -> its first decal material
        # The first one of each receiver has the node edits, so all of them come before the copies.
        for obj, projector, _mesh, used in pieces:
            for index in used:
                receiver = obj.material_slots[index].material
                pointer = receiver.as_pointer()
                if pointer not in templates:
                    material = _decal_material(receiver, projector, groups[projector.key])
                    materials[pointer, projector.key] = templates[pointer] = material
        for obj, projector, mesh, used in pieces:
            for index in used:
                receiver = obj.material_slots[index].material
                key = (receiver.as_pointer(), projector.key)
                if key not in materials:
                    materials[key] = _retarget(templates[key[0]], receiver, projector, groups[projector.key])
                mesh.materials.append(materials[key])
                projector.receivers.setdefault(obj.name, []).append(receiver.name)
            projector.meshes.append(decal_object(mesh, obj, projector.key))

    def _receiver_slots(self, obj: Any, reaching: list[_Projector]) -> list[int]:
        """The material slots of ``obj`` a projected decal draws on; the others are noted."""
        slots = []
        for index, slot in enumerate(obj.material_slots):
            material = slot.material
            if material is None or material.node_tree is None:
                continue
            groups = [n for n in material.node_tree.nodes if _to_principled_node(n)]
            note = None
            if getattr(material, "library", None) is not None:
                note = "projector_receiver_linked"
            elif not groups:
                note = "projector_receiver_hand_port"
            elif all(group_base_name(n.node_tree.name) in FORWARD_LIGHTING for n in groups):
                note = "projector_receiver_forward"
            if note is None:
                slots.append(index)
                continue
            entry = {"reason": note, "material": material.name}
            for projector in reaching:
                if entry not in projector.notes:
                    projector.notes.append(entry)
        return slots

    def _chain_group(self, projector: _Projector) -> Any:
        """The projector composed above the earlier projectors whose box overlaps its box
        (``projector.chain``, scene.json order), as a node group of the receiver values.
        Built once per projector: a node change in a large material tree is slow."""
        tree = ensure_projected_decal_chain_group().copy()
        tree.name = f"SB Decal {projector.empty.name}"
        tree[PROP_DECAL_PROJECTOR] = projector.key
        output = next(n for n in tree.nodes if n.bl_idname == "NodeGroupOutput")
        for composed in projector.chain:
            self._insert(tree, output, composed)
        return tree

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
        local = coords.outputs["Object"]
        # The projector starts after the normal below it. Cycles runs each node as soon as it can, and
        # the object's own values come last: without this, the values of all projectors wait for them
        # on its stack (``separate_axes.py``). Times 0: only the order changes. Cycles does not
        # simplify a multiply-add with a link. A wait for the other values too frees no more places.
        if target.inputs["Normal"].is_linked:
            wait = tag(nodes.new("ShaderNodeVectorMath"), "wait")
            wait.operation = "MULTIPLY_ADD"
            links.new(target.inputs["Normal"].links[0].from_socket, wait.inputs[0])
            wait.inputs[1].default_value = (0.0, 0.0, 0.0)
            links.new(local, wait.inputs[2])
            local = wait.outputs[0]
        links.new(local, uv.inputs[0])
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
            # A chain group holds the earlier overlapping projectors too: load each texture once
            # a run (resolving and checking a file is slow on a large export).
            cache = self._projector_images
            if (path, is_color) in cache:
                image = tag(nodes.new("ShaderNodeTexImage"), "texture")
                image.image = cache[path, is_color]
            else:
                image = tag(self._image_node(nodes, path, x=0, y=0, is_color=is_color, alpha_mode="CHANNEL_PACKED"), "texture")
                cache[path, is_color] = image.image
            image.extension = "REPEAT"
            links.new(uv.outputs[0], image.inputs[0])
            for socket, output in sockets:
                links.new(image.outputs[output], layer.inputs[socket])
        compose = tag(nodes.new("ShaderNodeGroup"), ROLE_COMPOSE)
        compose.node_tree = ensure_projected_decal_group()
        links.new(local, compose.inputs["Projector Local"])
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


#: Type of an output socket -> type of a group socket with its value.
_GROUP_SOCKETS = {"VALUE": "NodeSocketFloat", "INT": "NodeSocketInt", "BOOLEAN": "NodeSocketBool",
                  "VECTOR": "NodeSocketVector", "RGBA": "NodeSocketColor"}


def _drawing_nodes(tree: Any) -> set[str]:
    """The nodes that give a shader, the outputs, and all that is after one of them."""
    after: dict[str, list[str]] = {}
    for link in tree.links:
        after.setdefault(link.from_node.name, []).append(link.to_node.name)
    todo = [node.name for node in tree.nodes
            if node.bl_idname.startswith("ShaderNodeOutput") or any(socket.type == "SHADER" for socket in node.outputs)]
    draws = set(todo)
    while todo:
        new = set(after.get(todo.pop(), ())) - draws
        draws |= new
        todo.extend(new)
    return draws


def _shared_receiver(tree: Any, name: str) -> None:
    """Put the nodes of ``tree`` that do not draw in the group ``SB Receiver <name>``, with one output for
    each value that a node that draws reads. The decals of the material ``name`` are copies of the result.
    ``shared_receiver.rs`` of the exporter is the same."""
    draws = _drawing_nodes(tree)
    values: dict[tuple[str, int], list[tuple[Any, bool]]] = {}  # node and output -> each reader, and if its link is muted
    for node in tree.nodes:
        if node.name not in draws:
            continue
        for socket in node.inputs:
            for link in socket.links if socket.is_linked else ():
                source = link.from_node
                if source.name not in draws:
                    index = next(i for i, output in enumerate(source.outputs) if output == link.from_socket)
                    values.setdefault((source.name, index), []).append((socket, link.is_muted))
    if not values:
        return
    # Not ``tree.copy()``: the copy of a material's own tree is not a node group, and a save loses it.
    group = bpy.data.node_groups.new(f"SB Receiver {name}", "ShaderNodeTree")
    group[PROP_DECAL_RECEIVER] = name
    copies = copy_nodes(tree, [node for node in tree.nodes if node.name not in draws], group)
    # A new node has a name that a later copy can need, and Blender does not give one name twice.
    for number, copy in enumerate(copies.values()):
        copy.name = f"SB copy {number}"
    for old, copy in copies.items():
        copy.name = old
        for key, value in tree.nodes[old].items():
            copy[key] = value
    paths = tuple(f'nodes["{bpy.utils.escape_identifier(old)}"]' for old in copies)
    for driver in tree.animation_data.drivers if tree.animation_data else ():
        if driver.data_path.startswith(paths):
            (group.animation_data or group.animation_data_create()).drivers.from_existing(src_driver=driver)
    for (source, index), readers in values.items():
        group.interface.new_socket(
            name=readers[0][0].name, in_out="OUTPUT", socket_type=_GROUP_SOCKETS[tree.nodes[source].outputs[index].type])
    left = min((node for node in tree.nodes if node.name in draws), key=lambda node: node.location.x)
    right = max((node for node in tree.nodes if node.name not in draws), key=lambda node: node.location.x)
    output = group.nodes.new("NodeGroupOutput")
    output.location = (right.location.x + 300.0, right.location.y)
    shared = tree.nodes.new("ShaderNodeGroup")
    shared.node_tree = group
    shared.label = "Receiver"
    shared.location = (left.location.x - 600.0, left.location.y)
    for number, ((source, index), readers) in enumerate(values.items()):
        group.links.new(copies[source].outputs[index], output.inputs[number])
        for socket, is_muted in readers:
            tree.links.new(shared.outputs[number], socket).is_muted = is_muted
    kept = {*draws, shared.name}
    for node in [node for node in tree.nodes if node.name not in kept]:
        tree.nodes.remove(node)


def _decal_material(receiver: Any, projector: _Projector, chain: Any) -> Any:
    """The receiver material on its shared group, with the projector's chain group in front of each
    ``SB To Principled`` it lights in the G-buffer."""
    material = copy_for_addon(receiver)
    material.name = f"{receiver.name} + {projector.empty.name}"
    material[PROP_DECAL_PROJECTOR] = projector.key
    _shared_receiver(material.node_tree, receiver.name)
    nodes, links = material.node_tree.nodes, material.node_tree.links
    for target in [n for n in nodes if _to_principled_node(n) and group_base_name(n.node_tree.name) not in FORWARD_LIGHTING]:
        group = nodes.new("ShaderNodeGroup")
        group.node_tree = chain
        group[PROP_NODE_PROJECTOR], group[PROP_NODE_ROLE] = projector.key, ROLE_CHAIN
        group.label = "Projected decals"  # the group's name names the projector
        group.location = (target.location.x - 300.0, target.location.y + 300.0)
        for name, _ in RECEIVER_SOCKETS:
            socket = target.inputs[name]
            if socket.is_linked:
                links.new(socket.links[0].from_socket, group.inputs[name])
            elif name == "Normal":  # an unlinked normal is the shading normal
                geometry = nodes.new("ShaderNodeNewGeometry")
                geometry.location = (group.location.x - 200.0, group.location.y)
                links.new(geometry.outputs["Normal"], group.inputs[name])
            else:
                group.inputs[name].default_value = socket.default_value
            links.new(group.outputs[name], socket)
    return material


def _retarget(template: Any, receiver: Any, projector: _Projector, chain: Any) -> Any:
    """The decal material of another projector on the same receiver material: a copy of
    ``template`` with its chain group nodes pointed at ``chain`` (one change per node)."""
    material = copy_for_addon(template)
    material.name = f"{receiver.name} + {projector.empty.name}"
    material[PROP_DECAL_PROJECTOR] = projector.key
    for node in material.node_tree.nodes:
        if node.get(PROP_NODE_ROLE) == ROLE_CHAIN:
            node[PROP_NODE_PROJECTOR] = projector.key
            node.node_tree = chain
    return material


def _to_principled_node(node: Any) -> bool:
    tree = getattr(node, "node_tree", None)
    return node.bl_idname == "ShaderNodeGroup" and tree is not None and tree.name.startswith(TO_PRINCIPLED_PREFIX)


def _has_projector_nodes(tree: Any) -> bool:
    return any(node.get(PROP_NODE_PROJECTOR) for node in tree.nodes)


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
