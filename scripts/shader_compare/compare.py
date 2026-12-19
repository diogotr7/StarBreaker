"""Colour compare of a game screenshot and a Blender render of the same shot.

    uv run python scripts/shader_compare/compare.py GAME.png BLENDER.png --out DIR \\
        [--mode aligned|patches|side] [--patches patches.json] \\
        [--mask-game M.png] [--mask-blender M.png] [--exclude-bright 0.98]

Modes (plan WOR-1317, Step 3):
- ``aligned`` (shots 1-3, Blender camera solved from the screenshot): both
  images the same size. Writes a per-pixel difference image and statistics,
  plus the patch tables when ``--patches`` is given.
- ``patches`` (shot 4, close-up, no pixel alignment): only the patch tables;
  each patch names its own rectangle in each image.
- ``side`` (shot 5, POM): the side-by-side image only, for the eye.

Every mode writes ``side_by_side.png`` (game left, Blender right).

Patches file (JSON). Rectangles are ``[x, y, width, height]`` in pixels; in
``aligned`` mode ``blender`` may be left out (same rectangle):

    {"patches": [{"name": "paint_a", "game": [x, y, w, h], "blender": [x, y, w, h]},
                 {"name": "wall", "game": [...], "blender": [...]}],
     "ratios": [["paint_a", "paint_b"], ["paint_a", "wall"]]}

Colours are compared in LINEAR light (sRGB decoded). A patch colour is the
per-channel median of its kept pixels. A ratio (patch A / patch B, per channel
and for luminance) cancels most of a light-level difference between the game
and Blender, so it is the main colour check; ``ratio_error_pct`` is
Blender's ratio over the game's ratio, minus one. A ratio over a black patch
(no light reached it) has no value: ``null`` in the JSON, ``n/a`` in the table.

Masks: a PNG the size of its image, white = leave the pixel out (the bike
rider, HUD left-overs, reflections). ``--exclude-bright V`` also leaves out
pixels whose brightest sRGB channel is >= V (clipped highlights). The
difference statistics and the patches use only pixels kept in BOTH images
(aligned) or in their own image (patches).

Writes ``report.json`` and ``report.md`` (the tables) in ``--out``.
"""
from __future__ import annotations

import argparse
import json
from pathlib import Path

import numpy as np
from PIL import Image

LUMA = np.array([0.2126, 0.7152, 0.0722])


def load_srgb(path) -> np.ndarray:
    """An image as float sRGB in [0, 1], shape (H, W, 3)."""
    with Image.open(path) as img:
        if img.mode in ("I;16", "I;16B", "I"):
            a = np.asarray(img, np.float64) / 65535.0
            return np.repeat(a[..., None], 3, axis=2)
        return np.asarray(img.convert("RGB"), np.float64) / 255.0


def srgb_to_linear(c: np.ndarray) -> np.ndarray:
    return np.where(c <= 0.04045, c / 12.92, ((c + 0.055) / 1.055) ** 2.4)


def linear_to_lab(rgb: np.ndarray) -> np.ndarray:
    """Linear sRGB (D65) to CIE L*a*b*."""
    m = np.array([[0.4124, 0.3576, 0.1805], [0.2126, 0.7152, 0.0722], [0.0193, 0.1192, 0.9505]])
    xyz = np.asarray(rgb, float) @ m.T / np.array([0.95047, 1.0, 1.08883])
    f = np.where(xyz > (6 / 29) ** 3, np.cbrt(xyz), xyz / (3 * (6 / 29) ** 2) + 4 / 29)
    return np.stack([116 * f[..., 1] - 16, 500 * (f[..., 0] - f[..., 1]), 200 * (f[..., 1] - f[..., 2])], axis=-1)


