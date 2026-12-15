"""Run in Blender: render each shot camera of a ship scene, and measure GPU memory (WOR-1320).

    blender -b --factory-startup <scene.blend from build_ship_scene.py> \
        --python blender_addon/scripts/shader_compare/render_shots.py -- \
        <out dir> --camera <name>.json [--camera ...] [--samples 64] [--device gpu|cpu] \
        [--exposure auto|1.0] [--toe 0.0] [--resolution WxH]

The render rule (WOR-1317, WOR-1986; ``runtime/render_rule.py``): denoise is always on, with
OpenImageDenoise on the GPU (the GPU devices are turned on also for ``--device cpu``, so the
denoise runs there). ``--samples`` is 64 by default; more than 256 stops the script. The report
records the samples, the denoiser and ``denoiser_gpu`` (false: no GPU, the denoise ran on the CPU).

Scores are measured on the noisy pass (the owner's decision, WOR-1991): each shot also saves
``<name>.noisy.exr``, the Noisy Image pass, which is the denoiser's input. The denoiser can remove
light that arrives as a few bright samples from a rarely-sampled lamp (Hyun cockpit ceiling, -80%),
so the denoised ``<name>.exr`` is the picture and the noisy pass is what compare tools measure.

Each ``--camera`` is a camera file of the camera solve (``camera_spec.py``), solved on
this same .blend, so it is in this scene's world space. For each one: ``<name>.exr`` (linear scene light, for the compare
picture), ``<name>.noisy.exr`` (the same render before the denoise, for the compare scores), ``<name>.png`` (the game's SDR display map of the EXR, ``game_tonemap.py``, with
``--exposure`` and ``--toe``), then ``render_report.json`` with the time and
memory of each shot. ``--exposure auto`` (the default) meters each shot the way the engine
does (the add-on's ``runtime/auto_exposure.py``, WOR-1389) and records the metering in the report; a number is a
fixed linear exposure for every shot.

Before each render the scene gets the frame's exposure state (WOR-1547), the ``view``
inputs ``adapted_luminance`` / ``mean_log_luminance`` that scale DBA_GLOBAL screens as
the game does. ``auto``: settled on reduced-resolution pre-pass renders
(``view_exposure.settle_exposure_state``; ``exposure_state`` in the report, with ``settled``).
The PNG's exposure is metered again on the full render (``metering``); the report also
records the pre-pass exposure, so a mismatch between the two shows.
A fixed exposure ``e``: adapted luminance ``0.18 / e``.

The scene must be built in the Game match lighting mode (``build_ship_scene.py`` sets it; WOR-1897):
the script stops on a package built in Realistic, and the report records the mode.

Memory: ``nvidia-smi`` samples the GPU's used memory every 100 ms during the render
(``gpu_peak_mib``) and once before it (``gpu_idle_mib``). The first shot's idle value
is the memory of other programs; the scene's own use is the peak minus that. The
budget is the 12 GB of the owner's RTX 3080 Ti.
"""

from __future__ import annotations

import json
import math
import shutil
import subprocess
import sys
import time
from pathlib import Path

import bpy
import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
from camera_spec import ShotCamera, load_camera  # noqa: E402

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from starbreaker_addon.runtime.auto_exposure import MIDDLE_GREY, auto_exposure  # noqa: E402
from starbreaker_addon.runtime.view_exposure import set_exposure_state, settle_exposure_state  # noqa: E402
from starbreaker_addon.runtime.constants import (  # noqa: E402
    LIGHTING_MODE_GAME_MATCH, PROP_AREA_LIGHT_REPORT, PROP_PACKAGE_ROOT,
)
from starbreaker_addon.runtime.render_rule import (  # noqa: E402
    DEFAULT_SAMPLES, apply_render_rule, check_samples, enable_gpu_devices,
)
from game_tonemap import display_map  # noqa: E402

CAMERA_PREFIX = "SC shot "
SMI_QUERY = ["--query-gpu=memory.used", "--format=csv,noheader,nounits"]


def parse_args() -> dict:
    argv = sys.argv[sys.argv.index("--") + 1 :] if "--" in sys.argv else []
    if not argv:
        raise SystemExit(__doc__)
    opts = {"out": Path(argv[0]), "camera": [], "samples": DEFAULT_SAMPLES, "device": "gpu",
            "exposure": "auto", "toe": "0.0", "resolution": None}
    rest = iter(argv[1:])
    for flag in rest:
        if flag == "--camera":
            opts["camera"].append(Path(next(rest)))
        elif flag.startswith("--") and flag[2:] in opts:
            opts[flag[2:]] = next(rest)
        else:
            raise SystemExit(f"unknown argument {flag}")
    if not opts["camera"]:
        raise SystemExit("give at least one --camera <camera.json>")
    try:
        opts["samples"] = check_samples(opts["samples"])
    except ValueError as exc:
        raise SystemExit(str(exc)) from None
    return opts


