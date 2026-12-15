"""The last export folder of the character builder, kept between sessions (WOR-2044).

bpy-free. The scene's export folder (`state.StarBreakerCharacterState.export_root`)
is saved in the `.blend`, so a new file starts empty. Each folder the user sets
is also written to `character_builder.json` in a config folder (Blender's user
config, `state.py`); a scene with no folder of its own shows that one. A file
that is missing or unreadable, or a folder that no longer exists (a test's
temporary folder), gives "".
"""

from __future__ import annotations

import json
import os

FILE = "character_builder.json"
KEY = "export_root"


def read(config_dir: str) -> str:
    """The remembered folder ("" when there is none or it is gone)."""
    try:
        with open(os.path.join(config_dir, FILE), encoding="utf-8") as handle:
            data = json.load(handle)
    except (OSError, ValueError):
        return ""
    value = data.get(KEY) if isinstance(data, dict) else None
    return value if isinstance(value, str) and os.path.isdir(value) else ""


def write(config_dir: str, folder: str) -> None:
    """Remember `folder` (an absolute path)."""
    os.makedirs(config_dir, exist_ok=True)
    with open(os.path.join(config_dir, FILE), "w", encoding="utf-8") as handle:
        json.dump({KEY: folder}, handle)
