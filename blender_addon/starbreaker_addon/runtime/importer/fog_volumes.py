"""Authored fog volumes for :class:`PackageImporter` (WOR-1957; contract WOR-1965).

The engine draws each FogVolume entity into its froxel volumetric fog and applies it to the
view only (``VolFog_Apply``: ``colour · transmittance + in-scatter``, by ``GlassPBR`` and the
``CombineVolumetrics`` pass). Its in-scatter is single scattering of the lights
(``VolFog_GetInscattering`` / ``_Sun``).

``apply_fog_volumes`` runs at the end of an import and of each material refresh, in both
lighting modes (the fog is scene content, not a lighting shortcut). For each
``interiors[].fog_volumes[]`` record that ``fog_volume_utils.fog_skip_reason`` accepts it
builds ``fog_<name>`` under the interior's container anchor: the unit box or sphere (object
space ``[-1, 1]``, the engine's ``mCRtoOS`` frame) scaled by ``size / 2`` (each volume by 0.1 mm more
than the one before it, ``fog_volume_utils.FOG_FACE_STEP_M``) and the entity frame,
with a Principled Volume of colour ``color`` whose density is the engine's density function
(``fog_volume_utils`` module doc: 0.1 · ``globalDensity``, soft edge on the box-to-sphere map,
density offset, noise offset), built from the Object texture coordinate. The object is seen by
camera and transmission rays (the view, also through glass) and by volume-scatter rays, not
by diffuse, glossy or shadow rays: like the engine, the fog dims and lights the view only, it
does not shade surfaces or block lamps.

Ambient term (WOR-2467, ``InjectInscatteringCS``): in Game match only, each volume also emits
``fogColor · A`` per unit density, A being the env probe ambient of the inject pass
(``fog_ambient_nodes.fog_ambient``: the baked probes whose box overlaps the volume, their
diffuse cube sampled along the view direction, front-to-back blend, ambient-light modulators).
It is an engine shortcut for the sky and bounce light the fog scatters, so while any fog volume
has it, ``sync_world_scatter`` hides the world from volume-scatter rays (noise-free instead of
Cycles' sky in-scatter, WOR-2458) and restores it when no volume has it. Realistic keeps the
Cycles in-scatter of the world.

A material that the exporter wrote in the file is taken as it is, in both modes
(``game_match_table.py``, WOR-3858); only the others are built.

Each run removes the last run's objects first. The package root holds the report
(``starbreaker_fog_volume_report``): built and skipped volumes and, per volume, the values of
the fields the medium does not model (``fog_volume_utils.NOT_MODELLED``), the lighting mode,
the probes skipped for the ambient term and whether the world is hidden from volume scatter.
"""

from __future__ import annotations

import json
from pathlib import Path
from typing import Any

import bpy
import mathutils

from .. import env_probe_utils as epu
from .. import fog_volume_utils as fvu
from ..game_match_table import FOG, keep_realistic_fog, stored_materials
from ..lighting_mode import is_game_match
from ..constants import (
    ENV_PROBE_CUBE_CONVENTION,
    ENV_PROBE_EQUIRECT_SIZE,
    PROP_FOG_HID_WORLD_SCATTER,
    PROP_FOG_VOLUME_AMBIENT,
    PROP_FOG_VOLUME_ID,
    PROP_FOG_VOLUME_PARAMS,
    PROP_FOG_VOLUME_REPORT,
    SCENE_AXIS_CONVERSION,
)
from .environment_probes import _bake_image, _find_baked_image, _read_stacked_cube
from .fog_ambient_nodes import fog_ambient

FOG_MATERIAL_PREFIX = "SB Fog Volume "


def _fog_frame(record: Any, half: tuple[float, ...]) -> Any:
    """Container-local entity frame under the container anchor (see ``environment_probes._probe_frame``),
    times ``half`` of the size: the unit mesh's object space is the engine's ``[-1, 1]`` volume space."""
    frame = mathutils.Matrix.LocRotScale(
        mathutils.Vector(record.position),
        mathutils.Quaternion(record.rotation).normalized(),
        mathutils.Vector(record.scale),
    )
    return SCENE_AXIS_CONVERSION @ frame @ mathutils.Matrix.Diagonal((*half, 1.0))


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


