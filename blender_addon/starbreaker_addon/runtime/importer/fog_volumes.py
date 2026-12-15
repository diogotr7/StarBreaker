"""Authored fog volumes for :class:`PackageImporter` (WOR-1957; contract WOR-1965).

The engine draws each FogVolume entity into its froxel volumetric fog and applies it to the
view only (``VolFog_Apply``: ``colour · transmittance + in-scatter``, by ``GlassPBR`` and the
``CombineVolumetrics`` pass). Its in-scatter is single scattering of the lights
(``VolFog_GetInscattering`` / ``_Sun``).

``apply_fog_volumes`` runs at the end of an import and of each material refresh, in both
lighting modes (the fog is scene content, not a lighting shortcut). For each
``interiors[].fog_volumes[]`` record that ``fog_volume_utils.fog_skip_reason`` accepts it
builds ``fog_<name>`` under the interior's container anchor: the unit box or sphere (object
space ``[-1, 1]``, the engine's ``mCRtoOS`` frame) scaled by ``size / 2`` and the entity frame,
with a Principled Volume of colour ``color`` whose density is the engine's density function
(``fog_volume_utils`` module doc: 0.1 · ``globalDensity``, soft edge on the box-to-sphere map,
density offset, noise offset), built from the Object texture coordinate. The object is seen by
camera and transmission rays (the view, also through glass) and by volume-scatter rays, not
by diffuse, glossy or shadow rays: like the engine, the fog dims and lights the view only, it
does not shade surfaces or block lamps.

Each run removes the last run's objects first. The package root holds the report
(``starbreaker_fog_volume_report``): built and skipped volumes and, per volume, the values of
the fields the medium does not model (``fog_volume_utils.NOT_MODELLED``).
"""

from __future__ import annotations

import json
from typing import Any

import bpy
import mathutils

from .. import fog_volume_utils as fvu
from ..constants import PROP_FOG_VOLUME_ID, PROP_FOG_VOLUME_PARAMS, PROP_FOG_VOLUME_REPORT, SCENE_AXIS_CONVERSION

FOG_MATERIAL_PREFIX = "SB Fog Volume "


def _fog_frame(record: Any, size: tuple[float, float, float]) -> Any:
    """Container-local entity frame under the container anchor (see ``environment_probes._probe_frame``),
    times ``size / 2``: the unit mesh's object space is the engine's ``[-1, 1]`` volume space."""
    frame = mathutils.Matrix.LocRotScale(
        mathutils.Vector(record.position),
        mathutils.Quaternion(record.rotation).normalized(),
        mathutils.Vector(record.scale),
    )
    half = mathutils.Matrix.Diagonal((*(value / 2.0 for value in size), 1.0))
    return SCENE_AXIS_CONVERSION @ frame @ half


def _fog_mesh(name: str, shape: str) -> Any:
    """The closed unit shape (box ``[-1, 1]³`` or unit sphere), outward normals."""
    import bmesh  # Blender-only module; the bpy-stub test harness does not provide it

    bm = bmesh.new()
    try:
        if shape == "box":
            bmesh.ops.create_cube(bm, size=2.0)
        else:
            bmesh.ops.create_uvsphere(bm, u_segments=32, v_segments=16, radius=1.0)
        bmesh.ops.recalc_face_normals(bm, faces=bm.faces)
        mesh = bpy.data.meshes.new(name)
        bm.to_mesh(mesh)
    finally:
        bm.free()
    return mesh


def _math(nodes: Any, links: Any, op: str, a: Any, b: Any = None, clamp: bool = False) -> Any:
    """A Math node on sockets or numbers; returns its output socket."""
    node = nodes.new("ShaderNodeMath")
    node.operation = op
    node.use_clamp = clamp
    for index, value in enumerate((a, b)):
        if value is None:
            continue
        if isinstance(value, (int, float)):
            node.inputs[index].default_value = float(value)
        else:
            links.new(value, node.inputs[index])
    return node.outputs[0]


def _soft_edge(nodes: Any, links: Any, shape: str, inv_soft_edge: float) -> Any:
    """``smoothstep(clamp(clamp(1 − |q|², 0, 1) · inv, 0, 1))`` on the Object coordinate
    (``fog_volume_utils.soft_edge_weight`` is the reference)."""
    coord = nodes.new("ShaderNodeTexCoord").outputs["Object"]
    xyz = nodes.new("ShaderNodeSeparateXYZ")
    links.new(coord, xyz.inputs[0])
    x2, y2, z2 = (_math(nodes, links, "MULTIPLY", xyz.outputs[axis], xyz.outputs[axis]) for axis in range(3))
    if shape == "box":
        terms = []
        for a2, b2, c2 in ((x2, y2, z2), (y2, z2, x2), (z2, x2, y2)):
            # a² · (1 − b²/2 − c²/2 + b²c²/3)
            half_sum = _math(nodes, links, "MULTIPLY", _math(nodes, links, "ADD", b2, c2), 0.5)
            third = _math(nodes, links, "MULTIPLY", _math(nodes, links, "MULTIPLY", b2, c2), 1.0 / 3.0)
            factor = _math(nodes, links, "ADD", _math(nodes, links, "SUBTRACT", 1.0, half_sum), third)
            terms.append(_math(nodes, links, "MULTIPLY", a2, factor))
    else:
        terms = [x2, y2, z2]
    q2 = _math(nodes, links, "ADD", _math(nodes, links, "ADD", terms[0], terms[1]), terms[2])
    edge = _math(nodes, links, "SUBTRACT", 1.0, q2, clamp=True)
    t = _math(nodes, links, "MULTIPLY", edge, inv_soft_edge, clamp=True)
    smooth = nodes.new("ShaderNodeMapRange")
    smooth.interpolation_type = "SMOOTHSTEP"
    links.new(t, smooth.inputs["Value"])
    return smooth.outputs["Result"]


