"""bpy-free: Star Engine's auto exposure, metered from a linear render (numpy).

Shared by the add-on (``view_exposure.py``, the Auto Exposure operator, WOR-1392) and the
shader compare renders (``scripts/shader_compare/render_shots.py``, WOR-1389).

The game exposes each frame from a 256-bucket histogram of log2 luminance
(``docs/game-tone-map-and-exposure.md``, "Auto-exposure"; WOR-1389). From the shader cache:

- ``Histogram``: buckets over log2 luminance ``[-14, 16]`` (``LogLumToBucketID``), each
  bucket read back at its centre (``BucketIDToLogLum``); the darkest and brightest
  ``nDiscardDark`` / ``nDiscardBright`` samples are dropped (``DiscardExtremities``); the
  metered value is the sample-weighted mean of the kept bucket centres (``ParallelReduce``).
- ``HistogramDebug``: a sample is weighted by the solid angle of its pixel
  (``CalcProjectedPixelArea``, ``QuantizeSolidAngle``).
- ``OpticsExposure``: ``EV = logLum + 3 + log2(1000)``; ``CalculateEVCompensation`` is
  piecewise linear in EV (breaks at 4, 8, 12); and, as ``RTT_CalculateLDRExposure`` spells
  out, ``exposure = clamp(0.18 / 2^(logTarget - evComp), minExposure, maxExposure)``.

The pass that puts these steps together (``ExposureAdaptationCS``) is read from frame
captures, and its constants are the defaults of the engine's ``r_Exposure*`` console
variables, read from ``StarCitizen.exe`` (``scripts/shader_compare/exe_cvar_defaults.py``
reads them again). ``ExposureParams`` defaults to the whole rule of game 5.0 (WOR-5008; the
doc, "The rule of game 5.0"):

- ``logLumAvg``: the mean after the discard, of the buckets within ``dynamic_range`` stops
  of the brightest one that is left.
- ``logLumMetered``: half of it is the light on the surfaces, and it stays between 1.5 stops
  under and one stop above ``logLumAvg`` (``metered_log_lum``). A planet scene has that light as a
  number (WOR-5018). Other scenes do not have it. 32 of 37 kept ship frames are at the upper
  limit, so there the limit stands in for it.
- the exposure is limited to ``[min_exposure, max_exposure]``.

``COMPARE_4_10_PARAMS`` is the meter for pictures of game 4.10. The pass's time adaptation
is left out: a screenshot is a settled frame.
"""

from __future__ import annotations

import math
from dataclasses import dataclass

import numpy as np

BUCKETS = 256
LOG_MIN, LOG_MAX = -14.0, 16.0
LOG_EPSILON = 1e-9
MIDDLE_GREY = 0.18
LOG2_LUMINANCE_TO_EV = 3.0
LOG2_HDR_LUMINANCE_SCALE = math.log2(1000.0)
REC709 = (0.2126, 0.7152, 0.0722)  # common.GetLuminance

# Engine CVar defaults (StarCitizen.exe 5.0.205, WOR-5003): (EV, evComp) of
# r_ExposureCompensationEV0/4/8/12/16; r_ExposureDiscardRatioDark / Bright;
# r_ExposureThresholdRange (stops); r_exposureIncidentBlendAmt; r_ExposureMultiplierMin / Max.
EV_COMPENSATION_POINTS = ((0.0, -4.0), (4.0, -3.0), (8.0, -1.0), (12.0, -0.5), (16.0, 0.5))
DISCARD_RATIO = 0.01
THRESHOLD_RANGE = 10.0
INCIDENT_BLEND = 0.5
MIN_EXPOSURE, MAX_EXPOSURE = 1e-4, 20.0
# The same curve in StarCitizen.exe 4.10.201 (WOR-1525). The other values are equal.
EV_COMPENSATION_POINTS_4_10 = ((0.0, -4.5), (4.0, -3.7), (8.0, -1.0), (12.0, 0.5), (16.0, 2.0))