def _diffuse_cube_image(path: Path, source: str, convention: str) -> Any:
    """Equirect bake (``ENV_PROBE_EQUIRECT_SIZE``) of a probe's exported diffuse cube, reused
    while the source, the convention and the size stay the same."""
    image = _find_baked_image(source, convention, "fog", ENV_PROBE_EQUIRECT_SIZE)
    if image is None:
        image = _bake_image(_read_stacked_cube(path), source, convention, "fog", ENV_PROBE_EQUIRECT_SIZE)
    return image


def _rows(matrix: Any) -> list[list[float]]:
    return [list(row) for row in matrix]


def _fog_material(name: str, shape: str, color: tuple[float, float, float], medium: dict[str, Any],
                  probes: list[dict[str, Any]] = (), ambient: list[dict[str, Any]] = ()) -> Any:
    """Principled Volume: colour ``color``, density = the engine's density function. With
    ``probes`` (Game match), the emission is the engine's ambient in-scatter
    ``density · color · A`` (``fog_ambient_nodes``)."""
    material = bpy.data.materials.new(name)
    material.use_nodes = True
    nodes, links = material.node_tree.nodes, material.node_tree.links
    nodes.clear()
    volume = nodes.new("ShaderNodeVolumePrincipled")
    volume.inputs["Color"].default_value = (*color, 1.0)
    scale = medium["noise_offset"] * medium["density"]
    if medium["inv_soft_edge"] is None:
        density = max(scale * (1.0 - medium["offset"]), 0.0)
        volume.inputs["Density"].default_value = density
    else:
        soft = _soft_edge(nodes, links, shape, medium["inv_soft_edge"])
        above = _math(nodes, links, "MAXIMUM", _math(nodes, links, "SUBTRACT", soft, medium["offset"]), 0.0)
        density = _math(nodes, links, "MULTIPLY", above, scale)
        links.new(density, volume.inputs["Density"])
    light = fog_ambient(material, list(probes), list(ambient))
    if light is not None:
        tint = nodes.new("ShaderNodeVectorMath")
        tint.operation = "MULTIPLY"
        links.new(light, tint.inputs[0])
        tint.inputs[1].default_value = color
        links.new(tint.outputs["Vector"], volume.inputs["Emission Color"])
        if isinstance(density, float):
            volume.inputs["Emission Strength"].default_value = density
        else:
            links.new(density, volume.inputs["Emission Strength"])
    output = nodes.new("ShaderNodeOutputMaterial")
    output.location = (300, 0)
    links.new(volume.outputs["Volume"], output.inputs["Volume"])
    return material