def _fog_material(name: str, shape: str, color: tuple[float, float, float], medium: dict[str, Any]) -> Any:
    """Principled Volume: colour ``color``, density = the engine's density function."""
    material = bpy.data.materials.new(name)
    material.use_nodes = True
    nodes, links = material.node_tree.nodes, material.node_tree.links
    nodes.clear()
    volume = nodes.new("ShaderNodeVolumePrincipled")
    volume.inputs["Color"].default_value = (*color, 1.0)
    scale = medium["noise_offset"] * medium["density"]
    if medium["inv_soft_edge"] is None:
        volume.inputs["Density"].default_value = max(scale * (1.0 - medium["offset"]), 0.0)
    else:
        soft = _soft_edge(nodes, links, shape, medium["inv_soft_edge"])
        above = _math(nodes, links, "MAXIMUM", _math(nodes, links, "SUBTRACT", soft, medium["offset"]), 0.0)
        links.new(_math(nodes, links, "MULTIPLY", above, scale), volume.inputs["Density"])
    output = nodes.new("ShaderNodeOutputMaterial")
    output.location = (300, 0)
    links.new(volume.outputs["Volume"], output.inputs["Volume"])
    return material


def remove_fog_volumes(package_root: Any) -> None:
    for obj in [o for o in package_root.children_recursive if o.get(PROP_FOG_VOLUME_ID)]:
        mesh, materials = obj.data, [slot.material for slot in obj.material_slots]
        bpy.data.objects.remove(obj)
        if mesh is not None and mesh.users == 0:
            bpy.data.meshes.remove(mesh)
        for material in materials:
            if material is not None and material.users == 0:
                bpy.data.materials.remove(material)


class FogVolumesMixin:
    """Authored fog volumes as Cycles volume objects."""

    def apply_fog_volumes(self, package_root: Any = None) -> list[dict[str, Any]]:
        """Build the fog volumes of this package. Returns a report row for each record."""
        package_root = package_root or self.package_root
        if package_root is None:
            return []
        remove_fog_volumes(package_root)
        interiors = self.package.scene.interiors
        if not any(interior.fog_volumes for interior in interiors):
            package_root.pop(PROP_FOG_VOLUME_REPORT, None)
            return []
        objects = [package_root, *package_root.children_recursive]
        rows: list[dict[str, Any]] = []
        for index, interior in enumerate(interiors):
            if not interior.fog_volumes:
                continue
            anchor = self._interior_anchor(objects, index, interior)
            for record in interior.fog_volumes:
                row = fvu.fog_report_row(record, interior.name)
                rows.append(row)
                if row["skip"] is None and anchor is None:
                    row["skip"] = "container_anchor_missing"
                if row["skip"] is None:
                    row["object"] = self._build_fog_volume(record, row, anchor, f"{index}:{record.raw.get('entity_id') or record.name}").name
        built = [row for row in rows if row["skip"] is None]
        report = {
            "built": len(built),
            "skipped": {row["name"]: row["skip"] for row in rows if row["skip"] is not None},
            "volumes": rows,
        }
        package_root[PROP_FOG_VOLUME_REPORT] = json.dumps(report, sort_keys=True)
        print(f"StarBreaker fog volumes: {len(built)} built, {len(report['skipped'])} skipped")
        return rows

    def _build_fog_volume(self, record: Any, row: dict[str, Any], anchor: Any, key: str) -> Any:
        name = f"fog_{record.name}"
        obj = bpy.data.objects.new(name, _fog_mesh(name, row["shape"]))
        obj.data.materials.append(
            _fog_material(f"{FOG_MATERIAL_PREFIX}{record.name}", row["shape"], row["color"], row["medium"]))
        collections = list(getattr(anchor, "users_collection", ()) or ()) or [self.collection]
        collections[0].objects.link(obj)
        obj.parent = anchor
        obj.matrix_parent_inverse.identity()
        obj.matrix_local = _fog_frame(record, row["size"])
        obj.display_type = "WIRE"
        obj.visible_camera = True
        obj.visible_transmission = True
        obj.visible_volume_scatter = True
        obj.visible_diffuse = False
        obj.visible_glossy = False
        obj.visible_shadow = False
        obj[PROP_FOG_VOLUME_ID] = key
        obj[PROP_FOG_VOLUME_PARAMS] = json.dumps(record.params, sort_keys=True)
        return obj
