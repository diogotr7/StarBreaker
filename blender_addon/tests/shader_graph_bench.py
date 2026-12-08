"""Run in Blender: build time, Cycles time for each sample and file size of one package.

Two modes, each in its own Blender session:

    blender -b --factory-startup --python blender_addon/tests/shader_graph_bench.py -- \
        prepare <scene.json> <base.blend>
    blender -b --factory-startup --python blender_addon/tests/shader_graph_bench.py -- \
        bench <base.blend> <result.json> [--source translated|hand_port] [--parallax on|off] \
        [--family <shader family>] [--save <out.blend>] [--samples 32,288] [--no-render] [--device gpu|cpu]

``prepare`` imports the package one time and saves it with no materials and no node
groups: the meshes, the lights and the objects only. Its result (``<base>.json``) has the
size of that file.

``bench`` opens the base file, so each measurement starts in a new session with the same
scene. One method for the shader translator's speed targets (plan section 3.8):

- ``first_build_s``: Refresh Materials, the first material build of the session.
- ``later_build_s``: Refresh Materials again, when the node groups exist.
- ``ms_per_sample``: Cycles on the GPU, 1280 x 720, world light only, persistent data, an
  exterior camera on a fixed direction that frames all meshes. One warm-up render, then two
  sample counts; the time difference divided by the sample difference removes the scene
  setup. The lower of two runs each.
- ``blend_mb`` / ``blend_compressed_mb``: the saved file, without and with compression.
  The material data is this size minus the size of the base file.
- ``--device cpu``: Cycles on the CPU (when another program holds the GPU's memory).
- ``--family F``: only the materials of shader family F use their translation; all others
  use the hand port. This gives the cost of one family.
"""

from __future__ import annotations

import json
import math
import os
import sys
import time
from pathlib import Path

import bpy
from mathutils import Vector

ADDON_PARENT = Path(__file__).resolve().parents[1]
PACKAGE_ROOT_PROP = "starbreaker_package_root"


def parse_args() -> dict:
    argv = sys.argv[sys.argv.index("--") + 1 :] if "--" in sys.argv else []
    if len(argv) < 3 or argv[0] not in ("prepare", "bench"):
        raise SystemExit(__doc__)
    opts = {"mode": argv[0], "input": argv[1], "output": argv[2], "source": "translated", "parallax": "on",
            "family": None, "save": None, "samples": "32,288", "render": True, "device": "gpu"}
    rest = iter(argv[3:])
    for flag in rest:
        if flag == "--no-render":
            opts["render"] = False
        elif flag.startswith("--") and flag[2:] in opts:
            opts[flag[2:]] = next(rest)
        else:
            raise SystemExit(f"unknown argument {flag}")
    return opts


PATH_PROPS = ("starbreaker_scene_path", "starbreaker_export_root")


def make_paths_relative(folder: Path) -> None:
    """Make image paths and the package path properties relative to ``folder``.

    Other users (the owner) open the bench files and cannot read this user's home folder:
    an absolute path gives magenta textures (WOR-829). The add-on finds a relative
    scene path from the .blend folder and its parents.
    """
    for img in bpy.data.images:
        if img.filepath and not img.filepath.startswith("//") and os.path.isabs(img.filepath):
            img.filepath = bpy.path.relpath(img.filepath, start=str(folder))
    for ids in (bpy.data.objects, bpy.data.scenes, bpy.data.collections):
        for idb in ids:
            for key in PATH_PROPS:
                value = idb.get(key)
                if isinstance(value, str) and os.path.isabs(value):
                    idb[key] = os.path.relpath(value, folder)


def save_sizes(path: Path) -> dict:
    make_paths_relative(path.resolve().parent)
    bpy.context.preferences.filepaths.save_version = 0
    bpy.ops.wm.save_as_mainfile(filepath=str(path), compress=False, copy=True, relative_remap=False)
    plain = path.stat().st_size / 1e6
    bpy.ops.wm.save_as_mainfile(filepath=str(path), compress=True, copy=True, relative_remap=False)
    return {"blend_mb": plain, "blend_compressed_mb": path.stat().st_size / 1e6}


def enable_gpu() -> str:
    prefs = bpy.context.preferences.addons["cycles"].preferences
    for kind in ("OPTIX", "CUDA"):
        try:
            prefs.compute_device_type = kind
        except TypeError:
            continue
        prefs.get_devices()
        if any(d.type == kind for d in prefs.devices):
            for d in prefs.devices:
                d.use = d.type == kind
            return kind
    return "CPU"


def frame_camera(scene: bpy.types.Scene) -> None:
    points = []
    for obj in scene.objects:
        if obj.type == "MESH" and obj.visible_get():
            points.extend(obj.matrix_world @ Vector(c) for c in obj.bound_box)
    lo = Vector(min(p[i] for p in points) for i in range(3))
    hi = Vector(max(p[i] for p in points) for i in range(3))
    centre, radius = (lo + hi) / 2, (hi - lo).length / 2
    direction = Vector((1.0, -1.4, 0.8)).normalized()
    cam_data = bpy.data.cameras.new("bench_camera")
    cam_data.lens = 50
    cam = bpy.data.objects.new("bench_camera", cam_data)
    scene.collection.objects.link(cam)
    cam.location = centre + direction * (radius / math.sin(min(cam_data.angle / 2, math.radians(40))) * 1.05)
    cam.rotation_euler = (centre - cam.location).to_track_quat("-Z", "Y").to_euler()
    cam_data.clip_end = max(1000.0, radius * 10)
    scene.camera = cam


