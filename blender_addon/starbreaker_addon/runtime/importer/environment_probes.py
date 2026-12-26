"""Baked environment probe fill for :class:`PackageImporter` (WOR-1825, WOR-1828; contract WOR-1823).

With GI off, the engine's indoor fill is its probe loop (``TiledLight_ProcessEnvProbe``):
diffuse ``albedo · DiffuseCube(n) · colour · w`` (``TiledLight_SampleDiffuseProbe_Default``)
and specular ``SpecCube(r, mip MAXMIP·(1−gloss)) · colour · specular_multiplier · w``
(``TiledLight_SampleSpecularProbe_Default``), with ``w`` the probe's weight at the shaded
point. The diffuse cube is the Lambert convolution of the specular cube
(``runtime/env_probe_utils.py``), so a diffuse ray that sees ``SpecularCube(ω) · colour ·
intensity`` gives Cycles the diffuse term for any material, and a glossy ray that sees it
gives the specular term (the BSDF lobe stands for the mip).

``apply_environment_probes`` runs at the end of an import and of each material refresh
(``package_ops``), and when the scene's lighting mode changes (``runtime/lighting_mode.py``). In
the Realistic mode (WOR-1897) it only removes the last run's fill. In Game match, for each ``interiors[].environment_probes[]`` record with a baked cube
(``env_probe_utils.probe_skip_reason``) it:

1. bakes the specular cube into two equirectangular float images in the probe frame, a small
   one for diffuse rays (``ENV_PROBE_EQUIRECT_SIZE``) and one at the cube's own size for glossy
   rays (packed into the file; reused while the source and the face convention stay the same);
2. builds a box object (``env_probe_<name>``) of the probe's ``box_size_m`` under the
   interior's container anchor, seen by diffuse and glossy rays only (camera, transmission,
   shadow and volume rays do not), its emission not light-sampled. Its material
   (``environment_probe_nodes``) rebuilds the ray origin and runs the engine loop there over
   every probe whose box overlaps it, in engine order (``env_probe_utils.probe_order_key``):
   the box-edge falloff (``attenuation_falloff_max``, ``MapCubeToSphere``) and the weights
   ``w_k = (1 − Σ w_j) · a_k`` between overlapping boxes, then multiplies by the gain of each
   engine Ambient light (any container) whose radius reaches the box (WOR-1859: the engine
   scales the probe term by them; they make no lamp). A box answers only a ray whose origin is
   in its own box and passes every other ray on (WOR-2121), so the box that answers holds the
   origin and its room link (step 4 of the area pass) is the origin's room;
3. hides from diffuse and glossy rays every mesh under an interior container whose world AABB
   reaches a box, and from diffuse rays every other mesh of the package whose AABB reaches a
   box (the seats, dashboard and loadout items sit beside the container, not under it, WOR-1974;
   the hull, WOR-2121), so those rays pass through the room and reach a box: that replaces Cycles' bounce and the
   reflections of the room with the cubes. Glossy rays still see the meshes beside the container
   (WOR-2041): the engine's screen-space reflection (``SSRRaytracePS``) shows them in the room's
   metal; hiding them took the Hyun deep-space cockpit from 0.72 to 0.60 of the game. The engine's
   probe term has no occlusion, so the hull (canopy glass, the shell around a bridge) must not
   stand between a room and its box either: kept, it left the 400i bridge console at 0.3x the
   game (WOR-2121). Hiding it once took a shadow-side exterior to 1.9x (WOR-1974), before the
   area pass linked each area-limited box to its room's meshes (WOR-1956): an exterior point
   now gets nothing from those boxes, and the 400i shadow side moved by -3% (the hull's own bounce).
   Shadow, camera and transmission rays still see the room. A probe with no cube (the
   hangar's run-time probe) builds nothing, so its room keeps the Cycles bounce;
4. turns off multiple importance sampling on the lamps under those containers: the BSDF half
   of MIS is a diffuse or glossy ray, which now meets the box before the lamp, so a lamp would
   lose that share of its light (lit surfaces fell to 0.6x of the game in WOR-1825's pose A).
   The engine's lamps are analytic, and light sampling alone is the same estimate.

A material that the exporter wrote in the file is taken as it is, with its images
(``game_match_table.py``, WOR-3858); steps 1 and 2 build only the others.

Each run removes the boxes and restores the visibility and lamp MIS of the last run first. The
package root holds the run's report (``starbreaker_env_probe_report``, with the engine order).

Side effects of hiding room meshes (step 3):

- An emissive mesh hidden from diffuse rays no longer lights diffuse surfaces (Cycles: a
  strength-10 emitter plane gave 2.05 on a floor with diffuse visibility on, 0.20 with it off;
  Blender 5.3, WOR-1825 review), and one hidden from glossy rays is no longer reflected. So glow
  panels and screens in a box light the room only through the cube (the emission gate keeps their
  glow off diffuse rays in any case, and shows it in a first reflection; WOR-1973, WOR-2041). That is
  close to the engine, where an emissive surface casts no light and its glow reaches other
  surfaces only as baked into the probe.
- The AABB test hides the whole mesh when any part of it reaches a box, and the hiding holds
  for every diffuse and glossy ray, also from surfaces outside every box. A room with no baked
  probe that shares such a mesh loses the bounce, occlusion and reflections it gave.

Not modelled:

- ``affects_this_area_only``: the engine limits such a probe to the pixels of its own clip
  volume (vis area, ``CalcClipVolumeBlendWeight``). The add-on has no clip volumes; the area pass
  (``importer/area_lights.py``, WOR-1956) light-links the box to the meshes whose centre is in the
  probe's room, so it no longer fills the hull or a neighbouring room. A box whose room is not
  resolved fills its whole box.
- ``global`` probes (``sizeParams.global``): the engine runs the global probe after every local
  one, with the weight they leave. The add-on orders it last and otherwise treats it as a box
  probe of its ``box_size_m``.
- The probe alpha (``attenuationParams.z``) and ``SkyIrradianceCorrection`` are taken as 1; the
  engine's ``EnvProbeGGXApprox`` Fresnel is the material's own in Cycles; ``box_projection``
  (parallax-corrected specular) is not read. Light-state switching of the probe intensity is not
  modelled (the states are kept on the box as JSON).
- The Ambient-light gain is built from each light's active state; switching the light state
  does not rebuild it (a material refresh does). The light's clip volume
  (``affects_this_area_only``) and a planar Ambient light's spot falloff are not modelled.
"""


