"""The character's source: the package name of a request and the panel's source line.

bpy-free. `package_name` gives the `--package` value for a `.chf` file or the
game's default file of a gender; `source_line` gives the "Source: ..." text of
the builder panel from the build record of `scene.json` / the `--json` result
(`docs/decomposed-export-contract.md`, "Character build"). `build_options` gives
the request that makes the package of a build record again,
`request_name` its `--package` value, and `is_local_file` tells if its `.chf`
file can be read.
"""

from __future__ import annotations

import os
import re
from pathlib import Path, PureWindowsPath

# A package name may use ASCII letters, digits, `_` and `-` only (contract).
_NOT_ALLOWED = re.compile(r"[^A-Za-z0-9_-]+")
# What the exporter puts after the name of a package folder.
_LEVELS = re.compile(r"_LOD\d+_TEX\d+\Z")


def package_name(*, chf: str = "", gender: str = "") -> str:
    """The package name for a request: the file's stem, or `default_<gender>`."""
    if chf:
        # PureWindowsPath splits on "/" and "\\", so a path from either system works.
        stem = PureWindowsPath(chf).stem
        name = _NOT_ALLOWED.sub("_", stem).strip("_")
        return name or "character"
    return f"default_{gender}"


def source_line(build: dict | None) -> str:
    """'Source: Me.chf (female)' or 'Source: game default (male)'; '' with no record."""
    if not isinstance(build, dict):
        return ""
    source = build.get("source") or {}
    gender = str(build.get("gender") or "").lower()
    suffix = f" ({gender})" if gender else ""
    if source.get("kind") == "default":
        return f"Source: game default{suffix}"
    name = PureWindowsPath(str(source.get("file") or "")).name
    return f"Source: {name}{suffix}" if name else ""


def build_options(build: dict | None) -> dict:
    """The arguments of `operators.start_build` that ask for the package of the build record again."""
    build = build or {}
    source = build.get("source") or {}
    chf = str(source.get("file") or "") if source.get("kind") == "chf" else ""
    # The package's face choice set: other options are a package conflict (WOR-1671).
    choices = build.get("choices") or {}
    return {
        "chf": chf,
        "gender": "" if chf else str(build.get("gender") or "").lower(),
        "texture_mip": int(build.get("texture_mip") or 0),
        "choices": str(choices.get("set") or ""),
        "styles": [str(s) for s in choices.get("styles") or []],
    }


def is_local_file(path: str) -> bool:
    """A regular file, named by its full path on this computer. A path that starts with two slashes is not one,
    and is not looked up."""
    return bool(path[:2].strip("/\\")) and Path(path).is_absolute() and os.path.isfile(path)


def request_name(package_dir: str) -> str:
    """The `--package` value of the folder `Packages/<name>_LOD0_TEX<mip>`: the exporter writes each `_` as a space."""
    return _LEVELS.sub("", package_dir).replace(" ", "_")
