"""Camera solve against a ship export, inside Blender.

Command (the ship's ``scene.blend`` is the open file):

    blender -b "<export>/Packages/<ship>/scene.blend" --python-exit-code 1 \\
        --python scripts/shader_compare/blender_solve.py -- \\
        --image shot.png [--init rough_camera.json] --out solved_camera.json \\
        [--overlay overlay.png] [--fix-fov] [--max-steps N] [--scratch DIR] [--hide-collection NAME ...]

``--hide-collection``: objects of this collection are not ship (for example the
compare scene's hangar rig): they are left out of the position/normal passes,
so their outlines and creases never become edge points. Glass and other
materials the game draws blended are seen through in the passes
(``blender_scene.see_through``, WOR-1605).

The rough start: ``--init`` (``camera.py`` JSON), else the .blend's scene
camera (place it by hand near the screenshot's view; set its FOV to the game's
FOV). Within about 5 % of the distance, 3 degrees and 10 degrees of FOV is
enough (``solve.search_camera`` spreads). Its width/height are replaced by
the screenshot's.

The loop (``solve()``): render position/normal passes from the current
camera, take the visible outline and crease points, search (first step, a
two-way score over the screenshot edges near the ship) and fit the camera to
the screenshot's edges, repeat until the camera moves less
than ``STOP_PX`` (at most ``--max-steps`` renders, default 3). See ``solve.py``
for the method.
Writes the solved camera JSON (``extra.solve`` holds the fit residual, the
outer steps and ``converged``) and an optional overlay: the screenshot with
the solved edge points in red. A camera that still moved ``STOP_PX`` or more
in its last step is written with ``converged: false`` and a warning: the
start was too far off, or more steps are needed (WOR-1426).
"""
from __future__ import annotations

import argparse
import sys
import tempfile
from pathlib import Path

if __name__ == "__main__":
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

import bpy  # noqa: E402
import numpy as np  # noqa: E402

from scripts.shader_compare.blender_scene import camera_from_object, load_rgb, render_passes  # noqa: E402
from scripts.shader_compare.camera import Camera  # noqa: E402
from scripts.shader_compare.edges import distance_transform, edge_mask  # noqa: E402
from scripts.shader_compare.solve import (camera_error, edge_points_from_passes, edges_near_ship,  # noqa: E402
                                          fit_camera, search_camera)

SEARCH_CAP = 48      # px: reach of the first-step search
FIT_CAPS = (16, 6, 3)   # px: Levenberg-Marquardt levels, coarse to fine
# Stop when a re-render moves the camera less than this. The proof measured a
# noise floor of 0.6-1.2 px (1280x720) between refinement steps: steps after
# the first re-render only add time.
STOP_PX = 1.0


def solve(rgb: np.ndarray, init: Camera, scratch: Path, hidden=(), fix_fov: bool = False,
          max_outer: int = 3, spread: dict | None = None, log=print) -> tuple[Camera, np.ndarray]:
    """Solved camera and the ship edge points of the last step (world space).

    ``spread``: keyword overrides for ``solve.search_camera`` (how wrong the
    rough camera may be)."""
    spread = spread or {}
    h, w = rgb.shape[:2]
    cam = init.scaled(w, h)
    edges = edge_mask(rgb)
    search_map = distance_transform(edges, SEARCH_CAP)
    levels = [(distance_transform(edges, cap), cap) for cap in FIT_CAPS]
    steps = []
    for outer in range(max_outer):
        position, normal, alpha = render_passes(cam, scratch, hidden)
        points = edge_points_from_passes(cam, position, normal, alpha)
        if len(points) < 50:
            raise SystemExit(f"only {len(points)} ship edge points in view: is the rough camera aimed at the ship?")
        start = cam
        if outer == 0:  # later steps start close
            ship_edges = edges_near_ship(edges, alpha > 0.5, SEARCH_CAP)
            if len(ship_edges) == 0:
                raise SystemExit("no screenshot edges near the ship: is the rough camera aimed at the ship?")
            start = search_camera(points, search_map, SEARCH_CAP, cam, ship_edges=ship_edges,
                                  fix_fov=fix_fov, **spread)
        res = fit_camera(points, levels, start, fix_fov=fix_fov)
        moved = camera_error(res.camera, cam, points)["reprojection_mean_px"]
        steps.append({"points": int(len(points)), "mean_edge_distance_px": res.mean_distance_px,
                      "moved_px": moved, "iterations": res.iterations,
                      "camera": {"location": res.camera.location, "rotation_euler": res.camera.rotation_euler,
                                 "fov_deg": res.camera.fov_deg}})
        log(f"[solve] step {outer}: {len(points)} points, edge distance {res.mean_distance_px:.2f} px, "
            f"camera moved {moved:.3f} px, fov {res.camera.fov_deg:.3f}")
        cam = res.camera
        if moved < STOP_PX:
            break
    converged = bool(steps) and steps[-1]["moved_px"] < STOP_PX
    cam.extra["solve"] = {"steps": steps, "converged": converged}
    if not converged:
        log(f"[solve] WARNING: not converged after {len(steps)} steps (last step moved "
            f"{steps[-1]['moved_px']:.1f} px, stop at {STOP_PX} px). Check the rough start "
            f"(README: within about 5 % of the distance and 3 degrees), or run again from this camera.")
    return cam, points


