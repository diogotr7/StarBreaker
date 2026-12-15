"""A Blender user config folder of its own for each test Blender (WOR-2049).

Setting the character builder's export folder writes
`<Blender user config>/starbreaker/character_builder.json` (WOR-2044). A probe
run with the developer's own config replaces their remembered folder with a
temporary one. `env(folder)` is the environment of a test Blender that uses
`folder` instead (`BLENDER_USER_CONFIG`). `require_own()`, called by a probe
inside Blender, stops a run that has no `BLENDER_USER_CONFIG` (a probe or
screens script started by hand). No bpy: runners and probes both import it.
"""

from __future__ import annotations

import os
from pathlib import Path

VAR = "BLENDER_USER_CONFIG"


def env(folder: str | os.PathLike[str]) -> dict[str, str]:
    """`os.environ` with Blender's user config in `folder` (a test's own folder)."""
    return dict(os.environ, **{VAR: str(Path(folder))})


def require_own() -> None:
    """Stop unless this Blender was given a user config folder (`env`)."""
    if not os.environ.get(VAR):
        raise SystemExit(
            f"{VAR} is not set: this probe sets the character export folder, which Blender "
            f"remembers in its user config. Set {VAR} to a scratch folder (WOR-2049)."
        )