def keep_mask(srgb: np.ndarray, mask_path, exclude_bright: float | None) -> np.ndarray:
    keep = np.ones(srgb.shape[:2], bool)
    if mask_path:
        with Image.open(mask_path) as im:
            m = np.asarray(im.convert("L"))
        if m.shape != keep.shape:
            raise SystemExit(f"mask {mask_path} is {m.shape[::-1]}, image is {keep.shape[::-1]}")
        keep &= m < 128
    if exclude_bright is not None:
        keep &= srgb.max(axis=2) < exclude_bright
    return keep


def side_by_side(a: np.ndarray, b: np.ndarray) -> np.ndarray:
    h = max(a.shape[0], b.shape[0])
    out = np.zeros((h, a.shape[1] + b.shape[1], 3))
    out[:a.shape[0], :a.shape[1]] = a
    out[:b.shape[0], a.shape[1]:] = b
    return out


def save(img: np.ndarray, path) -> None:
    Image.fromarray(np.clip(np.round(img * 255), 0, 255).astype(np.uint8)).save(path)


def pixel_difference(game: np.ndarray, blender: np.ndarray, keep: np.ndarray) -> tuple[dict, np.ndarray]:
    """Statistics of |game - blender| (sRGB, 0-255 units) over kept pixels, and a
    difference image: grey where left out, black = same, bright = different."""
    diff = np.abs(game - blender).max(axis=2) * 255.0
    kept = diff[keep]
    stats = {
        "kept_pixels": int(keep.sum()),
        "mean_abs_diff_8bit": float(kept.mean()) if kept.size else 0.0,
        "max_abs_diff_8bit": float(kept.max()) if kept.size else 0.0,
        "pct_pixels_over_2": float(100.0 * (kept > 2).mean()) if kept.size else 0.0,
        "pct_pixels_over_10": float(100.0 * (kept > 10).mean()) if kept.size else 0.0,
    }
    vis = np.repeat(np.clip(diff / 64.0, 0, 1)[..., None], 3, axis=2)
    vis[~keep] = 0.25
    return stats, vis


def patch_colour(srgb: np.ndarray, keep: np.ndarray, rect) -> tuple[np.ndarray, int]:
    x, y, w, h = (int(v) for v in rect)
    region = srgb[y:y + h, x:x + w][keep[y:y + h, x:x + w]]
    if region.size == 0:
        raise SystemExit(f"patch {rect} has no kept pixels")
    return np.median(srgb_to_linear(region), axis=0), int(len(region))


def _ratio(a, b) -> list:
    """Per-element a / b; None where b is not positive (no signal: a black patch has no ratio)."""
    return [x / y if y > 0 else None for x, y in zip(a, b)]


def _rgbl(c: list) -> list:
    return c + [float(np.dot(c, LUMA))]


def patch_tables(game, blender, keep_g, keep_b, spec: dict, aligned: bool) -> dict:
    patches = {}
    for p in spec.get("patches", []):
        rect_b = p.get("blender") or (p["game"] if aligned else None)
        if rect_b is None:
            raise SystemExit(f"patch {p['name']}: needs a 'blender' rectangle in patches mode")
        g, ng = patch_colour(game, keep_g, p["game"])
        b, nb = patch_colour(blender, keep_b, rect_b)
        patches[p["name"]] = {
            "game_linear": g.tolist(), "blender_linear": b.tolist(),
            "game_pixels": ng, "blender_pixels": nb,
            "delta_e76": float(np.linalg.norm(linear_to_lab(b) - linear_to_lab(g))),
            "blender_over_game": _ratio(b.tolist(), g.tolist()),
        }
    ratios = []
    for a, b in spec.get("ratios", []):
        pa, pb = patches[a], patches[b]
        rg = _ratio(_rgbl(pa["game_linear"]), _rgbl(pb["game_linear"]))
        rb = _ratio(_rgbl(pa["blender_linear"]), _rgbl(pb["blender_linear"]))
        err = [None if x is None or y is None or y <= 0 else 100.0 * (x / y - 1.0) for x, y in zip(rb, rg)]
        ratios.append({"a": a, "b": b, "game_ratio_rgbl": rg, "blender_ratio_rgbl": rb,
                       "ratio_error_pct_rgbl": err})
    return {"patches": patches, "ratios": ratios}


