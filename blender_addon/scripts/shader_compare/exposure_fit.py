"""bpy-free: fit the game's exposure rule from renders and their game frames (WOR-1452).

For each shot: the scene EV and the metered log luminance from ``render_report.json``
(``render_shots.py --exposure auto``), and the EV compensation the game frame implies
(``game_meter.py``). The neutral exposure (no compensation) is ``0.18 / 2^logMetered``;
the game's exposure of the shot, in the render's units, is ``neutral_exposure * 2^evComp``.
Two engine forms are fitted (``docs/game-tone-map-and-exposure.md``):

- ``line``: ``CalculateEVCompensation`` with one segment, ``evComp = slope * EV + intercept``;
- ``constant``: one exposure for every shot (``minExposure = maxExposure``, or slope 1).

Each is checked leave-one-out. A third rule, ``engine``, fits nothing: it is the
compensation curve of the engine's CVar defaults in game 4.10 (``auto_exposure.COMPARE_4_10_PARAMS``, WOR-1525). With ``--exr``, it also prints the median display-linear
luminance of the render over the game frame (left third, right third, whole frame; rows
1/4 to 3/4) at each rule's exposure: the WOR-1448 done line. That needs OpenEXR
(``uv run --with openexr``). The check reads each shot's noisy pass (``noisy_exr``, the
denoiser's input; WOR-1991), never the denoised picture: the denoiser can remove light that
arrives as a few bright samples. A report from before ``noisy_exr`` stops the check; render
the shots again.

    uv run [--with openexr] python blender_addon/scripts/shader_compare/exposure_fit.py \
        shots.json [--exr]

``shots.json``: ``{"<shot>": {"report": "<render_report.json>", "camera": "<camera.json>",
"game": "<game frame .png>"}}``; the shot name is the camera file's stem.
"""

from __future__ import annotations

import argparse
import json
import math
import sys
from pathlib import Path

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
from game_meter import display_linear, implied_ev_compensation, load_png  # noqa: E402
from auto_exposure import COMPARE_4_10_PARAMS, MIDDLE_GREY, ev_compensation  # noqa: E402  (game_meter's path)

REC709 = np.array([0.2126, 0.7152, 0.0722])


def load_rows(spec: dict) -> list[dict]:
    rows = []
    for shot, files in spec.items():
        report = json.loads(Path(files["report"]).read_text())
        rendered = next(s for s in report["shots"] if s["shot"] == shot)
        fov = json.loads(Path(files["camera"]).read_text())["fov_deg"]
        game = implied_ev_compensation(load_png(Path(files["game"])), fov)
        rows.append({"shot": shot, "ev": rendered["metering"]["ev"], "comp": game["ev_compensation"],
                     "neutral": MIDDLE_GREY / 2.0 ** rendered["metering"]["log_lum_metered"],
                     "noisy_exr": Path(files["report"]).parent / rendered["noisy_exr"] if "noisy_exr" in rendered else None,
                     "game": Path(files["game"])})
    rows.sort(key=lambda r: r["ev"])
    for r in rows:
        r["game_exposure"] = r["neutral"] * 2.0 ** r["comp"]
    return rows


def fit(rows: list[dict], skip: int | None = None) -> dict:
    keep = [r for i, r in enumerate(rows) if i != skip]
    slope, intercept = np.polyfit([r["ev"] for r in keep], [r["comp"] for r in keep], 1)
    constant = 2.0 ** float(np.mean([math.log2(r["game_exposure"]) for r in keep]))
    return {"slope": float(slope), "intercept": float(intercept), "constant": constant}


def exposure(rule: str, params: dict, row: dict) -> float:
    if rule == "line":
        return row["neutral"] * 2.0 ** (params["slope"] * row["ev"] + params["intercept"])
    if rule == "engine":
        return row["neutral"] * 2.0 ** ev_compensation(row["ev"], COMPARE_4_10_PARAMS)
    return params["constant"]


RULES = ("line", "constant", "engine")


def read_exr_luminance(path: Path) -> np.ndarray:
    import Imath
    import OpenEXR

    f = OpenEXR.InputFile(str(path))
    window = f.header()["dataWindow"]
    w, h = window.max.x + 1, window.max.y + 1
    pt = Imath.PixelType(Imath.PixelType.FLOAT)
    rgb = np.stack([np.frombuffer(f.channel(c, pt), np.float32).reshape(h, w) for c in "RGB"], -1)
    return rgb @ REC709


def region_medians(lum: np.ndarray) -> np.ndarray:
    h, w = lum.shape
    band = lum[h // 4 : 3 * h // 4]
    return np.array([np.median(band[:, : w // 3]), np.median(band[:, 2 * w // 3 :]), np.median(lum)])


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("shots", type=Path)
    ap.add_argument("--exr", action="store_true", help="also the median check (needs OpenEXR)")
    args = ap.parse_args()
    rows = load_rows(json.loads(args.shots.read_text()))
    full = fit(rows)
    print(f"line: evComp = {full['slope']:.3f} * EV + {full['intercept']:.3f};  constant: {full['constant']:.2f}")
    print(f"{'shot':14} {'EV':>6} {'evComp':>7} {'neutral':>8} {'game':>7}  LOO error (EV): line, constant, engine")
    for i, r in enumerate(rows):
        loo = fit(rows, skip=i)
        errors = [math.log2(exposure(rule, loo, r) / r["game_exposure"]) for rule in RULES]
        print(f"{r['shot']:14} {r['ev']:6.2f} {r['comp']:7.2f} {r['neutral']:8.1f} {r['game_exposure']:7.2f}"
              "  " + ", ".join(f"{e:+.2f}" for e in errors))
    if not args.exr:
        return
    old = [r["shot"] for r in rows if r["noisy_exr"] is None]
    if old:
        raise SystemExit(f"no noisy pass for {old}: render them again with render_shots.py (WOR-1991)")
    print("render (noisy pass) / game median (left, right, all) at each rule's exposure, full fit:")
    for r in rows:
        render = read_exr_luminance(r["noisy_exr"])
        game = region_medians(display_linear(load_png(r["game"])) @ REC709)
        cells = []
        for rule in RULES:
            ratio = region_medians(render * exposure(rule, full, r)) / game
            cells.append(f"{rule} " + "/".join(f"{v:.2f}" for v in ratio))
        print(f"  {r['shot']:14} " + " | ".join(cells))


if __name__ == "__main__":
    main()
