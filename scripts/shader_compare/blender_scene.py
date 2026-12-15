"""Blender helpers for the camera solve and its proof (runs inside Blender).

- ``use_camera(cam)``: create or move the scene camera to a ``Camera``.
- ``camera_from_object(obj, width, height)``: a Blender camera object as a
  ``Camera`` (a rough start placed by hand).
- ``render_passes(cam, scratch)``: world position, world face normal and
  coverage of the ship for every pixel, from Cycles with a per-slot material
  override that emits the value (1 sample, no bounces, a tiny pixel filter so values
  are not blended across edges). Returns numpy arrays (H,W,3), (H,W,3), (H,W).
- ``render_image(cam, path, samples)``: a Cycles render to a PNG (fixed seed), under
  the render rule (``blender_addon/starbreaker_addon/runtime/render_rule.py``, WOR-1986):
  GPU denoise on, 64 samples by default, more than 256 refused. ``render_passes`` keeps
  denoise off: its passes are data, and denoise would change their values.
- ``load_rgb(path)``: an image file as a float (H,W,3) array, row 0 at the
  top, values as stored in the file (no colour management).

Objects listed in ``hidden`` are left out of a render (for example the proof's
floor and wall planes, which are not ship).

The passes see through what the game draws blended (``see_through``: a
material of a blended shader family, ``SEE_THROUGH_FAMILIES``, or with an
authored opacity below 1; both read from what the add-on stores on a
refreshed material): its faces get a transparent material, so
the ship behind them is what the pass records. The game frame shows what is
behind a canopy, not the canopy's mesh edges (WOR-1605: on Hyun 6 the glass
edges pulled the solve 0.9 m off the centre line with 16 degrees of roll).
The override is per material slot, not the view layer's material override
(that would also replace the glass), so a mesh with glass and opaque faces
keeps its opaque faces.
"""
from __future__ import annotations

import importlib.util
import json
import math
from pathlib import Path

import bpy
import numpy as np

from .camera import Camera


