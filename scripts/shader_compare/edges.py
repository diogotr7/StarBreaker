"""Image edges and a truncated distance transform, in pure numpy.

The camera solve scores a camera by how far the projected ship edge points
land from the edges of the screenshot. This file makes that score map.

- ``edge_mask(rgb)``: Canny-style: a small Gaussian blur (removes render
  noise and film grain), Sobel gradient on luminance, thinned by non-maximum
  suppression, kept where the gradient is above ``fraction`` of the strong
  edges' level (99th percentile of the thinned gradients), so exposure does not matter.
- ``distance_transform(mask, limit)``: exact Euclidean distance (in pixels)
  to the nearest True pixel, capped at ``limit``. No scipy: a per-column
  pass, then a min over horizontal offsets up to ``limit``.
- ``sample(grid, xy)``: bilinear sample at pixel coordinates (pixel centre at
  +0.5, the ``camera.py`` convention); points outside the image read the
  border value.
"""
from __future__ import annotations

import numpy as np


def luminance(rgb: np.ndarray) -> np.ndarray:
    rgb = np.asarray(rgb, np.float64)
    if rgb.ndim == 2:
        return rgb
    return rgb[..., 0] * 0.2126 + rgb[..., 1] * 0.7152 + rgb[..., 2] * 0.0722


def _sobel(lum: np.ndarray) -> tuple[np.ndarray, np.ndarray]:
    p = np.pad(lum, 1, mode="edge")
    gx = (p[:-2, 2:] + 2 * p[1:-1, 2:] + p[2:, 2:]) - (p[:-2, :-2] + 2 * p[1:-1, :-2] + p[2:, :-2])
    gy = (p[2:, :-2] + 2 * p[2:, 1:-1] + p[2:, 2:]) - (p[:-2, :-2] + 2 * p[:-2, 1:-1] + p[:-2, 2:])
    return gx, gy


def blur(img: np.ndarray, sigma: float) -> np.ndarray:
    """Separable Gaussian blur with edge padding."""
    r = max(1, int(3 * sigma))
    k = np.exp(-0.5 * (np.arange(-r, r + 1) / sigma) ** 2)
    k /= k.sum()
    p = np.pad(img, r, mode="edge")
    tmp = sum(k[i] * p[:, i:i + img.shape[1]] for i in range(2 * r + 1))
    return sum(k[i] * tmp[i:i + img.shape[0], :] for i in range(2 * r + 1))


def edge_mask(rgb: np.ndarray, fraction: float = 0.1, sigma: float = 1.0) -> np.ndarray:
    """Thin edge pixels of an image (H,W) or (H,W,C)."""
    gx, gy = _sobel(blur(luminance(rgb), sigma))
    mag = np.hypot(gx, gy)
    # Non-maximum suppression along the gradient direction, 4 bins.
    angle = (np.degrees(np.arctan2(gy, gx)) + 180.0) % 180.0
    p = np.pad(mag, 1)
    h, w = mag.shape
    neighbours = {
        0: (p[1:-1, :-2], p[1:-1, 2:]),      # horizontal gradient
        45: (p[:-2, :-2], p[2:, 2:]),        # y points down: up-left / down-right
        90: (p[:-2, 1:-1], p[2:, 1:-1]),     # vertical gradient
        135: (p[:-2, 2:], p[2:, :-2]),
    }
    bin_ = (np.round(angle / 45.0).astype(int) % 4) * 45
    keep = np.zeros((h, w), bool)
    for b, (a, c) in neighbours.items():
        sel = bin_ == b
        keep |= sel & (mag >= a) & (mag >= c)
    mag = np.where(keep, mag, 0.0)
    ridge = mag[mag > 0]
    if ridge.size == 0:
        return np.zeros((h, w), bool)
    return mag > fraction * np.percentile(ridge, 99.0)


def distance_transform(mask: np.ndarray, limit: int) -> np.ndarray:
    """Distance (px) from each pixel to the nearest True pixel, capped at ``limit``."""
    h, w = mask.shape
    big = float(limit + 1)
    # Vertical pass: distance to the nearest True pixel in the same column.
    g = np.full((h, w), big)
    run = np.full(w, big)
    for r in range(h):
        run = np.where(mask[r], 0.0, np.minimum(run + 1.0, big))
        g[r] = run
    run = np.full(w, big)
    for r in range(h - 1, -1, -1):
        run = np.where(mask[r], 0.0, np.minimum(run + 1.0, big))
        g[r] = np.minimum(g[r], run)
    # Horizontal pass: min over offsets dx of sqrt(dx^2 + g(x + dx)^2).
    g2 = g * g
    best = g2.copy()
    for dx in range(1, limit + 1):
        d2 = float(dx * dx)
        best[:, dx:] = np.minimum(best[:, dx:], g2[:, :-dx] + d2)
        best[:, :-dx] = np.minimum(best[:, :-dx], g2[:, dx:] + d2)
    return np.minimum(np.sqrt(best), float(limit))


def sample(grid: np.ndarray, xy: np.ndarray) -> np.ndarray:
    """Bilinear sample of ``grid`` (H,W) at pixel coordinates ``xy`` (N,2)."""
    h, w = grid.shape
    x = np.clip(xy[:, 0] - 0.5, 0.0, w - 1.0)
    y = np.clip(xy[:, 1] - 0.5, 0.0, h - 1.0)
    x0 = np.minimum(np.floor(x).astype(int), w - 2 if w > 1 else 0)
    y0 = np.minimum(np.floor(y).astype(int), h - 2 if h > 1 else 0)
    fx, fy = x - x0, y - y0
    x1, y1 = np.minimum(x0 + 1, w - 1), np.minimum(y0 + 1, h - 1)
    top = grid[y0, x0] * (1 - fx) + grid[y0, x1] * fx
    bot = grid[y1, x0] * (1 - fx) + grid[y1, x1] * fx
    return top * (1 - fy) + bot * fy