def write_overlay(rgb: np.ndarray, cam: Camera, points: np.ndarray, path) -> None:
    img = np.clip(rgb.copy(), 0, 1) * 0.6
    xy, depth = cam.project(points)
    ok = (depth > 0) & (xy[:, 0] >= 0) & (xy[:, 1] >= 0) & (xy[:, 0] < cam.width) & (xy[:, 1] < cam.height)
    img[xy[ok, 1].astype(int), xy[ok, 0].astype(int)] = (1.0, 0.0, 0.0)
    h, w = img.shape[:2]
    rgba = np.concatenate([img[::-1], np.ones((h, w, 1))], axis=2).astype(np.float32)
    out = bpy.data.images.new("shader_compare_overlay", w, h)
    out.pixels.foreach_set(rgba.ravel())
    out.filepath_raw = str(path)
    out.file_format = "PNG"
    out.save()
    bpy.data.images.remove(out)


def main(argv) -> None:
    ap = argparse.ArgumentParser(prog="blender_solve.py")
    ap.add_argument("--image", required=True)
    ap.add_argument("--init", help="rough camera JSON (default: the scene camera)")
    ap.add_argument("--out", required=True)
    ap.add_argument("--overlay")
    ap.add_argument("--fix-fov", action="store_true", help="keep the init FOV (when the game FOV is known exactly)")
    ap.add_argument("--max-steps", type=int, default=3, help="outer render-and-fit steps (default 3)")
    ap.add_argument("--scratch")
    ap.add_argument("--hide-collection", action="append", default=[],
                    help="leave this collection's objects out of the edge passes (not ship); repeatable")
    args = ap.parse_args(argv)
    scratch = Path(args.scratch or tempfile.mkdtemp(prefix="shader_compare_"))
    scratch.mkdir(parents=True, exist_ok=True)
    rgb = load_rgb(args.image)
    h, w = rgb.shape[:2]
    if args.init:
        init = Camera.load(args.init)
    elif bpy.context.scene.camera is not None:
        init = camera_from_object(bpy.context.scene.camera, w, h)
    else:
        raise SystemExit("no --init and the .blend has no scene camera")
    hidden = []
    for name in args.hide_collection:
        coll = bpy.data.collections.get(name)
        if coll is None:
            raise SystemExit(f"--hide-collection: no collection {name!r} in the .blend")
        hidden.extend(coll.all_objects)
    cam, points = solve(rgb, init, scratch, hidden=hidden, fix_fov=args.fix_fov,
                        max_outer=args.max_steps)
    cam.save(args.out)
    if args.overlay:
        write_overlay(rgb, cam, points, args.overlay)
    print(f"[solve] wrote {args.out}")


if __name__ == "__main__":
    main(sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else [])
