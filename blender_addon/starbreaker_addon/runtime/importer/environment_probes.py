"""Baked environment probe fill for :class:`PackageImporter` (WOR-1825, contract WOR-1823).

With GI off, the engine's only indoor fill is the probe: ``albedo · DiffuseCube(n) ·
intensity`` inside the probe box (``TiledLight_SampleDiffuseProbe_Default``). The diffuse
cube is the Lambert convolution of the specular cube (``runtime/env_probe_utils.py``), so a
diffuse ray that sees ``SpecularCube(ω) · intensity · colour`` in every direction gives
Cycles that term for any material, with no material edit.

``apply_environment_probes`` runs at the end of an import and of each material refresh
(``package_ops``). For each ``interiors[].environment_probes[]`` record with a baked cube
(``env_probe_utils.probe_skip_reason``) it:

1. bakes the specular cube into an equirectangular float image in the probe frame
   (``ENV_PROBE_EQUIRECT_SIZE``, packed into the file; reused while the source and the face
   convention stay the same);
2. builds a box object (``env_probe_<name>``) of the probe's ``box_size_m`` under the
   interior's container anchor, faces inward, whose material emits the image along the ray
   (``-Incoming`` in the box's own frame) × colour × intensity, and is transparent from
   outside. Only diffuse rays see it (camera, glossy, transmission, shadow and volume rays do
   not), and its emission is not light-sampled (``emission_sampling = NONE``);
3. hides from diffuse rays every mesh under an interior container whose world AABB reaches
   a box, so diffuse rays pass through the room and reach the box: that replaces Cycles'
   bounce, as the engine has none. Shadow, camera and glossy rays still see the room. A
   probe with no cube (the hangar's run-time probe) builds nothing, so its room keeps the
   Cycles bounce.
4. turns off multiple importance sampling on the lamps under those containers: the BSDF half
   of MIS is a diffuse ray, which now meets the box before the lamp, so a lamp would lose
   that share of its light (lit surfaces fell to 0.6x of the game in WOR-1825's pose A). The
   engine's lamps are analytic, and light sampling alone is the same estimate.

Each run removes the boxes and restores the diffuse visibility of the last run first. The
package root holds the run's report (``starbreaker_env_probe_report``).

Not modelled: the box-edge falloff (``attenuation_falloff_max``) and the weights between
overlapping boxes (a ray takes the first inner box face it meets), the specular term
(contract step 2), and light-state switching of the probe intensity (the states are kept on
the box as JSON).
"""

from __future__ import annotations

import json
from pathlib import Path
from typing import Any

import bpy
import numpy as np
import mathutils

from .. import env_probe_utils as epu
from ..constants import (
    ENV_PROBE_CUBE_CONVENTION,
    ENV_PROBE_EQUIRECT_SIZE,
    PROP_ENV_PROBE_HID_DIFFUSE,
    PROP_ENV_PROBE_ID,
    PROP_ENV_PROBE_MIS_OFF,
    PROP_ENV_PROBE_REPORT,
    PROP_ENV_PROBE_SOURCE,
    PROP_ENV_PROBE_STATES,
    SCENE_AXIS_CONVERSION,
)

ENV_PROBE_IMAGE_PREFIX = "SB Env Probe "
ENV_PROBE_MATERIAL_PREFIX = "SB Env Probe Fill "

#: Inward-facing quads of the box ``(±1, ±1, ±1)`` (vertex index = 4x + 2y + z bits).
_BOX_FACES = ((0, 2, 3, 1), (4, 5, 7, 6), (0, 1, 5, 4), (2, 6, 7, 3), (0, 4, 6, 2), (1, 3, 7, 5))


def _probe_key(interior_index: int, probe: Any) -> str:
    return f"{interior_index}:{probe.raw.get('entity_id') or probe.name}"