def _load_render_rule():
    # By file: the module is bpy-free, but importing it through ``starbreaker_addon``
    # would run the whole add-on's imports.
    path = Path(__file__).resolve().parents[2] / "blender_addon" / "starbreaker_addon" / "runtime" / "render_rule.py"
    spec = importlib.util.spec_from_file_location("shader_compare_render_rule", path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


render_rule = _load_render_rule()

# Positions are emitted with an offset so every channel is positive.
POSITION_OFFSET = 10000.0
# Shader families the game draws blended over what is behind them (the
# exporter's ``shader_family``, stored on a refreshed material by the add-on).
# From the game's effects: GlassPBR blends with SrcBlend ONE / DestBlend
# INV_SRC1_COLOR, Hologram and Shield_Holo ONE / ONE (additive), HologramCIG
# ONE / InvSrcAlpha. On Hyun 6 the canopy's Hologram hex glow covered the
# window as much as the glass did.
SEE_THROUGH_FAMILIES = frozenset({"GlassPBR", "Hologram", "HologramCIG", "Shield_Holo"})
SHADER_FAMILY_PROP = "starbreaker_shader_family"
# The material's sidecar entry (JSON); its ``alpha_config.opacity`` is the
# authored MTL ``Opacity``. The engine draws a material with Opacity < 1 in
# the alpha-blended list (CryEngine ``IsTransparent``), whatever its family:
# on Hyun 6 an Illum glow card at 0.99 covered the canopy window.
SUBMATERIAL_JSON_PROP = "starbreaker_submaterial_json"
# Transparent surfaces a pass ray may cross (stacked interior and exterior panes).
TRANSPARENT_BOUNCES = 32


def see_through(material) -> bool:
    if material is None:
        return False
    if material.get(SHADER_FAMILY_PROP) in SEE_THROUGH_FAMILIES:
        return True
    record = material.get(SUBMATERIAL_JSON_PROP)
    if not record:
        return False
    opacity = (json.loads(record).get("alpha_config") or {}).get("opacity")
    return opacity is not None and opacity < 1.0


def use_camera(cam: Camera) -> bpy.types.Object:
    scene = bpy.context.scene
    obj = scene.camera
    if obj is None or obj.type != "CAMERA":
        data = bpy.data.cameras.new("shader_compare_camera")
        obj = bpy.data.objects.new("shader_compare_camera", data)
        scene.collection.objects.link(obj)
        scene.camera = obj
    obj.location = cam.location
    obj.rotation_mode = "XYZ"
    obj.rotation_euler = cam.rotation_euler
    obj.data.sensor_fit = "HORIZONTAL"
    obj.data.lens_unit = "FOV"
    obj.data.angle = math.radians(cam.fov_deg)
    obj.data.shift_x = obj.data.shift_y = 0.0
    obj.data.clip_start = 0.05
    obj.data.clip_end = 100000.0
    scene.render.resolution_x = cam.width
    scene.render.resolution_y = cam.height
    scene.render.resolution_percentage = 100
    scene.render.pixel_aspect_x = scene.render.pixel_aspect_y = 1.0
    return obj


def camera_from_object(obj, width: int, height: int) -> Camera:
    data = obj.data
    if data.type != "PERSP" or data.shift_x or data.shift_y:
        raise SystemExit(f"camera {obj.name}: needs a perspective camera without lens shift")
    fit = data.sensor_fit
    if fit == "AUTO":
        fit = "HORIZONTAL" if width >= height else "VERTICAL"
    sensor = data.sensor_height if fit == "VERTICAL" else data.sensor_width
    half = math.atan(sensor / (2.0 * data.lens))
    if fit == "VERTICAL":
        half = math.atan(math.tan(half) * width / height)
    m = obj.matrix_world.to_3x3().normalized()
    return Camera(list(obj.matrix_world.translation), list(m.to_euler("XYZ")), math.degrees(2 * half), width, height)


def load_rgb(path) -> np.ndarray:
    img = bpy.data.images.load(str(path), check_existing=False)
    try:
        w, h = img.size
        c = img.channels
        buf = np.empty(w * h * c, np.float32)
        img.pixels.foreach_get(buf)
    finally:
        bpy.data.images.remove(img)
    # Blender stores rows bottom-up.
    return buf.reshape(h, w, c)[::-1, :, :3].astype(np.float64) if c >= 3 else \
        np.repeat(buf.reshape(h, w, c)[::-1, :, :1], 3, axis=2).astype(np.float64)


def _load_rgba(path) -> np.ndarray:
    img = bpy.data.images.load(str(path), check_existing=False)
    try:
        w, h = img.size
        buf = np.empty(w * h * 4, np.float32)
        img.pixels.foreach_get(buf)
    finally:
        bpy.data.images.remove(img)
    return buf.reshape(h, w, 4)[::-1].astype(np.float64)


def _emission_override(kind: str) -> bpy.types.Material:
    name = f"shader_compare_{kind}"
    mat = bpy.data.materials.get(name)
    if mat is not None:
        return mat
    mat = bpy.data.materials.new(name)
    mat.use_nodes = True
    nt = mat.node_tree
    nt.nodes.clear()
    out = nt.nodes.new("ShaderNodeOutputMaterial")
    if kind == "transparent":
        clear = nt.nodes.new("ShaderNodeBsdfTransparent")
        clear.inputs["Color"].default_value = (1.0, 1.0, 1.0, 1.0)
        nt.links.new(clear.outputs[0], out.inputs["Surface"])
        return mat
    emit = nt.nodes.new("ShaderNodeEmission")
    geo = nt.nodes.new("ShaderNodeNewGeometry")
    emit.inputs["Strength"].default_value = 1.0
    if kind == "position":
        add = nt.nodes.new("ShaderNodeVectorMath")
        add.operation = "ADD"
        add.inputs[1].default_value = (POSITION_OFFSET,) * 3
        nt.links.new(geo.outputs["Position"], add.inputs[0])
        nt.links.new(add.outputs[0], emit.inputs["Color"])
    else:
        mad = nt.nodes.new("ShaderNodeVectorMath")
        mad.operation = "MULTIPLY_ADD"
        mad.inputs[1].default_value = (0.5,) * 3
        mad.inputs[2].default_value = (0.5,) * 3
        nt.links.new(geo.outputs["True Normal"], mad.inputs[0])
        nt.links.new(mad.outputs[0], emit.inputs["Color"])
    nt.links.new(emit.outputs[0], out.inputs["Surface"])
    return mat


def _hide(objs, state: bool) -> list:
    changed = []
    for o in objs:
        if o.hide_render != state:
            o.hide_render = state
            changed.append(o)
    return changed


def _slots_to_override(scene, hidden, slots: list) -> None:
    """Append (slot, kind, saved link, saved object-level material) for every slot drawn in the
    passes, switching each to an object-level link (a list the caller restores, even on a raise)."""
    skip = {o.name for o in hidden}
    for o in scene.objects:
        if o.name in skip or o.hide_render or o.type not in {"MESH", "CURVE", "SURFACE", "META", "FONT"}:
            continue
        if not o.material_slots:
            raise SystemExit(f"{o.name}: no material slot, so the passes cannot override its material")
        for slot in o.material_slots:
            kind = "transparent" if see_through(slot.material) else None
            link = slot.link
            slot.link = "OBJECT"
            slots.append((slot, kind, link, slot.material))


def _override_slots(slots, kind: str) -> None:
    emit = _emission_override(kind)
    clear = _emission_override("transparent")
    for slot, slot_kind, _, _ in slots:
        slot.material = clear if slot_kind == "transparent" else emit


def _restore_slots(slots) -> None:
    for slot, _, link, material in slots:
        slot.material = material
        slot.link = link


def render_passes(cam: Camera, scratch: Path, hidden=()) -> tuple[np.ndarray, np.ndarray, np.ndarray]:
    scene = bpy.context.scene
    use_camera(cam)
    saved = (scene.render.engine, scene.render.film_transparent, scene.view_settings.view_transform,
             scene.view_settings.look, scene.view_settings.exposure, scene.view_settings.gamma,
             scene.view_layers[0].material_override, scene.cycles.transparent_max_bounces)
    scene.render.engine = "CYCLES"
    cy = scene.cycles
    cy.samples = 1
    cy.use_adaptive_sampling = False
    cy.use_denoising = False
    cy.max_bounces = 0
    cy.transparent_max_bounces = TRANSPARENT_BOUNCES
    cy.filter_width = 0.01
    cy.seed = 0
    scene.render.use_persistent_data = True
    scene.render.film_transparent = True
    scene.view_settings.view_transform = "Standard"
    scene.view_settings.look = "None"
    scene.view_settings.exposure = 0.0
    scene.view_settings.gamma = 1.0
    settings = scene.render.image_settings
    settings.file_format = "OPEN_EXR"
    settings.color_depth = "32"
    settings.color_mode = "RGBA"
    lights = [o for o in scene.objects if o.type == "LIGHT"]
    unhidden = _hide(list(hidden) + lights, True)
    scene.view_layers[0].material_override = None
    out = {}
    slots = []
    try:
        _slots_to_override(scene, hidden, slots)
        for kind in ("position", "normal"):
            _override_slots(slots, kind)
            path = Path(scratch) / f"pass_{kind}.exr"
            scene.render.filepath = str(path)
            bpy.ops.render.render(write_still=True)
            out[kind] = _load_rgba(path)
    finally:
        _restore_slots(slots)
        _hide(unhidden, False)
        (scene.render.engine, scene.render.film_transparent, scene.view_settings.view_transform,
         scene.view_settings.look, scene.view_settings.exposure, scene.view_settings.gamma,
         scene.view_layers[0].material_override, scene.cycles.transparent_max_bounces) = saved
    alpha = out["position"][..., 3]
    position = out["position"][..., :3] - POSITION_OFFSET
    normal = out["normal"][..., :3] * 2.0 - 1.0
    return position, normal, alpha


def render_image(cam: Camera, path, samples: int = render_rule.DEFAULT_SAMPLES, hidden=()) -> None:
    """A Cycles render (fixed seed, so the same scene gives the same pixels), GPU denoise on."""
    samples = render_rule.check_samples(samples)
    scene = bpy.context.scene
    use_camera(cam)
    scene.render.engine = "CYCLES"
    cy = scene.cycles
    render_rule.apply_render_rule(cy, samples, bpy.context.preferences.addons["cycles"].preferences)
    cy.use_adaptive_sampling = False
    cy.max_bounces = 4
    cy.filter_width = 1.5
    cy.seed = 0
    scene.render.film_transparent = False
    settings = scene.render.image_settings
    settings.file_format = "PNG"
    settings.color_depth = "8"
    settings.color_mode = "RGB"
    unhidden = _hide(hidden, True)
    try:
        scene.render.filepath = str(path)
        bpy.ops.render.render(write_still=True)
    finally:
        _hide(unhidden, False)