def make_camera(scene: bpy.types.Scene, shot: ShotCamera) -> bpy.types.Object:
    """A Blender camera for a solved shot (the solve's ``blender_scene.use_camera``)."""
    data = bpy.data.cameras.new(CAMERA_PREFIX + shot.name)
    data.sensor_fit, data.lens_unit = "HORIZONTAL", "FOV"
    data.angle = math.radians(shot.fov_deg)
    data.shift_x = data.shift_y = 0.0
    data.clip_start, data.clip_end = 0.05, 100000.0
    obj = bpy.data.objects.new(CAMERA_PREFIX + shot.name, data)
    obj.location, obj.rotation_mode, obj.rotation_euler = shot.location, "XYZ", shot.rotation_euler
    scene.collection.objects.link(obj)
    return obj


def enable_gpu() -> str:
    return enable_gpu_devices(bpy.context.preferences.addons["cycles"].preferences)


class GpuMemory:
    """``nvidia-smi`` in a child process: the render holds Python, a thread would not run."""

    def __init__(self, log: Path) -> None:
        self.log, self.proc = log, None
        self.smi = shutil.which("nvidia-smi")

    def idle(self) -> int | None:
        if self.smi is None:
            return None
        out = subprocess.run([self.smi, *SMI_QUERY], capture_output=True, text=True, check=False).stdout
        return max((int(v) for v in out.split()), default=None)

    def __enter__(self) -> "GpuMemory":
        if self.smi is not None:
            self.handle = self.log.open("w")
            self.proc = subprocess.Popen([self.smi, *SMI_QUERY, "-lms", "100"], stdout=self.handle)
        return self

    def __exit__(self, *exc) -> None:
        if self.proc is not None:
            self.proc.terminate()
            self.proc.wait()
            self.handle.close()

    def peak(self) -> int | None:
        if self.proc is None:
            return None
        values = [int(v) for v in self.log.read_text().split() if v.isdigit()]
        return max(values, default=None)


def setup(scene: bpy.types.Scene, opts: dict) -> tuple[str, dict]:
    scene.render.engine = "CYCLES"
    prefs = bpy.context.preferences.addons["cycles"].preferences
    render = apply_render_rule(scene.cycles, opts["samples"], prefs)  # GPU denoise, also with --device cpu
    device = prefs.compute_device_type if render["denoiser_gpu"] and opts["device"] == "gpu" else "CPU"
    scene.cycles.device = "GPU" if device != "CPU" else "CPU"
    scene.render.use_persistent_data = True
    scene.view_settings.view_transform = "Standard"  # the EXR stays linear; the PNG is mapped below
    scene.view_settings.look = "None"
    scene.view_settings.exposure = 0.0
    return device, render


def save_noisy_pass(scene: bpy.types.Scene, out: Path, name: str) -> str:
    """Write the render's Noisy Image pass (the denoiser's input) to ``<name>.noisy.exr`` (WOR-1991).

    A compositor File Output node writes the pass during the render; the Group Output passes
    the render's own image through, so ``<name>.exr`` stays the denoised picture."""
    layer = scene.view_layers[0]
    layer.cycles.denoising_store_passes = True
    tree = scene.compositing_node_group
    if tree is None:
        tree = bpy.data.node_groups.new("render_shots_noisy", "CompositorNodeTree")
        tree.interface.new_socket("Image", in_out="OUTPUT", socket_type="NodeSocketColor")
        layers = tree.nodes.new("CompositorNodeRLayers")
        layers.scene, layers.layer = scene, layer.name
        tree.links.new(layers.outputs["Image"], tree.nodes.new("NodeGroupOutput").inputs[0])
        files = tree.nodes.new("CompositorNodeOutputFile")
        files.format.media_type, files.format.file_format = "IMAGE", "OPEN_EXR"
        files.format.color_mode, files.format.color_depth = "RGB", "32"
        files.file_output_items.clear()
        files.file_output_items.new("RGBA", "noisy")
        tree.links.new(layers.outputs["Noisy Image"], files.inputs["noisy"])
        scene.compositing_node_group = tree
    elif tree.name != "render_shots_noisy":
        raise SystemExit(f"the scene has its own compositor ({tree.name}); render_shots.py needs it for the noisy pass")
    scene.render.use_compositing = True
    files = next(n for n in tree.nodes if n.bl_idname == "CompositorNodeOutputFile")
    files.directory, files.file_name = str(out), f"{name}."
    return f"{name}.noisy.exr"