def _probe_frame(probe: Any) -> Any:
    """Container-local frame of the probe, under its container anchor.

    The anchor's content is in the axis-converted frame (``_scene_matrix_to_blender``) and
    a placed mesh carries ``SCENE_AXIS_CONVERSION`` back, as ``projected_decals`` does, so
    the box's local axes are the probe's own (CryEngine Z-up) axes:
    ``C · M · C⁻¹ · C = C · M``."""
    frame = mathutils.Quaternion(probe.rotation).normalized().to_matrix().to_4x4()
    frame.translation = probe.position
    return SCENE_AXIS_CONVERSION @ frame


def _read_stacked_cube(path: Path) -> np.ndarray:
    """``(6, n, n, 3)`` faces of a ``dds_faces_stacked_y`` EXR (``Image.pixels`` is bottom row first)."""
    image = bpy.data.images.load(str(path), check_existing=False)
    try:
        width, height = image.size
        pixels = np.empty(width * height * image.channels, dtype=np.float32)
        image.pixels.foreach_get(pixels)
        rgb = pixels.reshape(height, width, image.channels)[::-1, :, :3]
    finally:
        bpy.data.images.remove(image)
    return epu.faces_from_stacked(np.ascontiguousarray(rgb))


def _equirect_image(path: Path, source: str, convention: str) -> Any:
    width, height = ENV_PROBE_EQUIRECT_SIZE
    tag = json.dumps({"source": source, "convention": convention, "size": [width, height]}, sort_keys=True)
    name = f"{ENV_PROBE_IMAGE_PREFIX}{Path(source).stem} {convention}"
    image = bpy.data.images.get(name)
    if image is not None and image.get(PROP_ENV_PROBE_SOURCE) == tag:
        return image
    if image is not None:
        bpy.data.images.remove(image)
    equirect = epu.cube_to_equirect(_read_stacked_cube(path), width, height, convention)
    image = bpy.data.images.new(name, width, height, alpha=False, float_buffer=True)
    # Set the colour space before the pixels: changing it reloads a generated image blank.
    image.colorspace_settings.name = "Linear Rec.709"
    rgba = np.ones((height, width, 4), dtype=np.float32)
    rgba[..., :3] = equirect
    image.pixels.foreach_set(rgba.ravel())
    image.file_format = "OPEN_EXR"
    image.pack()
    image[PROP_ENV_PROBE_SOURCE] = tag
    return image


def _fill_material(name: str, image: Any, color: tuple, intensity: float) -> Any:
    material = bpy.data.materials.new(f"{ENV_PROBE_MATERIAL_PREFIX}{name}")
    material.use_nodes = True
    material.cycles.emission_sampling = "NONE"
    nodes, links = material.node_tree.nodes, material.node_tree.links
    nodes.clear()
    geometry = nodes.new("ShaderNodeNewGeometry")
    toward = nodes.new("ShaderNodeVectorMath")
    toward.operation = "SCALE"
    toward.inputs["Scale"].default_value = -1.0
    to_probe = nodes.new("ShaderNodeVectorTransform")
    to_probe.vector_type, to_probe.convert_from, to_probe.convert_to = "VECTOR", "WORLD", "OBJECT"
    texture = nodes.new("ShaderNodeTexEnvironment")
    texture.image = image
    texture.interpolation = "Linear"
    tint = nodes.new("ShaderNodeVectorMath")
    tint.operation = "MULTIPLY"
    tint.inputs[1].default_value = color
    emission = nodes.new("ShaderNodeEmission")
    emission.inputs["Strength"].default_value = intensity
    outside = nodes.new("ShaderNodeBsdfTransparent")
    mix = nodes.new("ShaderNodeMixShader")
    output = nodes.new("ShaderNodeOutputMaterial")
    links.new(geometry.outputs["Incoming"], toward.inputs[0])
    links.new(toward.outputs["Vector"], to_probe.inputs["Vector"])
    links.new(to_probe.outputs["Vector"], texture.inputs["Vector"])
    links.new(texture.outputs["Color"], tint.inputs[0])
    links.new(tint.outputs["Vector"], emission.inputs["Color"])
    links.new(geometry.outputs["Backfacing"], mix.inputs["Fac"])
    links.new(emission.outputs["Emission"], mix.inputs[1])
    links.new(outside.outputs["BSDF"], mix.inputs[2])
    links.new(mix.outputs["Shader"], output.inputs["Surface"])
    for column, node in enumerate((geometry, toward, to_probe, texture, tint, emission, mix, output)):
        node.location = (column * 220.0, 0.0)
    outside.location = (5 * 220.0, -200.0)
    return material