def render_once(scene: bpy.types.Scene, picture: Path) -> float:
    # With persistent data, Blender 5.3 gives the last result again, with no render, when
    # nothing but the sample count changed. A new output path makes it render.
    scene.render.filepath = str(picture)
    start = time.perf_counter()
    bpy.ops.render.render(write_still=True)
    return time.perf_counter() - start


def render_seconds(scene: bpy.types.Scene, samples: int, pictures: Path) -> float:
    scene.cycles.samples = samples
    return min(render_once(scene, pictures / f"bench_{samples}_{run}.png") for run in range(2))


def measure_render(scene: bpy.types.Scene, samples: str, pictures: Path, device: str = "gpu") -> dict:
    out = {"device": enable_gpu() if device == "gpu" else "CPU"}
    scene.render.engine = "CYCLES"
    scene.cycles.device = "GPU" if out["device"] != "CPU" else "CPU"
    scene.render.resolution_x, scene.render.resolution_y, scene.render.resolution_percentage = 1280, 720, 100
    scene.render.use_persistent_data = True
    scene.cycles.use_adaptive_sampling = False
    scene.cycles.use_denoising = False
    for obj in scene.objects:
        if obj.type == "LIGHT":
            obj.hide_render = True
    frame_camera(scene)
    scene.cycles.samples = 1
    render_once(scene, pictures / "bench_warm_up.png")  # kernels, BVH, images
    low, high = (int(s) for s in samples.split(","))
    t_low, t_high = render_seconds(scene, low, pictures), render_seconds(scene, high, pictures)
    out["render_s"] = {str(low): t_low, str(high): t_high}
    out["ms_per_sample"] = (t_high - t_low) / (high - low) * 1000
    return out


def built_materials() -> dict[str, dict[str, int]]:
    built: dict[str, dict[str, int]] = {}
    for mat in bpy.data.materials:
        fam = str(mat.get("starbreaker_shader_family", "") or "")
        if fam and mat.users:
            src = str(mat.get("starbreaker_material_source", "") or "") or "hand_port"
            built.setdefault(fam, {}).setdefault(src, 0)
            built[fam][src] += 1
    return built


def strip_materials() -> None:
    """Remove all materials and node groups, and keep the meshes' material slots.

    Do not call ``Mesh.materials.clear()``: it also deletes the face attribute
    ``material_index``, so after Refresh Materials every face uses slot 0.
    Removing a material only empties the slots that used it.
    """
    for mat in list(bpy.data.materials):
        bpy.data.materials.remove(mat)
    for group in list(bpy.data.node_groups):
        bpy.data.node_groups.remove(group)


def prepare(opts: dict) -> dict:
    from starbreaker_addon.runtime import package_ops

    start = time.perf_counter()
    package_ops.import_package(bpy.context, opts["input"])
    result = {"import_s": time.perf_counter() - start}
    strip_materials()
    bpy.data.orphans_purge(do_local_ids=True, do_linked_ids=True, do_recursive=True)
    result.update(save_sizes(Path(opts["output"])))
    return result


def bench(opts: dict) -> dict:
    from starbreaker_addon.runtime import package_ops
    from starbreaker_addon.runtime.constants import (
        MATERIAL_SOURCE_HAND_PORT,
        MATERIAL_SOURCE_TRANSLATED,
        SCENE_MATERIAL_SOURCE_PROP,
        SCENE_TRANSLATED_PARALLAX_PROP,
    )
    from starbreaker_addon.runtime.importer import PackageImporter

    scene = bpy.context.scene
    source = MATERIAL_SOURCE_HAND_PORT if opts["source"] == "hand_port" else MATERIAL_SOURCE_TRANSLATED
    setattr(scene, SCENE_MATERIAL_SOURCE_PROP, source)
    setattr(scene, SCENE_TRANSLATED_PARALLAX_PROP, opts["parallax"] == "on")
    if opts["family"]:
        family = opts["family"]
        original = PackageImporter._translation_for

        def only_family(self, material_name, submaterial, palette):
            if submaterial.shader_family != family:
                return None
            return original(self, material_name, submaterial, palette)

        PackageImporter._translation_for = only_family

    roots = [obj for obj in bpy.data.objects if obj.get(PACKAGE_ROOT_PROP)]
    result: dict = {}
    for key in ("first_build_s", "later_build_s"):
        start = time.perf_counter()
        for root in roots:
            package_ops.refresh_materials_for_package_root(bpy.context, root)
        result[key] = time.perf_counter() - start
    result["materials"] = built_materials()
    if opts["render"]:
        result.update(measure_render(scene, opts["samples"], Path(opts["output"]).resolve().parent, opts["device"]))
    if opts["save"]:
        result.update(save_sizes(Path(opts["save"])))
    return result


def main() -> None:
    opts = parse_args()
    sys.path.insert(0, str(ADDON_PARENT))
    import starbreaker_addon

    starbreaker_addon.register()
    if opts["mode"] == "bench":
        bpy.ops.wm.open_mainfile(filepath=opts["input"], load_ui=False)
        result_path = Path(opts["output"])
        result = bench(opts)
    else:
        result_path = Path(opts["output"]).with_suffix(".json")
        result = prepare(opts)
    loadavg = Path("/proc/loadavg")
    result = {"blender": bpy.app.version_string,
              "load": loadavg.read_text().split()[0] if loadavg.exists() else None, **opts, **result}
    result_path.write_text(json.dumps(result, indent=2))
    print("BENCH", json.dumps(result))


if __name__ == "__main__":
    main()
