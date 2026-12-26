"""Run in Blender: the baked environment probe fill renders ``albedo · DiffuseCube(n) · intensity``.

``blender -b --factory-startup --python environment_probe_blender_probe.py -- <result.json>``

A synthetic interior (container turned 30° about Z, probe turned 90° about Y) holds a
closed room of a grey diffuse material and one probe whose box contains it. Cubes
(written here as ``dds_faces_stacked_y`` EXRs, visibly synthetic values): a uniform one,
and one whose +Z face alone is bright. The probe runs ``apply_environment_probes`` and
renders, in Cycles with no lamp, the room walls seen from the probe centre, against
``albedo · (1/π) ∫ cube · max(0, n·ω) dω · intensity · colour`` (``env_probe_utils``). It
also renders the wall under engine Ambient lights (their gain on the fill), checks that the room is hidden from diffuse rays, that a rerun leaks nothing, and that
a scene with no probe gives the room back. The fill is the Game match lighting mode: the
probe switches to Realistic and back and checks that each state comes back (WOR-1897). ``test_environment_probe_blender.py`` runs it.
"""

from __future__ import annotations

import json
import math
import sys
import tempfile
from pathlib import Path
from types import SimpleNamespace

import bpy
import numpy as np
from mathutils import Matrix, Vector

TESTS = Path(__file__).resolve().parent
sys.path[:0] = [str(TESTS.parent), str(TESTS)]

from starbreaker_addon.manifest import InteriorContainerRecord  # noqa: E402
from starbreaker_addon.runtime import env_probe_utils as epu  # noqa: E402
from starbreaker_addon.runtime.constants import (  # noqa: E402
    LIGHTING_MODE_GAME_MATCH, LIGHTING_MODE_ITEMS, LIGHTING_MODE_REALISTIC, PROP_ENV_PROBE_HID_DIFFUSE, PROP_ENV_PROBE_HID_GLOSSY,
    PROP_ENV_PROBE_ID, PROP_ENV_PROBE_MIS_OFF, PROP_ENV_PROBE_REPORT, PROP_ENV_PROBE_SOURCE,
    PROP_INTERIOR_INDEX, PROP_PACKAGE_ROOT,
    SCENE_AXIS_CONVERSION, SCENE_LIGHTING_MODE_DEFAULT, SCENE_LIGHTING_MODE_PROP,
)
from starbreaker_addon.runtime.importer.environment_probes import EnvironmentProbesMixin, _probe_frame  # noqa: E402
from starbreaker_addon.runtime.importer.fog_volumes import _diffuse_cube_image  # noqa: E402
from starbreaker_addon.runtime.importer.projected_decals import ProjectedDecalsMixin  # noqa: E402
from starbreaker_addon.runtime.importer.utils import _scene_container_matrix_to_blender  # noqa: E402

# Synthetic values (arbitrary, not game data).
ALBEDO = 0.5
INTENSITY = 2.0
COLOR = (1.0, 0.5, 1.0)
UNIFORM = (0.2, 0.1, 0.05)
BRIGHT, DIM = 0.4, 0.02
ROOM = (3.0, 3.5, 2.5)  # full edges, probe frame
BOX = (4.0, 4.5, 3.5)
CONTAINER = Matrix.Translation((2.0, -1.0, 0.5)) @ Matrix.Rotation(math.radians(30), 4, "Z")
PROBE_ROT = Matrix.Rotation(math.radians(90), 4, "Y").to_quaternion()
FACE = 8
TOLERANCE = 0.02  # relative
# Ambient lights: C = colour x intensity, one with every channel above 1, one below 1.
AMBIENT_INTENSITY = 2.0
AMBIENT_ABOVE = (1.5, 1.25, 2.0)
AMBIENT_BELOW = (0.3, 0.45, 0.2)