def sync_world_scatter(scene: Any) -> bool:
    """Hide the world from volume-scatter rays while a fog volume of the scene has the probe
    ambient term (it stands for the engine fog's whole sky and room light), and give the
    visibility back when none has. Only a visibility this pass changed is given back."""
    world = getattr(scene, "world", None)
    if world is None:
        return False
    needed = any(obj.get(PROP_FOG_VOLUME_AMBIENT) for obj in scene.objects)
    if needed and world.cycles_visibility.scatter:
        world.cycles_visibility.scatter = False
        world[PROP_FOG_HID_WORLD_SCATTER] = True
    elif not needed and world.get(PROP_FOG_HID_WORLD_SCATTER):
        world.cycles_visibility.scatter = True
        del world[PROP_FOG_HID_WORLD_SCATTER]
    return needed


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
        realistic = keep_realistic_fog(package_root)
        remove_fog_volumes(package_root)
        scene = getattr(self.context, "scene", None)
        interiors = self.package.scene.interiors
        if not any(interior.fog_volumes for interior in interiors):
            package_root.pop(PROP_FOG_VOLUME_REPORT, None)
            sync_world_scatter(scene)
            return []
        view_layer = getattr(self.context, "view_layer", None)
        if view_layer is not None:
            view_layer.update()  # fresh matrix_world for the anchors
        objects = [package_root, *package_root.children_recursive]
        game_match = is_game_match(self.context)
        probes, probe_skips = self._fog_probes(objects, interiors) if game_match else ([], {})
        ambient = self._ambient_lights(objects, interiors) if probes else []
        lit = stored_materials(package_root, FOG, lambda index: self._anchor_at(objects, interiors, index)) if probes else {}
        rows: list[dict[str, Any]] = []
        number = 0  # of the built volumes of the package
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
                    key = f"{index}:{record.raw.get('entity_id') or record.name}"
                    row["object"] = self._build_fog_volume(
                        record, row, anchor, key, number, probes, ambient, lit.get(key), realistic.get(key)).name
                    number += 1
        built = [row for row in rows if row["skip"] is None]
        report = {
            "built": len(built),
            "lighting_mode": "game_match" if game_match else "realistic",
            "ambient_probes_skipped": probe_skips,
            "world_hidden_from_volume_scatter": sync_world_scatter(scene),
            "skipped": {row["name"]: row["skip"] for row in rows if row["skip"] is not None},
            "volumes": rows,
        }
        package_root[PROP_FOG_VOLUME_REPORT] = json.dumps(report, sort_keys=True)
        print(f"StarBreaker fog volumes: {len(built)} built, {len(report['skipped'])} skipped")
        return rows

    def _fog_probes(self, objects: list[Any], interiors: list[Any],
                    convention: str = ENV_PROBE_CUBE_CONVENTION) -> tuple[list[dict[str, Any]], dict[str, str]]:
        """The probes with a baked diffuse cube, in engine order, for the fog's ambient term:
        their world box (``to_box``, ``aabb``), the world-to-cube direction frame (``to_cube``:
        the probe's container axes, the frame the engine's world-space ``v`` stands for), the
        cube's file, colour and intensity. Returns them and the skipped probes with the reason."""
        probes, skipped = [], {}
        for index, interior in enumerate(interiors):
            if not interior.environment_probes:
                continue
            anchor = self._interior_anchor(objects, index, interior)
            for probe in interior.environment_probes:
                reason = epu.probe_skip_reason(probe)
                if reason is None and anchor is None:
                    reason = "container_anchor_missing"
                path = self.package.resolve_path(probe.diffuse_cube) if reason is None and probe.diffuse_cube else None
                if reason is None and (path is None or not path.is_file()):
                    reason = "diffuse_cube_file_missing"
                if reason is not None:
                    skipped[probe.name] = reason
                    continue
                container = anchor.matrix_world @ SCENE_AXIS_CONVERSION
                frame = mathutils.Quaternion(probe.rotation).normalized().to_matrix().to_4x4()
                frame.translation = probe.position
                world = container @ frame
                half = mathutils.Matrix.Diagonal((*(2.0 / value for value in probe.box_size_m), 1.0))
                probes.append({
                    "probe": probe, "name": probe.name,
                    "aabb": epu.box_world_aabb(_rows(world), probe.box_size_m),
                    "to_box": _rows(half @ world.inverted()),
                    "to_cube": _rows(container.inverted()),
                    "path": path, "convention": convention,
                    "color": tuple(probe.color), "intensity": probe.intensity,
                })
        probes.sort(key=lambda item: epu.probe_order_key(item["probe"]))
        return probes, skipped

    def _build_fog_volume(self, record: Any, row: dict[str, Any], anchor: Any, key: str, number: int,
                          probes: list[dict[str, Any]] = (), ambient: list[dict[str, Any]] = (),
                          lit: Any = None, realistic: Any = None) -> Any:
        """``lit``, ``realistic``: the finished material of the file with and without the probes' light."""
        name = f"fog_{record.name}"
        half = tuple(edge / 2.0 for edge in row["size"])
        low, high = epu.box_world_aabb(_rows(anchor.matrix_world @ _fog_frame(record, half)), (2.0, 2.0, 2.0))
        reaching = [item for item in probes if epu.aabbs_overlap(low, high, *item["aabb"])]
        lights = [light for light in ambient if epu.ambient_light_reaches_box(light["position"], light["radius"], low, high)
                  ] if reaching else []
        obj = bpy.data.objects.new(name, _fog_mesh(name, row["shape"]))
        material = lit if reaching else realistic
        if material is None:
            sources = [{**item, "image": _diffuse_cube_image(item["path"], item["probe"].diffuse_cube, item["convention"])}
                       for item in reaching]
            material = _fog_material(
                f"{FOG_MATERIAL_PREFIX}{record.name}", row["shape"], row["color"], row["medium"], sources, lights)
        obj.data.materials.append(material)
        if reaching:
            row["ambient_probes"] = [item["name"] for item in reaching]
            row["ambient_lights"] = [light["name"] for light in lights]
            obj[PROP_FOG_VOLUME_AMBIENT] = json.dumps(
                {"probes": row["ambient_probes"], "ambient_lights": row["ambient_lights"]}, sort_keys=True)
        collections = list(getattr(anchor, "users_collection", ()) or ()) or [self.collection]
        collections[0].objects.link(obj)
        obj.parent = anchor
        obj.matrix_parent_inverse.identity()
        obj.matrix_local = _fog_frame(record, fvu.fog_half_apart(half, record.scale, number))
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
