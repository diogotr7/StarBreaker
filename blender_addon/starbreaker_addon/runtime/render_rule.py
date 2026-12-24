"""The owner's rule for every Cycles render (WOR-1317, 15 Dec 2026; WOR-1986). bpy-free.

Denoise is always on and runs on the GPU (OpenImageDenoise with ``denoising_use_gpu``).
64 samples is the normal value, 256 the maximum. Noise that stays at 256 with denoise
is a scene or light-sampling fault: find it, do not raise samples.

The only exception: data renders (1-sample position/normal/ID passes for a camera solve,
a probe that reads pixel values). They are not pictures, and denoise would change their
values; those do not call this module.

``denoising_use_gpu`` alone is not enough: Cycles denoises on a GPU only when a GPU device
is on in the Cycles preferences, else it falls back to the CPU without a message (Blender
5.3.1, ``--debug-cycles`` "Denoising on:"). A CPU render denoises on the GPU when one is on.

- ``check_samples(n)``: the sample count, or ``ValueError`` outside 1..256.
- ``enable_gpu_devices(prefs)``: turn on the OptiX (else CUDA) devices in the Cycles add-on
  preferences; returns the kind, or ``"CPU"`` when there is none.
- ``apply_render_rule(cycles, samples, prefs)``: samples and the GPU denoiser on a scene's
  ``cycles`` settings (with ``prefs``, the GPU devices too); returns what it set, for a report.
- ``match_viewport_denoise(cycles)``: the viewport (``preview_*``) denoise takes the F12 on/off,
  prefilter, quality and passes. Blender's viewport defaults are weaker (prefilter Fast, quality
  Balanced, albedo-only passes), so a viewport at 64 samples was blotchy where F12 was clean
  (WOR-2640). The viewport denoiser and its GPU switch are not copied: Blender's F12 default is
  OpenImageDenoise on the CPU, which is slower in the viewport. An exported scene already has
  OpenImageDenoise on the GPU there (``starbreaker-blend``). The add-on runs it when a package
  scene opens.
  ``apply_render_rule`` leaves the viewport alone: the exposure meter applies the rule for one
  render and puts back only the F12 settings.
"""

from __future__ import annotations

DEFAULT_SAMPLES = 64
MAX_SAMPLES = 256
DENOISER = "OPENIMAGEDENOISE"


def check_samples(samples) -> int:
    samples = int(samples)
    if not 1 <= samples <= MAX_SAMPLES:
        raise ValueError(f"{samples} samples: the render rule allows 1 to {MAX_SAMPLES} "
                         f"(default {DEFAULT_SAMPLES}, denoise on). Noise left at {MAX_SAMPLES} "
                         "with denoise is a scene or light fault, not a sample count.")
    return samples


def enable_gpu_devices(prefs) -> str:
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


def apply_render_rule(cycles, samples=DEFAULT_SAMPLES, prefs=None) -> dict:
    samples = check_samples(samples)
    gpu = enable_gpu_devices(prefs) if prefs is not None else None
    cycles.samples = samples
    cycles.use_denoising = True
    cycles.denoiser = DENOISER
    cycles.denoising_use_gpu = True
    # None: the caller did not pass the preferences, so the GPU state is not known here.
    return {"samples": samples, "denoise": True, "denoiser": DENOISER,
            "denoiser_gpu": None if gpu is None else gpu != "CPU"}


_VIEWPORT_DENOISE = (
    ("use_preview_denoising", "use_denoising"),
    ("preview_denoising_prefilter", "denoising_prefilter"),
    ("preview_denoising_quality", "denoising_quality"),
    ("preview_denoising_input_passes", "denoising_input_passes"),
)


def match_viewport_denoise(cycles) -> None:
    for viewport, final in _VIEWPORT_DENOISE:
        setattr(cycles, viewport, getattr(cycles, final))
