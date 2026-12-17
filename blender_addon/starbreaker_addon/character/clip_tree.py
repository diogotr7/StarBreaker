"""The clip browser of section 6: the catalogue's clips as a folder tree (WOR-2275). bpy-free.

The categories come from the data: each clip sits in the folder of its id
(`animations/characters/human/male_v7/emotes/...`). `ClipTree(clips)` files
the clips by folder (lower case). Its root is the folder every clip shares; a
folder with no clips of its own and one subfolder joins that subfolder in one
row (`characters/human/male_v7`), so no row is a dead end.

`ClipTree.rows(folder)` lists a folder's subfolders (with the number of clips
below each) and then its own clips; `ClipTree.search(folder, text)` the clips
below a folder whose path holds every word of `text`; `ClipTree.trail(folder)`
the folders from the root to it (the breadcrumb). `kind_of` tells a pose (one
frame) from an animation. `trim(rows)` leaves out the name start every clip
row shares (`pu_gsecrpilot01_m_`), so the part that tells them apart shows in
a narrow list. `wrap(text, fits)` cuts a long clip name after its
`_` so that each line fits.
"""

from __future__ import annotations

import os
from dataclasses import dataclass
from typing import Callable, Iterable

from .clips import Clip

FOLDER, CLIP = "FOLDER", "CLIP"
POSE, ANIMATION = "POSE", "ANIMATION"


@dataclass(frozen=True)
class Row:
    kind: str  # FOLDER or CLIP
    key: str  # the folder path, or the clip id
    label: str  # the folder path below the shown folder, or the clip name
    count: int  # clips below a folder; frames of a clip


def folder_of(clip: Clip) -> str:
    return clip.id.replace("\\", "/").lower().rpartition("/")[0]


def kind_of(clip: Clip) -> str:
    """POSE for a one-frame clip, else ANIMATION."""
    return POSE if clip.frames <= 1 else ANIMATION


def _parts(path: str) -> list[str]:
    return [p for p in path.split("/") if p]


def _parent(path: str) -> str:
    return path.rpartition("/")[0]


class ClipTree:
    def __init__(self, clips: Iterable[Clip]) -> None:
        self._own: dict[str, list[Clip]] = {}
        for clip in clips:
            self._own.setdefault(folder_of(clip), []).append(clip)
        for own in self._own.values():
            own.sort(key=lambda c: c.name.lower())
        folders = list(self._own)
        shared = _parts(folders[0]) if folders else []
        for folder in folders[1:]:
            parts = _parts(folder)
            n = 0
            while n < min(len(shared), len(parts)) and shared[n] == parts[n]:
                n += 1
            shared = shared[:n]
        self.root = "/".join(shared)
        self._children: dict[str, set[str]] = {}
        self._below: dict[str, int] = {}
        for folder, own in self._own.items():
            path = folder
            self._below[path] = self._below.get(path, 0) + len(own)
            while path != self.root:
                parent = _parent(path)
                self._children.setdefault(parent, set()).add(path)
                self._below[parent] = self._below.get(parent, 0) + len(own)
                path = parent

    def count(self, folder: str) -> int:
        """The clips in and below `folder`."""
        return self._below.get(folder, 0)

    def has(self, folder: str) -> bool:
        return folder in self._below

    def _step(self, folder: str) -> str:
        """`folder`, or the folder it joins: no clips of its own and one subfolder."""
        while not self._own.get(folder) and len(self._children.get(folder, ())) == 1:
            folder = next(iter(self._children[folder]))
        return folder

    def start(self) -> str:
        """The first folder the browser shows: the root, joined to its one subfolder."""
        return self._step(self.root)

    def rows(self, folder: str) -> list[Row]:
        """The subfolders of `folder` (by name), then its own clips (by name)."""
        prefix = len(folder) + 1 if folder else 0
        shown = sorted(self._step(child) for child in self._children.get(folder, ()))
        rows = [Row(FOLDER, sub, sub[prefix:], self.count(sub)) for sub in shown]
        rows += [Row(CLIP, c.id, c.name, c.frames) for c in self._own.get(folder, ())]
        return rows

    def search(self, folder: str, text: str) -> list[Row]:
        """The clips in and below `folder` whose folder or name hold every word of `text` (any case), by name."""
        words = text.lower().split()
        found = []
        for path, own in self._own.items():
            if folder and path != folder and not path.startswith(folder + "/"):
                continue
            for clip in own:
                where = f"{path[len(folder):]}/{clip.name.lower()}"
                if all(word in where for word in words):
                    found.append(clip)
        found.sort(key=lambda c: c.name.lower())
        return [Row(CLIP, c.id, c.name, c.frames) for c in found]

    def trail(self, folder: str) -> list[tuple[str, str]]:
        """(folder, label) from the start folder to `folder`, along the shown rows."""
        path = self.start()
        trail = [(path, path.rpartition("/")[2] or path)]
        while path != folder and folder.startswith(path + "/" if path else ""):
            nxt = next((self._step(c) for c in self._children.get(path, ())
                        if folder == c or folder.startswith(c + "/")), None)
            if nxt is None:
                break
            trail.append((nxt, nxt[len(path) + 1 if path else 0:]))
            path = nxt
        return trail

    def up(self, folder: str) -> str:
        """The folder above `folder` in the trail (the start folder stays)."""
        trail = self.trail(folder)
        return trail[-2][0] if len(trail) > 1 else trail[0][0]


def trim(rows: list[Row]) -> tuple[str, list[Row]]:
    """The start up to an `_` that two or more clip rows all share ("" if none), and the rows without it."""
    names = [r.label for r in rows if r.kind == CLIP]
    start = os.path.commonprefix(names) if len(names) > 1 else ""
    start = start[:start.rfind("_") + 1]
    if not start or any(len(name) == len(start) for name in names):
        return "", rows
    cut = len(start)
    return start, [Row(r.kind, r.key, r.label[cut:], r.count) if r.kind == CLIP else r for r in rows]


def wrap(text: str, fits: Callable[[str], bool]) -> list[str]:
    """`text` in lines that `fits`, cut after `_` (a part longer than a line gets a line of its own)."""
    parts = [p + "_" for p in text.split("_")]
    parts[-1] = parts[-1][:-1]
    lines: list[str] = []
    line = ""
    for part in parts:
        if line and not fits(line + part):
            lines.append(line)
            line = part
        else:
            line += part
    if line or not lines:
        lines.append(line)
    return lines