def _segments(points) -> tuple[tuple[float, ...], tuple[float, ...]]:
    """Slopes and intercepts of the four segments joining the five CVar points."""
    slopes = tuple((y1 - y0) / (x1 - x0) for (x0, y0), (x1, y1) in zip(points, points[1:]))
    intercepts = tuple(y0 - s * x0 for s, (x0, y0) in zip(slopes, points))
    return slopes, intercepts


_SLOPES, _INTERCEPTS = _segments(EV_COMPENSATION_POINTS)


@dataclass(frozen=True)
class ExposureParams:
    """The constants of ``ExposureAdaptationCS``; the engine's CVar defaults in game 5.0.

    ``discard_dark`` / ``discard_bright`` are fractions of the frame's total weight
    (the engine's counts are in quantized solid angle, whose scale is unknown).
    ``incident_blend`` is the share of the light on the surfaces (``IncidentBlendAmt``); 0 is a
    meter of the picture alone.
    """

    slopes: tuple[float, float, float, float] = _SLOPES
    intercepts: tuple[float, float, float, float] = _INTERCEPTS
    discard_dark: float = DISCARD_RATIO
    discard_bright: float = DISCARD_RATIO
    dynamic_range: float = THRESHOLD_RANGE
    incident_blend: float = INCIDENT_BLEND
    min_exposure: float = MIN_EXPOSURE
    max_exposure: float = MAX_EXPOSURE


# No EV compensation, no discard, no range, no clamp: the shader's rule alone (meters to 0.18).
NEUTRAL_PARAMS = ExposureParams((0.0,) * 4, (0.0,) * 4, 0.0, 0.0, math.inf, 0.0, 0.0, math.inf)

# For a compare with the kept pictures of game 4.10 (``scripts/shader_compare``): the curve of
# 4.10 on the plain mean, the meter that every earlier compare result was made with.
COMPARE_4_10_PARAMS = ExposureParams(
    *_segments(EV_COMPENSATION_POINTS_4_10), dynamic_range=math.inf, incident_blend=0.0,
    min_exposure=0.0, max_exposure=math.inf)


@dataclass(frozen=True)
class Metering:
    log_lum_avg: float  # ``logLumAvg``: the picture alone, which the DBA_GLOBAL screens read
    log_lum_metered: float
    ev: float
    ev_compensation: float
    unclamped_exposure: float
    exposure: float
    # Weight fraction in bucket 0 (log2 luminance below -13.88, black included), before any
    # discard: a black backdrop counts at full weight and raises the exposure (WOR-1389).
    bucket0_fraction: float
    # ``ExposureState.adaptedLuminance`` of the settled frame, ``2^(logLum - evComp)`` =
    # ``0.18 / unclamped_exposure`` (``HistogramDebug``): the scale of the DBA_GLOBAL
    # emission (``GetGlobalDBAMultiplier_HDR``, WOR-1547).
    adapted_luminance: float

    def as_dict(self) -> dict:
        return {k: round(v, 6) for k, v in self.__dict__.items()}


def log_lum_to_bucket(log_lum: np.ndarray) -> np.ndarray:
    """``Histogram.LogLumToBucketID`` (the top edge falls in the last bucket)."""
    t = np.clip((log_lum - LOG_MIN) / (LOG_MAX - LOG_MIN), 0.0, 1.0)
    return np.minimum(np.floor(t * BUCKETS).astype(np.int64), BUCKETS - 1)


def bucket_log_lum(bucket: int) -> float:
    """``Histogram.BucketIDToLogLum``: the centre of a bucket."""
    return LOG_MIN + (bucket + 0.5) / BUCKETS * (LOG_MAX - LOG_MIN)


