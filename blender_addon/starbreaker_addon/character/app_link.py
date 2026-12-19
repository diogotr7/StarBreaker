"""The link file that the StarBreaker app writes into the add-on (WOR-1674).

bpy-free. When the app installs the add-on it writes `app_link.json` into the
add-on folder: the path of the `starbreaker` program that came with the app
and the `Data.p4k` the app has open. `fill_preferences` copies each of them
into an add-on preference that is still empty, so the character builder finds
the program with no setup. A path the user set is never replaced, and a path
that does not name a file is not copied.
"""

from __future__ import annotations

import json
import os

LINK_FILE = "app_link.json"
LINKED_PREFERENCES = ("starbreaker_program", "data_p4k")
ADDON_DIR = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


def read_link(addon_dir: str = ADDON_DIR) -> dict[str, str]:
    """The link file's paths ({} when there is no readable link file)."""
    try:
        with open(os.path.join(addon_dir, LINK_FILE), encoding="utf-8") as handle:
            data = json.load(handle)
    except (OSError, ValueError):
        return {}
    if not isinstance(data, dict):
        return {}
    return {key: data[key] for key in LINKED_PREFERENCES if isinstance(data.get(key), str) and data[key]}


def fill_preferences(prefs, addon_dir: str = ADDON_DIR) -> list[str]:
    """Copy the link's paths into the empty preferences of `prefs`; return the names filled."""
    if prefs is None:
        return []
    filled = []
    for key, path in read_link(addon_dir).items():
        if not (getattr(prefs, key, "") or "").strip() and os.path.isfile(path):
            setattr(prefs, key, path)
            filled.append(key)
    return filled