from __future__ import annotations

import json
from pathlib import Path
from typing import Any

import bpy
import numpy as np
import mathutils

from .. import env_probe_utils as epu
from ..game_match_table import PROBES, stored_materials
from ..lighting_mode import is_game_match
from ..instance_glow import state_glow
from .light_power import affects_surfaces, is_ambient
from .environment_probe_nodes import build_fill_material
from ..constants import (
    ENV_PROBE_CUBE_CONVENTION,
    ENV_PROBE_EQUIRECT_SIZE,
    PROP_ENV_PROBE_HID_DIFFUSE,
    PROP_ENV_PROBE_HID_GLOSSY,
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


def _find_baked_image(source: str, convention: str, kind: str, size: Any = None) -> Any:
    """The bake of this cube that is in the file, by its tag: two cubes in two folders can have one
    file name (WOR-3880), and Blender then numbers the second image. ``size`` None takes any size."""
    want = {"source": source, "convention": convention, "kind": kind}
    if size is not None:
        want["size"] = list(size)
    for image in bpy.data.images:
        tag = json.loads(image.get(PROP_ENV_PROBE_SOURCE) or "{}")
        if tag and all(tag.get(key) == value for key, value in want.items()):
            return image
    return None


def _bake_image(faces: np.ndarray, source: str, convention: str, kind: str, size: Any) -> Any:
    """A new packed bake. No other image is removed: a probe can still use it, and Blender does not
    save an image with no user."""
    width, height = size
    tag = {"source": source, "convention": convention, "kind": kind, "size": [width, height]}
    return _packed_image(f"{ENV_PROBE_IMAGE_PREFIX}{Path(source).stem} {convention} {kind}",
                         epu.cube_to_equirect(faces, width, height, convention), json.dumps(tag, sort_keys=True))


def _equirect_images(path: Path, source: str, convention: str) -> tuple[Any, Any]:
    """The diffuse-ray bake (``ENV_PROBE_EQUIRECT_SIZE``) and the glossy-ray bake (the cube's own
    resolution, ``4n × 2n``) of one cube, reused while the source and the convention match."""
    diffuse = _find_baked_image(source, convention, "diffuse", ENV_PROBE_EQUIRECT_SIZE)
    specular = _find_baked_image(source, convention, "specular")
    if diffuse is None or specular is None:
        faces = _read_stacked_cube(path)
        edge = faces.shape[1]
        diffuse = diffuse if diffuse is not None else _bake_image(faces, source, convention, "diffuse", ENV_PROBE_EQUIRECT_SIZE)
        specular = specular if specular is not None else _bake_image(faces, source, convention, "specular", (4 * edge, 2 * edge))
    return diffuse, specular


def _packed_image(name: str, equirect: np.ndarray, tag: str) -> Any:
    height, width = equirect.shape[:2]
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
        if obj.get(PROP_ENV_PROBE_HID_GLOSSY):
            obj.visible_glossy = True
            del obj[PROP_ENV_PROBE_HID_GLOSSY]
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
        if not is_game_match(self.context) or not any(interior.environment_probes for interior in interiors):
            # Realistic lighting (WOR-1897): no fill, the rooms keep the Cycles bounce and reflections.
            package_root.pop(PROP_ENV_PROBE_REPORT, None)
            return []
        view_layer = getattr(self.context, "view_layer", None)
        if view_layer is not None:
            view_layer.update()  # fresh matrix_world for anchors and meshes
        objects = [package_root, *package_root.children_recursive]
        rows: list[dict[str, Any]] = []
        baked: list[dict[str, Any]] = []
        ambient = self._ambient_lights(objects, interiors)
        stored = {} if convention != ENV_PROBE_CUBE_CONVENTION else stored_materials(
            package_root, PROBES, lambda index: self._anchor_at(objects, interiors, index))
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
                frame = _probe_frame(probe)
                world = anchor.matrix_world @ frame
                baked.append({
                    "row": row, "probe": probe, "anchor": anchor, "key": _probe_key(index, probe), "frame": frame, "world": world,
                    "aabb": epu.box_world_aabb([list(r) for r in world], probe.box_size_m),
                    "path": path,
                })
        baked.sort(key=lambda item: epu.probe_order_key(item["probe"]))
        for item in baked:
            lights = [light for light in ambient if epu.ambient_light_reaches_box(light["position"], light["radius"], *item["aabb"])]
            item["row"]["object"] = self._build_probe_box(item, baked, convention, lights, stored.get(item["key"])).name
            item["row"]["ambient_lights"] = [light["name"] for light in lights]
        anchors = list(dict.fromkeys(item["anchor"] for item in baked))
        boxes = [item["aabb"] for item in baked]
        hidden = self._hide_rooms_from_probe_rays(anchors, objects, boxes) if boxes else 0
        lamps = self._light_sample_lamps_only(anchors) if boxes else 0
        report = {
            "convention": convention,
            "boxes": len(boxes),
            "order": [item["probe"].name for item in baked],
            "skipped": {row["name"]: row["skip"] for row in rows if row["skip"] is not None},
            "meshes_hidden_from_probe_rays": hidden,
            "lamps_light_sampled_only": lamps,
            "ambient_lights": {item["probe"].name: item["row"]["ambient_lights"] for item in baked},
        }
        package_root[PROP_ENV_PROBE_REPORT] = json.dumps(report, sort_keys=True)
        print(f"StarBreaker environment probes: {len(boxes)} baked fill boxes ({convention}), "
              f"{len(report['skipped'])} skipped, {hidden} meshes hidden from diffuse and glossy rays, "
              f"{lamps} lamps light-sampled only, {len(ambient)} Ambient lights")
        return rows

    def _anchor_at(self, objects: list[Any], interiors: list[Any], index: int) -> Any:
        return self._interior_anchor(objects, index, interiors[index]) if index < len(interiors) else None

    def _ambient_lights(self, objects: list[Any], interiors: list[Any]) -> list[dict[str, Any]]:
        """The engine Ambient lights of every container, in world space, with their active
        state's ``C`` (colour × ``intensity_raw``). A light with ``affects_objects = false``, an
        unknown state, or no container anchor is left out (it changes no surface)."""
        lights = []
        for index, interior in enumerate(interiors):
            records = [light for light in interior.lights if is_ambient(light.raw) and affects_surfaces(light.raw)]
            anchor = self._interior_anchor(objects, index, interior) if records else None
            if anchor is None:
                continue
            for light in records:
                states = light.raw.get("states") or {}
                colour = state_glow(states.get(light.active_state))
                if colour is None or not light.radius:
                    continue
                position = anchor.matrix_world @ SCENE_AXIS_CONVERSION @ mathutils.Vector(light.position)
                lights.append({"name": light.name, "position": tuple(position), "radius": light.radius, "colour": colour})
        return lights

    def _build_probe_box(self, item: dict[str, Any], baked: list[dict[str, Any]], convention: str,
                         ambient: list[dict[str, Any]], material: Any = None) -> Any:
        """The box of one probe. ``material`` is the finished one of the file; without it one is built.
        The material blends every probe whose box overlaps it (any container: the frames meet in
        world space), in the engine order of ``baked``, times the gains of the Ambient lights that
        reach it (``ambient``)."""
        probe, anchor, frame = item["probe"], item["anchor"], item["frame"]
        blended = [other for other in baked if epu.aabbs_overlap(*item["aabb"], *other["aabb"])]
        name = f"env_probe_{probe.name}"
        obj = bpy.data.objects.new(name, _box_mesh(name, probe.box_size_m))
        obj.data.materials.append(material or self._build_probe_material(item, blended, convention, ambient))
        collections = list(getattr(anchor, "users_collection", ()) or ()) or [self.collection]
        collections[0].objects.link(obj)
        obj.parent = anchor
        obj.matrix_parent_inverse.identity()
        obj.matrix_local = frame
        obj.display_type = "WIRE"
        obj.visible_camera = False
        obj.visible_shadow = False
        obj.visible_transmission = False
        obj.visible_volume_scatter = False
        obj.visible_diffuse = True
        obj.visible_glossy = True
        obj[PROP_ENV_PROBE_ID] = item["key"]
        obj[PROP_ENV_PROBE_SOURCE] = json.dumps({
            "specular_cube": probe.specular_cube, "diffuse_cube": probe.diffuse_cube,
            "box_size_m": list(probe.box_size_m), "intensity": probe.intensity, "color": list(probe.color),
            "attenuation_falloff_max": probe.attenuation_falloff_max, "sort_priority": probe.sort_priority,
            "specular_multiplier": probe.specular_multiplier, "convention": convention,
            "blended": len(blended), "ambient_lights": [light["name"] for light in ambient],
            "affects_this_area_only": bool(probe.raw.get("affects_this_area_only")),
        }, sort_keys=True)
        obj[PROP_ENV_PROBE_STATES] = json.dumps(
            {"active_state": probe.active_state, "states": probe.raw.get("states") or {}}, sort_keys=True)
        return obj

    @staticmethod
    def _build_probe_material(item: dict[str, Any], blended: list[dict[str, Any]], convention: str,
                              ambient: list[dict[str, Any]]) -> Any:
        entries = []
        for other in blended:
            probe = other["probe"]
            diffuse_image, specular_image = _equirect_images(other["path"], probe.specular_cube, convention)
            entries.append({
                "local": None if other is item else other["world"].inverted() @ item["world"],
                "half": [0.5 * value for value in probe.box_size_m],
                "falloff_max": probe.attenuation_falloff_max,
                "color": tuple(probe.color), "intensity": probe.intensity,
                "specular_multiplier": probe.specular_multiplier,
                "diffuse_image": diffuse_image, "specular_image": specular_image,
            })
        material = bpy.data.materials.new(f"{ENV_PROBE_MATERIAL_PREFIX}{item['probe'].name}")
        return build_fill_material(material, entries, ambient)

    @staticmethod
    def _hide_rooms_from_probe_rays(anchors: list[Any], objects: list[Any], boxes: list[tuple[np.ndarray, np.ndarray]]) -> int:
        """Hide from diffuse and glossy rays each mesh under a filled container that reaches a
        box, and from diffuse rays each other package mesh that reaches one (WOR-1974: the
        seats and loadout items sit beside the container; WOR-2121: the hull, which
        stood between a room and its box; WOR-2041: glossy rays still see them, as the engine's screen-space reflection
        does). Only the visibility it changes is marked and given back."""
        rooms = {obj for anchor in anchors for obj in anchor.children_recursive}
        hidden = 0
        for obj in objects:
            in_room = obj in rooms
            if obj.type != "MESH" or obj.get(PROP_ENV_PROBE_ID) or not (obj.visible_diffuse or (in_room and obj.visible_glossy)):
                continue
            low, high = _world_aabb(obj)
            if not any(epu.aabbs_overlap(low, high, box_low, box_high) for box_low, box_high in boxes):
                continue
            if obj.visible_diffuse:
                obj.visible_diffuse = False
                obj[PROP_ENV_PROBE_HID_DIFFUSE] = True
            if in_room and obj.visible_glossy:
                obj.visible_glossy = False
                obj[PROP_ENV_PROBE_HID_GLOSSY] = True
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