def pixel_solid_angle(width: int, height: int, fov_deg: float) -> np.ndarray:
    """Solid angle (sr) of each pixel of a pinhole camera with a horizontal field of view."""
    focal = (width / 2.0) / math.tan(math.radians(fov_deg) / 2.0)
    x = np.arange(width) + 0.5 - width / 2.0
    y = np.arange(height) + 0.5 - height / 2.0
    r2 = x[None, :] ** 2 + y[:, None] ** 2 + focal**2
    return focal / r2**1.5


def ev_compensation(ev: float, params: ExposureParams) -> float:
    """``OpticsExposure.CalculateEVCompensation`` (no manual blend)."""
    i = 0 if ev < 4.0 else 1 if ev < 8.0 else 2 if ev < 12.0 else 3
    return params.slopes[i] * ev + params.intercepts[i]


def _discard(counts: np.ndarray, dark: float, bright: float) -> np.ndarray:
    """``Histogram.DiscardExtremities`` on every bucket."""
    cdf = np.cumsum(counts)
    left = np.concatenate(([0.0], cdf[:-1]))
    right = cdf[-1] - cdf
    drop = np.maximum(dark - left, 0.0) + np.maximum(bright - right, 0.0)
    return np.maximum(counts - drop, 0.0)


def _within_range(counts: np.ndarray, dynamic_range: float) -> np.ndarray:
    """Drop the buckets more than ``dynamic_range`` stops under the brightest one that is left."""
    brightest = bucket_log_lum(int(np.flatnonzero(counts)[-1]))
    t = min(max((brightest - dynamic_range - LOG_MIN) / (LOG_MAX - LOG_MIN), 0.0), 1.0)
    kept = counts.copy()
    kept[: math.floor(t * BUCKETS)] = 0.0  # ``thresholdBucket``
    return kept


def metered_log_lum(log_lum_avg: float, params: ExposureParams, light_on_ground: float | None) -> float:
    """``logLumMetered`` of meter mode 3. ``light_on_ground`` is the mean luminance of the light on the
    surfaces, in the unit of the picture; ``None`` (not known) gives the upper limit."""
    blend = params.incident_blend
    highest = log_lum_avg + 2.0 * blend
    if light_on_ground is None:
        return highest
    incident = math.log2(max(MIDDLE_GREY * light_on_ground, 2.0**LOG_MIN))
    mixed = log_lum_avg + blend * (incident - log_lum_avg)
    return min(max(mixed, log_lum_avg - 3.0 * blend), highest)


def auto_exposure(linear_rgb: np.ndarray, fov_deg: float, params: ExposureParams | None = None,
                  light_on_ground: float | None = None) -> Metering:
    """Meter an (H, W, 3) linear scene colour the way the engine does; return the exposure."""
    params = params or ExposureParams()
    height, width = linear_rgb.shape[:2]
    lum = np.tensordot(np.maximum(linear_rgb[..., :3], 0.0), np.array(REC709), axes=([-1], [0]))
    buckets = log_lum_to_bucket(np.log2(np.maximum(lum, LOG_EPSILON)))
    weights = pixel_solid_angle(width, height, fov_deg)
    counts = np.bincount(buckets.ravel(), weights=weights.ravel(), minlength=BUCKETS)
    total = counts.sum()
    bucket0 = float(counts[0] / total)
    counts = _discard(counts, params.discard_dark * total, params.discard_bright * total)
    counts = _within_range(counts, params.dynamic_range)
    centres = np.array([bucket_log_lum(b) for b in range(BUCKETS)])
    log_lum_avg = float((counts * centres).sum() / counts.sum())
    log_lum = metered_log_lum(log_lum_avg, params, light_on_ground)
    ev = log_lum + LOG2_LUMINANCE_TO_EV + LOG2_HDR_LUMINANCE_SCALE
    comp = ev_compensation(ev, params)
    unclamped = MIDDLE_GREY / 2.0 ** (log_lum - comp)
    exposure = min(max(unclamped, params.min_exposure), params.max_exposure)
    return Metering(log_lum_avg, log_lum, ev, comp, unclamped, exposure, bucket0, 2.0 ** (log_lum - comp))
