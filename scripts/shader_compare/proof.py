"""Proof of the camera solve on Blender renders (runs inside Blender).

    blender -b "<export>/Packages/<ship>/scene.blend" --python-exit-code 1 \\
        --python scripts/shader_compare/proof.py -- --out DIR [--fovs 60 70 80] [--quick]

For each shot view (1 front 3/4, 2 rear 3/4, 3 side, aimed from the ship's
bounding box) and each true FOV:
1. Render the 'screenshot' from the known camera with Cycles (a sun, a grey
   sky, the export's materials) over a floor and a back wall, so the image
   has edges that are not ship (shadows, the floor line: like the hangar in a
   game shot).
2. Start the solve from a wrong camera: moved 3 % of its distance, turned
   2 degrees, FOV 70 (the example views' FOV). The floor and wall are left out
   of the solve's passes: they are not ship.
3. Measure the solved camera against the known one (``solve.camera_error``):
   pixel shift of 2000 ship vertices, FOV, angle, location.
4. Render again from the solved camera (``solved.png``) and render the
   screenshot a second time (``again.png``) for the compare tool's
   zero-difference check (``proof.sh``).

Writes ``DIR/report.json`` and exits 1 when a case misses the limits below.
"""
from __future__ import annotations

import argparse
import json
import math
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

import bpy  # noqa: E402
import mathutils  # noqa: E402
import numpy as np  # noqa: E402

from scripts.shader_compare.blender_scene import load_rgb, render_image  # noqa: E402
from scripts.shader_compare.blender_solve import solve  # noqa: E402
from scripts.shader_compare.camera import Camera, look_at, perturbed  # noqa: E402
from scripts.shader_compare.solve import camera_error, dolly_zoom  # noqa: E402

# Pass limits for one case, at 1280x720. Set from the measured noise floor of
# the edge fit (a solve started AT the true camera ends 0.6-0.8 px away; the
# refinement steps scatter 0.8-1.2 px): about 0.1 % of the image width. The
# colour compare reads patches many pixels wide, so this is enough.
MAX_MEAN_PX = 1.5
# The FOV passes within MAX_FOV_ERR_DEG, or when the FOV error alone (a dolly
# zoom of the true camera to the solved FOV) moves the points no more than the
# noise floor: a side view with little depth spread cannot see the FOV
# (shot3: about 0.12 px per degree), and an error that moves no pixels does
# not hurt the colour compare (WOR-1328).
MAX_FOV_ERR_DEG = 1.5
MAX_FOV_ERR_PX = 0.6
WIDTH, HEIGHT = 1280, 720
# Directions from the bounding-box centre, camera a little above the ship.
# Three spread-out views; which end is the nose does not matter to the proof.
VIEWS = {1: (0.8, 1.0, 0.35), 2: (-0.8, -1.0, 0.35), 3: (1.0, 0.0, 0.12)}


def ship_meshes():
    return [o for o in bpy.context.scene.objects if o.type == "MESH" and not o.hide_render]


def ship_bounds(meshes):
    lo = np.full(3, np.inf)
    hi = np.full(3, -np.inf)
    for o in meshes:
        for c in o.bound_box:
            w = np.array(o.matrix_world @ mathutils.Vector(c))
            lo, hi = np.minimum(lo, w), np.maximum(hi, w)
    return lo, hi


def sample_vertices(meshes, n, seed=0):
    pts = []
    for o in meshes:
        vs = o.data.vertices
        if len(vs):
            co = np.empty(len(vs) * 3)
            vs.foreach_get("co", co)
            m = np.array(o.matrix_world)
            co = co.reshape(-1, 3) @ m[:3, :3].T + m[:3, 3]
            pts.append(co)
    pts = np.concatenate(pts)
    return pts[np.random.default_rng(seed).choice(len(pts), min(n, len(pts)), replace=False)]


def add_backdrop(lo, hi):
    """A floor under the ship and a wall behind it (not ship, only clutter)."""
    size = float(np.max(hi - lo)) * 6
    centre = (lo + hi) / 2
    made = []
    bpy.ops.mesh.primitive_plane_add(size=size, location=(centre[0], centre[1], lo[2] - 0.5))
    made.append(bpy.context.active_object)
    bpy.ops.mesh.primitive_plane_add(size=size, location=(centre[0] - (hi[0] - lo[0]) * 1.5, centre[1], lo[2]),
                                     rotation=(0, math.pi / 2, 0))
    made.append(bpy.context.active_object)
    return made


def setup_lighting():
    """A sun and a grey sky for the 'screenshot'; the ship's own lights are off
    (most are inside). Shadows and shading give edges that are not geometry."""
    for o in bpy.context.scene.objects:
        if o.type == "LIGHT":
            o.hide_render = True
    sun = bpy.data.objects.new("proof_sun", bpy.data.lights.new("proof_sun", "SUN"))
    sun.data.energy = 4.0
    sun.rotation_euler = (math.radians(40), math.radians(15), math.radians(30))
    bpy.context.scene.collection.objects.link(sun)
    world = bpy.data.worlds.new("proof_world")
    world.use_nodes = True
    world.node_tree.nodes["Background"].inputs["Color"].default_value = (0.3, 0.3, 0.3, 1.0)
    bpy.context.scene.world = world