def _fmt(v) -> str:
    return " ".join("n/a" if x is None else f"{x:.4f}" for x in v)


def markdown(report: dict) -> str:
    lines = [f"# Shader compare: {report['mode']}", "",
             f"Game: `{report['game']}`  ", f"Blender: `{report['blender']}`", ""]
    if "pixels" in report:
        s = report["pixels"]
        lines += ["## Pixels (sRGB, 0-255)", "", "| kept | mean diff | max diff | % > 2 | % > 10 |",
                  "| --- | --- | --- | --- | --- |",
                  f"| {s['kept_pixels']} | {s['mean_abs_diff_8bit']:.3f} | {s['max_abs_diff_8bit']:.1f} | "
                  f"{s['pct_pixels_over_2']:.2f} | {s['pct_pixels_over_10']:.2f} |", ""]
    if report.get("patches"):
        lines += ["## Patches (linear RGB, median)", "",
                  "| patch | game | Blender | Blender / game | dE76 |", "| --- | --- | --- | --- | --- |"]
        for name, p in report["patches"].items():
            lines.append(f"| {name} | {_fmt(p['game_linear'])} | {_fmt(p['blender_linear'])} | "
                         f"{_fmt(p['blender_over_game'])} | {p['delta_e76']:.2f} |")
        lines.append("")
    if report.get("ratios"):
        lines += ["## Ratios (A / B: R G B luminance)", "",
                  "| A / B | game | Blender | error % |", "| --- | --- | --- | --- |"]
        for r in report["ratios"]:
            err = " ".join("n/a" if x is None else f"{x:+.1f}" for x in r["ratio_error_pct_rgbl"])
            lines.append(f"| {r['a']} / {r['b']} | {_fmt(r['game_ratio_rgbl'])} | "
                         f"{_fmt(r['blender_ratio_rgbl'])} | {err} |")
        lines.append("")
    return "\n".join(lines)


def compare(game_path, blender_path, out, mode="aligned", patches=None, mask_game=None,
            mask_blender=None, exclude_bright=None) -> dict:
    out = Path(out)
    out.mkdir(parents=True, exist_ok=True)
    game, blender = load_srgb(game_path), load_srgb(blender_path)
    save(side_by_side(game, blender), out / "side_by_side.png")
    report = {"mode": mode, "game": str(game_path), "blender": str(blender_path)}
    if mode != "side":
        keep_g = keep_mask(game, mask_game, exclude_bright)
        keep_b = keep_mask(blender, mask_blender, exclude_bright)
        if mode == "aligned":
            if game.shape != blender.shape:
                raise SystemExit(f"aligned mode needs equal sizes: game {game.shape[1::-1]}, "
                                 f"blender {blender.shape[1::-1]} (render at the screenshot's size)")
            keep_g = keep_b = keep_g & keep_b
            report["pixels"], vis = pixel_difference(game, blender, keep_g)
            save(vis, out / "difference.png")
        if patches:
            spec = json.loads(Path(patches).read_text())
            report.update(patch_tables(game, blender, keep_g, keep_b, spec, aligned=mode == "aligned"))
    (out / "report.json").write_text(json.dumps(report, indent=2) + "\n")
    (out / "report.md").write_text(markdown(report))
    return report


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("game")
    ap.add_argument("blender")
    ap.add_argument("--out", required=True)
    ap.add_argument("--mode", choices=("aligned", "patches", "side"), default="aligned")
    ap.add_argument("--patches")
    ap.add_argument("--mask-game")
    ap.add_argument("--mask-blender")
    ap.add_argument("--exclude-bright", type=float)
    a = ap.parse_args(argv)
    if a.mode == "patches" and not a.patches:
        ap.error("--mode patches needs --patches")
    report = compare(a.game, a.blender, a.out, a.mode, a.patches, a.mask_game, a.mask_blender, a.exclude_bright)
    print(markdown(report))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