def write_game_png(exr: Path, png: Path, exposure: str, toe: float, fov_deg: float) -> dict:
    """The game's SDR output of a linear EXR, saved as an 8-bit PNG (no Blender view transform).

    Returns the exposure used, with the metering when ``exposure`` is ``auto``."""
    src = bpy.data.images.load(str(exr))
    width, height = src.size
    rgba = np.empty(width * height * 4, dtype=np.float32)
    src.pixels.foreach_get(rgba)
    rgba = rgba.reshape(-1, 4)
    if exposure == "auto":
        metering = auto_exposure(rgba[:, :3].reshape(height, width, 3), fov_deg)
        used = {"exposure": metering.exposure, "metering": metering.as_dict()}
    else:
        used = {"exposure": float(exposure)}
    rgba[:, :3] = display_map(rgba[:, :3], used["exposure"], toe)
    rgba[:, 3] = 1.0
    dst = bpy.data.images.new(png.stem + "_game", width, height, float_buffer=False)
    dst.colorspace_settings.name = "Non-Color"  # values are display-encoded already
    dst.pixels.foreach_set(rgba.ravel())
    dst.filepath_raw, dst.file_format = str(png), "PNG"
    dst.save()
    bpy.data.images.remove(dst)
    bpy.data.images.remove(src)
    return used


def exposure_state(scene: bpy.types.Scene, exposure: str) -> dict:
    """Set the frame's exposure state before the render; return it for the report."""
    if exposure != "auto":
        adapted = MIDDLE_GREY / float(exposure)
        set_exposure_state(scene, adapted, math.log2(adapted))
        return {"adapted_luminance": adapted}
    settled = settle_exposure_state(scene)
    return {**settled.as_dict(), "prepass_exposure": settled.metering.exposure}


def render_shot(scene: bpy.types.Scene, shot: ShotCamera, out: Path, opts: dict) -> dict:
    cam = make_camera(scene, shot)
    name, width, height = shot.name, shot.width, shot.height
    if opts["resolution"]:
        width, height = (int(v) for v in opts["resolution"].lower().split("x"))
    scene.camera = cam
    scene.render.resolution_x, scene.render.resolution_y = width, height
    scene.render.resolution_percentage = 100
    scene.render.pixel_aspect_x = scene.render.pixel_aspect_y = 1.0
    state = exposure_state(scene, opts["exposure"])
    gpu = GpuMemory(out / f"{name}.gpu_mib.log")
    idle = gpu.idle()
    noisy = save_noisy_pass(scene, out, name)
    start = time.perf_counter()
    with gpu:
        bpy.ops.render.render()
    seconds = time.perf_counter() - start
    settings = scene.render.image_settings
    settings.file_format, settings.color_mode, settings.color_depth = "OPEN_EXR", "RGBA", "32"
    bpy.data.images["Render Result"].save_render(str(out / f"{name}.exr"), scene=scene)
    used = write_game_png(out / f"{name}.exr", out / f"{name}.png", opts["exposure"], float(opts["toe"]),
                          shot.fov_deg)
    return {"shot": name, "resolution": [width, height], "render_s": round(seconds, 2), **used,
            "exposure_state": state,
            "gpu_idle_mib": idle, "gpu_peak_mib": gpu.peak(),
            "png": f"{name}.png", "exr": f"{name}.exr", "noisy_exr": noisy}


def lighting_mode() -> str:
    """The lighting mode the scene's packages were built in (WOR-1897). A compare needs Game match;
    a package report from before the switch has no mode and was built with the engine's limits."""
    modes = {json.loads(obj.get(PROP_AREA_LIGHT_REPORT) or "{}").get("lighting_mode", LIGHTING_MODE_GAME_MATCH)
             for obj in bpy.data.objects if obj.get(PROP_PACKAGE_ROOT)}
    if modes - {LIGHTING_MODE_GAME_MATCH}:
        raise SystemExit(f"the scene was built in the lighting mode {sorted(modes)}: build it again with "
                         f"build_ship_scene.py, which sets {LIGHTING_MODE_GAME_MATCH}")
    return LIGHTING_MODE_GAME_MATCH


def main() -> None:
    opts = parse_args()
    mode = lighting_mode()
    scene = bpy.context.scene
    out = opts["out"].resolve()
    out.mkdir(parents=True, exist_ok=True)
    device, render = setup(scene, opts)
    cameras = [load_camera(path) for path in opts["camera"]]
    names = [c.name for c in cameras]
    if len(set(names)) != len(names):
        raise SystemExit(f"camera file names repeat: {names}")
    shots = [render_shot(scene, cam, out, opts) for cam in cameras]
    report = {"scene": bpy.data.filepath, "device": device, **render,
              "tonemap": "game_tonemap.display_map", "exposure": opts["exposure"],
              "toe": float(opts["toe"]), "lighting_mode": mode,
              "shots": shots}
    (out / "render_report.json").write_text(json.dumps(report, indent=2), encoding="utf-8")
    print("SC_RENDER_REPORT " + json.dumps(report))


if __name__ == "__main__":
    main()