def main(argv):
    ap = argparse.ArgumentParser(prog="proof.py")
    ap.add_argument("--out", required=True)
    ap.add_argument("--fovs", type=float, nargs="+", default=[60.0, 70.0, 80.0])
    ap.add_argument("--views", type=int, nargs="+", default=sorted(VIEWS))
    ap.add_argument("--init-fov", type=float, default=70.0)
    args = ap.parse_args(argv)
    out = Path(args.out)
    out.mkdir(parents=True, exist_ok=True)

    meshes = ship_meshes()
    lo, hi = ship_bounds(meshes)
    centre = (lo + hi) / 2
    radius = float(np.linalg.norm(hi - lo)) / 2
    check_points = sample_vertices(meshes, 2000)
    backdrop = add_backdrop(lo, hi)
    setup_lighting()

    cases = []
    for view in args.views:
        for fov in args.fovs:
            name = f"shot{view}_fov{int(fov)}"
            case_dir = out / name
            case_dir.mkdir(exist_ok=True)
            vfov = 2 * math.atan(math.tan(math.radians(fov) / 2) * HEIGHT / WIDTH)
            dist = radius / math.tan(vfov / 2) * 0.7
            d = np.asarray(VIEWS[view], float)
            loc = centre + d / np.linalg.norm(d) * dist
            truth = Camera(list(loc), look_at(loc, centre, roll=math.radians(1.0)), fov, WIDTH, HEIGHT)
            truth.save(case_dir / "true_camera.json")
            init = perturbed(truth, args.init_fov, move_frac=0.03, rot_deg=2.0, seed=view * 100 + int(fov),
                             about=centre)
            init.save(case_dir / "init_camera.json")
            t0 = time.time()
            render_image(truth, case_dir / "screenshot.png")
            render_image(truth, case_dir / "again.png")
            rgb = load_rgb(case_dir / "screenshot.png")
            solved, _ = solve(rgb, init, case_dir, hidden=backdrop,
                              log=lambda m, n=name: print(f"[{n}] {m}", flush=True))
            solved.save(case_dir / "solved_camera.json")
            render_image(solved, case_dir / "solved.png")
            before = camera_error(init, truth, check_points)
            err = camera_error(solved, truth, check_points)
            for st in solved.extra["solve"]["steps"]:
                c = st["camera"]
                st["error_px"] = camera_error(Camera(c["location"], c["rotation_euler"], c["fov_deg"], WIDTH, HEIGHT),
                                              truth, check_points)["reprojection_mean_px"]
                print(f"[{name}] step error {st['error_px']:.3f} px, fov {c['fov_deg']:.3f}", flush=True)
            err["fov_error_px"] = camera_error(dolly_zoom(truth, solved.fov_deg, check_points), truth,
                                               check_points)["reprojection_mean_px"]
            ok = err["reprojection_mean_px"] <= MAX_MEAN_PX and (
                abs(err["fov_error_deg"]) <= MAX_FOV_ERR_DEG or err["fov_error_px"] <= MAX_FOV_ERR_PX)
            case = {"case": name, "true_fov": fov, "init_fov": args.init_fov, "start": before, "solved": err,
                    "solve_steps": solved.extra["solve"]["steps"], "seconds": round(time.time() - t0, 1),
                    "pass": ok}
            cases.append(case)
            print(f"[proof] {name}: start {before['reprojection_mean_px']:.1f} px -> "
                  f"{err['reprojection_mean_px']:.3f} px (max {err['reprojection_max_px']:.2f}), "
                  f"fov err {err['fov_error_deg']:+.3f} deg ({err['fov_error_px']:.2f} px), angle {err['rotation_error_deg']:.3f} deg, "
                  f"{'PASS' if ok else 'FAIL'}", flush=True)
            for f in case_dir.glob("pass_*.exr"):
                f.unlink()

    report = {"limits": {"reprojection_mean_px": MAX_MEAN_PX, "fov_error_deg": MAX_FOV_ERR_DEG,
                         "fov_error_px": MAX_FOV_ERR_PX},
              "resolution": [WIDTH, HEIGHT], "blend": bpy.data.filepath, "cases": cases,
              "pass": all(c["pass"] for c in cases)}
    (out / "report.json").write_text(json.dumps(report, indent=2) + "\n")
    print(f"[proof] {'ALL PASS' if report['pass'] else 'FAILED'}: {out / 'report.json'}")
    if not report["pass"]:
        sys.exit(1)


if __name__ == "__main__":
    main(sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else [])
