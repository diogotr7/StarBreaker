"""The character's source: the package name of a request and the panel's source line.

bpy-free. `package_name` gives the `--package` value for a `.chf` file or the
game's default file of a gender; `source_line` gives the "Source: ..." text of
the builder panel from the build record of `scene.json` / the `--json` result
(`docs/decomposed-export-contract.md`, "Character build").
"""

from __future__ import annotations

import re
from pathlib import PureWindowsPath

# A package name may use ASCII letters, digits, `_` and `-` only (contract).
_NOT_ALLOWED = re.compile(r"[^A-Za-z0-9_-]+")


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