def write_cube(path: Path, faces: np.ndarray) -> None:
    """``(6, n, n, 3)`` faces as a stacked EXR (faces top to bottom; ``pixels`` is bottom row first)."""
    n = faces.shape[1]
    image = bpy.data.images.new(path.stem, n, 6 * n, alpha=False, float_buffer=True)
    image.colorspace_settings.name = "Linear Rec.709"
    rgba = np.ones((6 * n, n, 4), dtype=np.float32)
    rgba[..., :3] = faces.reshape(6 * n, n, 3)
    image.pixels.foreach_set(rgba[::-1].ravel())
    image.filepath_raw = str(path)
    image.file_format = "OPEN_EXR"
    image.save()
    bpy.data.images.remove(image)


def probe_record(cube: str, **override) -> dict:
    return {
        "name": "Probe_Synthetic", "entity_id": "synthetic-1", "position": [0.5, -0.25, 1.0],
        "rotation": [PROBE_ROT.w, PROBE_ROT.x, PROBE_ROT.y, PROBE_ROT.z], "box_size_m": list(BOX),
        "attenuation_falloff_max": 0.3, "active": True, "runtime": False, "active_state": "defaultState",
        "intensity": INTENSITY, "color": list(COLOR), "specular_multiplier": 1.0, "sort_priority": 0,
        "cubemap_source": f"Data/{cube}.dds", "specular_cube": f"Data/{cube}.exr", "diffuse_cube": None,
        "cube_layout": "dds_faces_stacked_y",
    } | override


# Second, larger probe of the overlap case (blended after the first: bigger box).
SECOND_ROT = (PROBE_ROT.to_matrix().to_4x4() @ Matrix.Rotation(math.radians(20), 4, "X")).to_quaternion()
SECOND = {"name": "Probe_Second", "entity_id": "synthetic-2", "position": [0.8, -0.05, 0.9],
          "rotation": [SECOND_ROT.w, SECOND_ROT.x, SECOND_ROT.y, SECOND_ROT.z], "box_size_m": [6.0, 7.0, 6.0],
          "intensity": 1.5, "color": [0.5, 1.0, 1.0], "specular_multiplier": 0.5}
FIRST = {"attenuation_falloff_max": 0.8, "specular_multiplier": 2.0}


def container_rows() -> list[list[float]]:
    return [list(column) for column in CONTAINER.transposed()]


class ProbeImporter(EnvironmentProbesMixin, ProjectedDecalsMixin):
    def __init__(self, root: Path, interiors: list[dict], package_root, collection) -> None:
        records = [InteriorContainerRecord.from_value(item) for item in interiors]
        self.package = SimpleNamespace(scene=SimpleNamespace(interiors=records), resolve_path=lambda rel: root / rel)
        self.context = bpy.context
        self.collection = collection
        self.package_root = package_root


def mirror_material() -> bpy.types.Material:
    material = bpy.data.materials.new("mirror")
    material.use_nodes = True
    nodes = material.node_tree.nodes
    nodes.clear()
    glossy = nodes.new("ShaderNodeBsdfGlossy")
    glossy.inputs["Color"].default_value = (1.0, 1.0, 1.0, 1.0)
    glossy.inputs["Roughness"].default_value = 0.0
    output = nodes.new("ShaderNodeOutputMaterial")
    material.node_tree.links.new(glossy.outputs["BSDF"], output.inputs["Surface"])
    return material