def _box_mesh(name: str, size: tuple) -> Any:
    half = [0.5 * value for value in size]
    vertices = [((x * 2 - 1) * half[0], (y * 2 - 1) * half[1], (z * 2 - 1) * half[2])
                for x in (0, 1) for y in (0, 1) for z in (0, 1)]
    mesh = bpy.data.meshes.new(name)
    mesh.from_pydata(vertices, [], _BOX_FACES)
    mesh.update()
    return mesh


def _world_aabb(obj: Any) -> tuple[np.ndarray, np.ndarray]:
    corners = np.array([tuple(obj.matrix_world @ mathutils.Vector(corner)) for corner in obj.bound_box])
    return corners.min(axis=0), corners.max(axis=0)


def remove_environment_probes(package_root: Any) -> None:
    """Remove the last run's boxes and give back the diffuse visibility and lamp MIS it took."""
    for obj in [package_root, *package_root.children_recursive]:
        if obj.get(PROP_ENV_PROBE_HID_DIFFUSE):
            obj.visible_diffuse = True
            del obj[PROP_ENV_PROBE_HID_DIFFUSE]
        if obj.get(PROP_ENV_PROBE_MIS_OFF):
            obj.data.cycles.use_multiple_importance_sampling = True
            del obj[PROP_ENV_PROBE_MIS_OFF]
    for obj in [o for o in package_root.children_recursive if o.get(PROP_ENV_PROBE_ID)]:
        mesh, materials = obj.data, [slot.material for slot in obj.material_slots]
        bpy.data.objects.remove(obj)
        if mesh is not None and mesh.users == 0:
            bpy.data.meshes.remove(mesh)
        for material in materials:
            if material is not None and material.users == 0:
                bpy.data.materials.remove(material)


