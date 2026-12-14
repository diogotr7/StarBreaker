"""Run in Blender: the baked environment probe fill renders ``albedo · DiffuseCube(n) · intensity``.

``blender -b --factory-startup --python environment_probe_blender_probe.py -- <result.json>``

A synthetic interior (container turned 30° about Z, probe turned 90° about Y) holds a
closed room of a grey diffuse material and one probe whose box contains it. Cubes
(written here as ``dds_faces_stacked_y`` EXRs, visibly synthetic values): a uniform one,
and one whose +Z face alone is bright. The probe runs ``apply_environment_probes`` and
renders, in Cycles with no lamp, the room walls seen from the probe centre, against
``albedo · (1/π) ∫ cube · max(0, n·ω) dω · intensity · colour`` (``env_probe_utils``). It
also checks that the room is hidden from diffuse rays, that a rerun leaks nothing, and that
a scene with no probe gives the room back. ``test_environment_probe_blender.py`` runs it.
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
    PROP_ENV_PROBE_HID_DIFFUSE, PROP_ENV_PROBE_ID, PROP_ENV_PROBE_MIS_OFF, PROP_ENV_PROBE_REPORT, PROP_INTERIOR_INDEX, PROP_PACKAGE_ROOT,
)
from starbreaker_addon.runtime.importer.environment_probes import EnvironmentProbesMixin, _probe_frame  # noqa: E402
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


def probe_record(cube: str) -> dict:
    return {
        "name": "Probe_Synthetic", "entity_id": "synthetic-1", "position": [0.5, -0.25, 1.0],
        "rotation": [PROBE_ROT.w, PROBE_ROT.x, PROBE_ROT.y, PROBE_ROT.z], "box_size_m": list(BOX),
        "attenuation_falloff_max": 0.3, "active": True, "runtime": False, "active_state": "defaultState",
        "intensity": INTENSITY, "color": list(COLOR), "specular_multiplier": 1.0,
        "cubemap_source": f"Data/{cube}.dds", "specular_cube": f"Data/{cube}.exr", "diffuse_cube": None,
        "cube_layout": "dds_faces_stacked_y",
    }


def container_rows() -> list[list[float]]:
    return [list(column) for column in CONTAINER.transposed()]


class ProbeImporter(EnvironmentProbesMixin, ProjectedDecalsMixin):
    def __init__(self, root: Path, interiors: list[dict], package_root, collection) -> None:
        records = [InteriorContainerRecord.from_value(item) for item in interiors]
        self.package = SimpleNamespace(scene=SimpleNamespace(interiors=records), resolve_path=lambda rel: root / rel)
        self.context = bpy.context
        self.collection = collection
        self.package_root = package_root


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
    scene.render.engine = "CYCLES"
    scene.cycles.device = "CPU"
    scene.cycles.samples = 256
    scene.cycles.use_denoising = False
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
    # A diffuse ray toward a lamp hits the box first: the lamp is light-sampled only.
    check("lamp MIS off", not lamp.data.cycles.use_multiple_importance_sampling and lamp.get(PROP_ENV_PROBE_MIS_OFF))
    report = json.loads(package_root[PROP_ENV_PROBE_REPORT])
    check("report", report["boxes"] == 1 and report["meshes_hidden_from_diffuse"] == 1
          and report["lamps_light_sampled_only"] == 1, json.dumps(report))
    if boxes:
        box_frame = boxes[0].matrix_world
        check("box in the probe frame", all(abs(a - b) < 1e-5 for ra, rb in zip(box_frame, room.matrix_world) for a, b in zip(ra, rb)))
    want = [ALBEDO * c * INTENSITY * k for c, k in zip(UNIFORM, COLOR)]
    for label, direction in (("probe -Y wall", frame @ Vector((0, -1, 0))), ("probe +Z wall", probe_z)):
        got = render_toward(scene, camera, centre, direction, root / f"u_{len(rows)}.exr")
        rows.append({"case": f"uniform {label}", "got": got, "want": want, "tolerance": TOLERANCE})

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
    check("one image per cube", len(images) == 2 and all(i.packed_file is not None for i in bpy.data.images if i.name in images), str(images))

    # No probe: the room is visible to diffuse rays again and the box is gone.
    ProbeImporter(root, interiors(None), package_root, collection).apply_environment_probes(package_root)
    check("no probe: box removed", not [o for o in bpy.data.objects if o.get(PROP_ENV_PROBE_ID)])
    check("no probe: room visible to diffuse rays", room.visible_diffuse and PROP_ENV_PROBE_HID_DIFFUSE not in room)
    check("no probe: lamp MIS back", lamp.data.cycles.use_multiple_importance_sampling and PROP_ENV_PROBE_MIS_OFF not in lamp)

    result_path.write_text(json.dumps({"blender": bpy.app.version_string, "checks": checks, "rows": rows}, indent=1))


main()