def veil_mesh(opacity: float) -> bpy.types.Mesh:
    """A 1 m quad: ``opacity`` black emission (absorbs, adds nothing), the rest Transparent BSDF."""
    mesh = bpy.data.meshes.new("veil")
    mesh.from_pydata([(-0.5, -0.5, 0), (0.5, -0.5, 0), (0.5, 0.5, 0), (-0.5, 0.5, 0)], [], [(0, 1, 2, 3)])
    material = bpy.data.materials.new("veil")
    material.use_nodes = True
    nodes, links = material.node_tree.nodes, material.node_tree.links
    nodes.clear()
    black = nodes.new("ShaderNodeEmission")
    black.inputs["Strength"].default_value = 0.0
    mix = nodes.new("ShaderNodeMixShader")
    mix.inputs["Fac"].default_value = opacity
    links.new(nodes.new("ShaderNodeBsdfTransparent").outputs["BSDF"], mix.inputs[1])
    links.new(black.outputs["Emission"], mix.inputs[2])
    output = nodes.new("ShaderNodeOutputMaterial")
    links.new(mix.outputs["Shader"], output.inputs["Surface"])
    mesh.materials.append(material)
    return mesh


def room_mesh() -> bpy.types.Mesh:
    hx, hy, hz = (0.5 * value for value in ROOM)
    verts = [(x * hx, y * hy, z * hz) for x in (-1, 1) for y in (-1, 1) for z in (-1, 1)]
    faces = [(0, 2, 3, 1), (4, 5, 7, 6), (0, 1, 5, 4), (2, 6, 7, 3), (0, 4, 6, 2), (1, 3, 7, 5)]  # inward
    mesh = bpy.data.meshes.new("room")
    mesh.from_pydata(verts, [], faces)
    material = bpy.data.materials.new("grey")
    material.use_nodes = True
    nodes = material.node_tree.nodes
    nodes.clear()
    diffuse = nodes.new("ShaderNodeBsdfDiffuse")
    diffuse.inputs["Color"].default_value = (ALBEDO, ALBEDO, ALBEDO, 1.0)
    output = nodes.new("ShaderNodeOutputMaterial")
    material.node_tree.links.new(diffuse.outputs["BSDF"], output.inputs["Surface"])
    mesh.materials.append(material)
    return mesh


def render_toward(scene, camera, origin: Vector, direction: Vector, out: Path) -> list[float]:
    camera.location = origin
    camera.rotation_mode = "QUATERNION"
    camera.rotation_quaternion = direction.to_track_quat("-Z", "Y")
    scene.render.filepath = str(out)
    bpy.ops.render.render(write_still=True)
    image = bpy.data.images.load(str(out), check_existing=False)
    pixels = np.array(image.pixels[:]).reshape(image.size[1], image.size[0], 4)
    bpy.data.images.remove(image)
    return [float(v) for v in pixels[..., :3].mean(axis=(0, 1))]


def lambert(faces: np.ndarray, normal) -> np.ndarray:
    dirs, solid = epu.cube_texel_directions(faces.shape[1])
    weight = np.maximum(dirs.reshape(-1, 3) @ np.asarray(normal, float), 0.0) * solid.reshape(-1)
    return (faces.reshape(-1, 3) * weight[:, None]).sum(0) / math.pi