class EnvironmentProbesMixin:
    """Baked environment probe boxes and the diffuse visibility of the rooms they fill."""

    def apply_environment_probes(self, package_root: Any = None, convention: str = ENV_PROBE_CUBE_CONVENTION) -> list[dict[str, Any]]:
        """Build the probe boxes of this package. Returns a report row for each probe."""
        package_root = package_root or self.package_root
        if package_root is None:
            return []
        remove_environment_probes(package_root)
        interiors = self.package.scene.interiors
        if not any(interior.environment_probes for interior in interiors):
            package_root.pop(PROP_ENV_PROBE_REPORT, None)
            return []
        view_layer = getattr(self.context, "view_layer", None)
        if view_layer is not None:
            view_layer.update()  # fresh matrix_world for anchors and meshes
        objects = [package_root, *package_root.children_recursive]
        rows: list[dict[str, Any]] = []
        boxes: list[tuple[np.ndarray, np.ndarray]] = []
        anchors: list[Any] = []
        for index, interior in enumerate(interiors):
            if not interior.environment_probes:
                continue
            anchor = self._interior_anchor(objects, index, interior)
            for probe in interior.environment_probes:
                row = {"name": probe.name, "interior": interior.name, "skip": epu.probe_skip_reason(probe)}
                rows.append(row)
                if row["skip"] is None and anchor is None:
                    row["skip"] = "container_anchor_missing"
                if row["skip"] is None:
                    path = self.package.resolve_path(probe.specular_cube)
                    if path is None or not path.is_file():
                        row["skip"] = "specular_cube_file_missing"
                if row["skip"] is not None:
                    continue
                if anchor not in anchors:
                    anchors.append(anchor)
                box = self._build_probe_box(anchor, _probe_key(index, probe), probe, path, convention)
                row["object"] = box.name
                world = anchor.matrix_world @ _probe_frame(probe)
                boxes.append(epu.box_world_aabb([list(r) for r in world], probe.box_size_m))
        hidden = self._hide_rooms_from_diffuse(anchors, boxes) if boxes else 0
        lamps = self._light_sample_lamps_only(anchors) if boxes else 0
        report = {
            "convention": convention,
            "boxes": len(boxes),
            "skipped": {row["name"]: row["skip"] for row in rows if row["skip"] is not None},
            "meshes_hidden_from_diffuse": hidden,
            "lamps_light_sampled_only": lamps,
        }
        package_root[PROP_ENV_PROBE_REPORT] = json.dumps(report, sort_keys=True)
        print(f"StarBreaker environment probes: {len(boxes)} baked fill boxes ({convention}), "
              f"{len(report['skipped'])} skipped, {hidden} meshes hidden from diffuse rays, "
              f"{lamps} lamps light-sampled only")
        return rows

    def _build_probe_box(self, anchor: Any, key: str, probe: Any, path: Path, convention: str) -> Any:
        image = _equirect_image(path, probe.specular_cube, convention)
        name = f"env_probe_{probe.name}"
        obj = bpy.data.objects.new(name, _box_mesh(name, probe.box_size_m))
        obj.data.materials.append(_fill_material(probe.name, image, tuple(probe.color), probe.intensity))
        collections = list(getattr(anchor, "users_collection", ()) or ()) or [self.collection]
        collections[0].objects.link(obj)
        obj.parent = anchor
        obj.matrix_parent_inverse.identity()
        obj.matrix_local = _probe_frame(probe)
        obj.display_type = "WIRE"
        obj.visible_camera = False
        obj.visible_shadow = False
        obj.visible_glossy = False
        obj.visible_transmission = False
        obj.visible_volume_scatter = False
        obj.visible_diffuse = True
        obj[PROP_ENV_PROBE_ID] = key
        obj[PROP_ENV_PROBE_SOURCE] = json.dumps({
            "specular_cube": probe.specular_cube, "diffuse_cube": probe.diffuse_cube,
            "box_size_m": list(probe.box_size_m), "intensity": probe.intensity, "color": list(probe.color),
            "attenuation_falloff_max": probe.attenuation_falloff_max, "convention": convention,
        }, sort_keys=True)
        obj[PROP_ENV_PROBE_STATES] = json.dumps(
            {"active_state": probe.active_state, "states": probe.raw.get("states") or {}}, sort_keys=True)
        return obj

    @staticmethod
    def _hide_rooms_from_diffuse(anchors: list[Any], boxes: list[tuple[np.ndarray, np.ndarray]]) -> int:
        """Hide from diffuse rays each mesh under a filled container that reaches a box."""
        hidden = 0
        for anchor in anchors:
            for obj in anchor.children_recursive:
                if obj.type != "MESH" or obj.get(PROP_ENV_PROBE_ID) or not obj.visible_diffuse:
                    continue
                low, high = _world_aabb(obj)
                if any(epu.aabbs_overlap(low, high, box_low, box_high) for box_low, box_high in boxes):
                    obj.visible_diffuse = False
                    obj[PROP_ENV_PROBE_HID_DIFFUSE] = True
                    hidden += 1
        return hidden

    @staticmethod
    def _light_sample_lamps_only(anchors: list[Any]) -> int:
        """Turn off MIS on each lamp under a filled container (a lamp shared by two objects
        is marked once; ``remove_environment_probes`` gives it back)."""
        changed = 0
        for anchor in anchors:
            for obj in anchor.children_recursive:
                if obj.type != "LIGHT" or not obj.data.cycles.use_multiple_importance_sampling:
                    continue
                obj.data.cycles.use_multiple_importance_sampling = False
                obj[PROP_ENV_PROBE_MIS_OFF] = True
                changed += 1
        return changed