def main() -> None:
    result_path = Path(sys.argv[sys.argv.index("--") + 1])
    checks, rows = [], []

    def check(name: str, ok: bool, detail: str = "") -> None:
        checks.append({"name": name, "ok": bool(ok), "detail": detail})

    for obj in list(bpy.data.objects):
        bpy.data.objects.remove(obj)
    scene = bpy.context.scene
    # The add-on is not registered here: the lighting mode setting is (WOR-1897).
    setattr(bpy.types.Scene, SCENE_LIGHTING_MODE_PROP,
            bpy.props.EnumProperty(items=LIGHTING_MODE_ITEMS, default=SCENE_LIGHTING_MODE_DEFAULT))
    setattr(scene, SCENE_LIGHTING_MODE_PROP, LIGHTING_MODE_GAME_MATCH)
    scene.render.engine = "CYCLES"
    scene.cycles.device = "CPU"
    scene.cycles.samples = 256
    scene.cycles.use_denoising = False  # measured pixel values, not a picture: the render rule's data exception
    scene.render.resolution_x = scene.render.resolution_y = 8
    scene.render.image_settings.file_format = "OPEN_EXR"
    scene.world.use_nodes = True
    scene.world.node_tree.nodes["Background"].inputs["Strength"].default_value = 0.0

    root = Path(tempfile.mkdtemp(prefix="sb_env_probe_"))
    (root / "Data").mkdir()
    uniform = np.broadcast_to(np.array(UNIFORM), (6, FACE, FACE, 3)).copy()
    upward = np.full((6, FACE, FACE, 3), DIM)
    upward[4] = BRIGHT
    write_cube(root / "Data" / "uniform.exr", uniform)
    write_cube(root / "Data" / "upward.exr", upward)

    collection = scene.collection
    package_root = bpy.data.objects.new("package", None)
    package_root[PROP_PACKAGE_ROOT] = True
    collection.objects.link(package_root)
    anchor = bpy.data.objects.new("interior_room_000", None)
    anchor[PROP_INTERIOR_INDEX] = 0
    anchor.parent = package_root
    anchor.matrix_local = _scene_container_matrix_to_blender(container_rows())
    collection.objects.link(anchor)
    camera = bpy.data.objects.new("camera", bpy.data.cameras.new("camera"))
    camera.data.angle = math.radians(10)
    collection.objects.link(camera)
    scene.camera = camera

    def interiors(cube: str | None) -> list[dict]:
        probes = [probe_record(cube)] if cube else []
        return [{"name": "room", "container_transform": container_rows(), "environment_probes": probes}]

    probe = InteriorContainerRecord.from_value(interiors("uniform")[0]).environment_probes[0]
    room = bpy.data.objects.new("room", room_mesh())
    room.parent = anchor
    room.matrix_local = _probe_frame(probe)
    collection.objects.link(room)
    lamp = bpy.data.objects.new("lamp", bpy.data.lights.new("lamp", "POINT"))
    lamp.data.energy = 0.0  # the light state the check reads, not the render
    lamp.parent = anchor
    collection.objects.link(lamp)
    bpy.context.view_layer.update()
    frame = room.matrix_world.to_3x3().normalized()
    centre = room.matrix_world.translation.copy()
    probe_z = frame @ Vector((0.0, 0.0, 1.0))

    # Uniform cube: every wall reads albedo · c · intensity · colour.
    importer = ProbeImporter(root, interiors("uniform"), package_root, collection)
    importer.apply_environment_probes(package_root)
    bpy.context.view_layer.update()
    boxes = [obj for obj in bpy.data.objects if obj.get(PROP_ENV_PROBE_ID)]
    check("one box", len(boxes) == 1, str([obj.name for obj in boxes]))
    check("room hidden from diffuse rays", not room.visible_diffuse and room.get(PROP_ENV_PROBE_HID_DIFFUSE))
    check("room hidden from glossy rays", not room.visible_glossy and room.get(PROP_ENV_PROBE_HID_GLOSSY))
    # A diffuse ray toward a lamp hits the box first: the lamp is light-sampled only.
    check("lamp MIS off", not lamp.data.cycles.use_multiple_importance_sampling and lamp.get(PROP_ENV_PROBE_MIS_OFF))
    report = json.loads(package_root[PROP_ENV_PROBE_REPORT])
    check("report", report["boxes"] == 1 and report["meshes_hidden_from_probe_rays"] == 1
          and report["lamps_light_sampled_only"] == 1, json.dumps(report))
    # Realistic (WOR-1897): no fill, the room and the lamp MIS come back; Game match builds it again.
    setattr(scene, SCENE_LIGHTING_MODE_PROP, LIGHTING_MODE_REALISTIC)
    importer.apply_environment_probes(package_root)
    check("realistic: no box", not [o for o in bpy.data.objects if o.get(PROP_ENV_PROBE_ID)])
    check("realistic: room visible to diffuse and glossy rays", room.visible_diffuse and room.visible_glossy
          and PROP_ENV_PROBE_HID_DIFFUSE not in room and PROP_ENV_PROBE_HID_GLOSSY not in room)
    check("realistic: lamp MIS on", lamp.data.cycles.use_multiple_importance_sampling and PROP_ENV_PROBE_MIS_OFF not in lamp)
    check("realistic: no report", PROP_ENV_PROBE_REPORT not in package_root)
    setattr(scene, SCENE_LIGHTING_MODE_PROP, LIGHTING_MODE_GAME_MATCH)
    importer.apply_environment_probes(package_root)
    bpy.context.view_layer.update()
    check("game match again: one box, room hidden, lamp MIS off",
          len([o for o in bpy.data.objects if o.get(PROP_ENV_PROBE_ID)]) == 1 and not room.visible_diffuse
          and not room.visible_glossy and not lamp.data.cycles.use_multiple_importance_sampling)
    boxes = [obj for obj in bpy.data.objects if obj.get(PROP_ENV_PROBE_ID)]
    if boxes:
        box_frame = boxes[0].matrix_world
        check("box in the probe frame", all(abs(a - b) < 1e-5 for ra, rb in zip(box_frame, room.matrix_world) for a, b in zip(ra, rb)))
    want = [ALBEDO * c * INTENSITY * k for c, k in zip(UNIFORM, COLOR)]
    for label, direction in (("probe -Y wall", frame @ Vector((0, -1, 0))), ("probe +Z wall", probe_z)):
        got = render_toward(scene, camera, centre, direction, root / f"u_{len(rows)}.exr")
        rows.append({"case": f"uniform {label}", "got": got, "want": want, "tolerance": TOLERANCE})

    # A camera ray that crossed a Transparent BSDF (a decal, an overlay) before the wall: the
    # wall's probe rays still see the fill (Cycles keeps the transparent count for the whole path).
    wall = frame @ Vector((0, -1, 0))
    for label, opacity in (("transparent plane", 0.0), ("50% alpha plane", 0.5)):
        veil = bpy.data.objects.new("veil", veil_mesh(opacity))
        veil.matrix_world = Matrix.Translation(centre + 0.4 * wall) @ wall.to_track_quat("Z", "Y").to_matrix().to_4x4()
        veil.visible_diffuse = veil.visible_glossy = veil.visible_shadow = False
        collection.objects.link(veil)
        got = render_toward(scene, camera, centre, wall, root / f"t_{len(rows)}.exr")
        bpy.data.objects.remove(veil)
        rows.append({"case": f"uniform probe -Y wall behind a {label}", "got": got,
                     "want": [(1.0 - opacity) * value for value in want], "tolerance": TOLERANCE})

    # Engine Ambient lights (WOR-1859) scale the fill at the wall point: one along the wall normal
    # with every channel of C above 1 (dirFactor = NdotL = 1, which 3/2 · saturate(ray · L) gives on
    # average over diffuse rays), one with C below 1 (no dirFactor), one out of reach of the box.
    to_scene = (anchor.matrix_world @ SCENE_AXIS_CONVERSION).inverted()
    wall_point = room.matrix_world @ Vector((0.0, -ROOM[1] / 2, 0.0))
    inward = room.matrix_world.to_3x3() @ Vector((0.0, 1.0, 0.0))
    side = room.matrix_world.to_3x3() @ Vector((1.0, 0.0, 0.0))
    ambient = [("Ambient_Normal", wall_point + 0.5 * inward, 1.5, AMBIENT_ABOVE),
               ("Ambient_Below", wall_point + 0.8 * side, 2.0, AMBIENT_BELOW),
               ("Ambient_Far", wall_point + 40.0 * inward, 2.0, AMBIENT_ABOVE)]
    lit = interiors("uniform")
    lit[0]["lights"] = [{"name": name, "light_type": "Ambient", "affects_objects": True, "radius": radius,
                         "position": list(to_scene @ where), "rotation": [1.0, 0.0, 0.0, 0.0], "active_state": "defaultState",
                         "states": {"defaultState": {"color": list(colour), "intensity_raw": AMBIENT_INTENSITY}}}
                        for name, where, radius, colour in ambient]
    ProbeImporter(root, lit, package_root, collection).apply_environment_probes(package_root)
    bpy.context.view_layer.update()
    report = json.loads(package_root[PROP_ENV_PROBE_REPORT])
    check("ambient lights that reach the box", report.get("ambient_lights") == {"Probe_Synthetic": ["Ambient_Normal", "Ambient_Below"]},
          json.dumps(report))
    gain = np.ones(3)
    for _, where, radius, colour in ambient:
        gain = gain * epu.ambient_light_gain([c * AMBIENT_INTENSITY for c in colour], radius, (where - wall_point).length, 1.0)
    camera.data.angle = math.radians(1)
    got = render_toward(scene, camera, centre, wall_point - centre, root / f"a_{len(rows)}.exr")
    camera.data.angle = math.radians(10)
    rows.append({"case": f"uniform probe -Y wall, Ambient lights (gain {', '.join(f'{g:.3f}' for g in gain)})", "got": got,
                 "want": [ALBEDO * c * INTENSITY * k * g for c, k, g in zip(UNIFORM, COLOR, gain)], "tolerance": TOLERANCE})

    # Bright +Z face (probe_axes): the probe -Z wall (normal +Z) is lit, the +Z wall is not.
    importer = ProbeImporter(root, interiors("upward"), package_root, collection)
    importer.apply_environment_probes(package_root, convention="probe_axes")
    bpy.context.view_layer.update()
    for label, direction, normal in (("probe -Z wall", -probe_z, (0, 0, 1)), ("probe +Z wall", probe_z, (0, 0, -1))):
        got = render_toward(scene, camera, centre, direction, root / f"d_{len(rows)}.exr")
        want = [ALBEDO * v * INTENSITY * k for v, k in zip(lambert(upward, normal), COLOR)]
        rows.append({"case": f"upward {label}", "got": got, "want": want, "tolerance": TOLERANCE})

    check("rerun leaks no box", len([o for o in bpy.data.objects if o.get(PROP_ENV_PROBE_ID)]) == 1)
    check("rerun leaks no material", len([m for m in bpy.data.materials if m.name.startswith("SB Env Probe Fill")]) == 1)
    images = [i.name for i in bpy.data.images if i.name.startswith("SB Env Probe ")]
    # One convention per cube here x (diffuse bake, specular bake); every one packed.
    check("two bakes per cube", len(images) == 4 and all(i.packed_file is not None for i in bpy.data.images if i.name in images), str(images))

    # Overlap, falloff and specular (probe_axes): the engine loop at each wall point.
    interior = {"name": "room", "container_transform": container_rows(),
                "environment_probes": [probe_record("uniform", **FIRST), probe_record("upward", **SECOND)]}
    importer = ProbeImporter(root, [interior], package_root, collection)
    importer.apply_environment_probes(package_root, convention="probe_axes")
    bpy.context.view_layer.update()
    report = json.loads(package_root[PROP_ENV_PROBE_REPORT])
    check("engine order: smaller box first", report["order"] == ["Probe_Synthetic", "Probe_Second"], json.dumps(report))
    records = InteriorContainerRecord.from_value(interior).environment_probes
    f1, f2 = _probe_frame(records[0]), _probe_frame(records[1])
    to_second = f2.inverted() @ f1
    camera.data.angle = math.radians(1)
    room_material = room.data.materials[0]
    for surface in ("diffuse", "mirror"):
        room.data.materials[0] = room_material if surface == "diffuse" else mirror_material()
        for label, point, normal in (("probe -Y wall", (0, -ROOM[1] / 2, 0), (0, 1, 0)),
                                     ("probe +Z wall", (0, 0, ROOM[2] / 2), (0, 0, -1))):
            point, normal = Vector(point), Vector(normal)
            c1 = np.array(point) / (np.array(records[0].box_size_m) / 2)
            c2 = np.array(to_second @ point) / (np.array(records[1].box_size_m) / 2)
            w1, w2 = epu.blend_weights([epu.probe_attenuation(c1, records[0].attenuation_falloff_max),
                                        epu.probe_attenuation(c2, records[1].attenuation_falloff_max)])
            n2 = np.array(to_second.to_3x3() @ normal)
            if surface == "diffuse":
                second = lambert(upward, n2)
                scale = (ALBEDO, ALBEDO)
            else:  # normal incidence: the mirror reflects the probe along the wall normal
                second = epu.sample_cube_nearest(upward, n2[None, :])[0]
                scale = (records[0].specular_multiplier, records[1].specular_multiplier)
            want = [scale[0] * float(w1) * u * records[0].intensity * k1 + scale[1] * float(w2) * v * records[1].intensity * k2
                    for u, v, k1, k2 in zip(UNIFORM, second, records[0].color, records[1].color)]
            got = render_toward(scene, camera, room.matrix_world @ Vector((0, 0, 0)),
                                room.matrix_world.to_3x3() @ (point.normalized()), root / f"o_{len(rows)}.exr")
            rows.append({"case": f"overlap {surface} {label} (w {float(w1):.3f}, {float(w2):.3f})",
                         "got": got, "want": want, "tolerance": TOLERANCE})
            if surface == "diffuse" and label == "probe -Y wall":
                wall_row = rows[-1]
    room.data.materials[0] = room_material
    check("overlap weights split", 0.05 < float(w1) < 0.95, f"{float(w1):.3f}")

    # A small box of another container between the -Y wall and the room (the wall point outside
    # it): rays from the wall meet it from outside, then (if it passes) the other boxes. The wall
    # reads the same; a guard on the path would leak those rays to the world.
    centre_q = PROBE_ROT @ Vector((0.0, -1.15, 0.0)) + Vector(probe_record("uniform")["position"])
    small = probe_record("upward", name="Probe_Small", entity_id="synthetic-3", position=list(centre_q),
                         box_size_m=[0.6, 0.6, 0.6], intensity=40.0)
    neighbour = bpy.data.objects.new("interior_neighbour_001", None)
    neighbour[PROP_INTERIOR_INDEX] = 1
    neighbour.parent = package_root
    neighbour.matrix_local = _scene_container_matrix_to_blender(container_rows())
    collection.objects.link(neighbour)
    second_interior = {"name": "neighbour", "container_transform": container_rows(), "environment_probes": [small]}
    ProbeImporter(root, [interior, second_interior], package_root, collection).apply_environment_probes(
        package_root, convention="probe_axes")
    bpy.context.view_layer.update()
    report = json.loads(package_root[PROP_ENV_PROBE_REPORT])
    check("three boxes, small first", report["boxes"] == 3 and report["order"][0] == "Probe_Small", json.dumps(report))
    got = render_toward(scene, camera, room.matrix_world @ Vector((0, 0, 0)),
                        room.matrix_world.to_3x3() @ Vector((0, -1, 0)), root / f"n_{len(rows)}.exr")
    rows.append({"case": "overlap diffuse probe -Y wall, another container's box in front", "got": got,
                 "want": wall_row["want"], "tolerance": TOLERANCE})

    # The same small box light-linked to another room (the area pass, WOR-1956): the wall point is
    # outside it, so it must pass the wall's rays on to the boxes that hold the point, not stop
    # them with an emission the wall does not receive (WOR-2121: the 400i bridge read 0.3x).
    small_box = next(o for o in bpy.data.objects if o.get(PROP_ENV_PROBE_ID) and "Probe_Small" in o.name)
    other_room = bpy.data.collections.new("SB Area synthetic other room")
    other_room.objects.link(bpy.data.objects.new("other_room_marker", None))
    small_box.light_linking.receiver_collection = other_room
    got = render_toward(scene, camera, room.matrix_world @ Vector((0, 0, 0)),
                        room.matrix_world.to_3x3() @ Vector((0, -1, 0)), root / f"l_{len(rows)}.exr")
    rows.append({"case": "overlap diffuse probe -Y wall, another room's box in front", "got": got,
                 "want": wall_row["want"], "tolerance": TOLERANCE})
    small_box.light_linking.receiver_collection = None

    # Two cubes with one file name in two folders (WOR-3880): each box has the bakes of its own cube.
    # A second run uses them again.
    for folder, faces in (("a", uniform), ("b", upward)):
        (root / "Data" / folder).mkdir()
        write_cube(root / "Data" / folder / "same.exr", faces)
    same_name = {"name": "room", "container_transform": container_rows(),
                 "environment_probes": [probe_record("a/same", **FIRST), probe_record("b/same", **SECOND)]}
    counts = []
    for _ in range(2):
        ProbeImporter(root, [same_name], package_root, collection).apply_environment_probes(package_root, convention="probe_axes")
        used = {}
        for box in (o for o in bpy.data.objects if o.get(PROP_ENV_PROBE_ID)):
            textures = [n.image for n in box.active_material.node_tree.nodes if n.type == "TEX_ENVIRONMENT"]
            own = json.loads(box[PROP_ENV_PROBE_SOURCE])["specular_cube"]
            used[own] = {json.loads(i[PROP_ENV_PROBE_SOURCE])["source"] for i in textures}
        every = {"Data/a/same.exr", "Data/b/same.exr"}
        check("same file name: each box samples both cubes", used == {source: every for source in every}, str(used))
        counts.append(sorted(i.name for i in bpy.data.images if "same" in i.name))
    check("same file name: two bakes for each cube, reused", len(counts[0]) == 4 and counts[0] == counts[1], str(counts))
    for image in (bpy.data.images[name] for name in counts[-1]):
        source = json.loads(image[PROP_ENV_PROBE_SOURCE])["source"]
        brightest = float(np.array(image.pixels[:]).reshape(-1, image.channels)[:, :3].max())
        want_max = max(UNIFORM) if source == "Data/a/same.exr" else BRIGHT
        check(f"same file name: {image.name} holds its own cube", abs(brightest - want_max) < 1e-3, f"{source}: {brightest}")
    # The fog pass bakes the diffuse cubes the same way.
    fog = [_diffuse_cube_image(root / source, source, "probe_axes") for source in sorted(every)]
    fog_max = [float(np.array(i.pixels[:]).reshape(-1, i.channels)[:, :3].max()) for i in fog]
    check("same file name: each fog bake holds its own cube",
          abs(fog_max[0] - max(UNIFORM)) < 1e-3 and abs(fog_max[1] - BRIGHT) < 1e-3, str(fog_max))
    check("same file name: the fog bakes are reused",
          [_diffuse_cube_image(root / source, source, "probe_axes") for source in sorted(every)] == fog)

    # No probe: the room is visible to diffuse rays again and the box is gone.
    ProbeImporter(root, interiors(None), package_root, collection).apply_environment_probes(package_root)
    check("no probe: box removed", not [o for o in bpy.data.objects if o.get(PROP_ENV_PROBE_ID)])
    check("no probe: room visible to diffuse rays", room.visible_diffuse and PROP_ENV_PROBE_HID_DIFFUSE not in room)
    check("no probe: lamp MIS back", lamp.data.cycles.use_multiple_importance_sampling and PROP_ENV_PROBE_MIS_OFF not in lamp)

    result_path.write_text(json.dumps({"blender": bpy.app.version_string, "checks": checks, "rows": rows}, indent=1))


if __name__ == "__main__":
    main()
