"""Section 4 (Armour, Clothes) from the game data: catalogue, slot rows, the next outfit.

bpy-free (WOR-1444; clothes WOR-1509). The add-on has no slot list: the rows come from the
`character build` result (`docs/decomposed-export-contract.md`, "Character
build"):

- `Catalogue.parse` / `load_catalogue`: the export root's `character_catalogue.json` (the armour
  pieces and garments with display name, type, category, set, sexes and the mesh asset of each
  sex; the slot word of each type).
- `not_exported`: the pieces whose mesh asset for a sex is not in the export root yet
  (a pick of one starts a longer export). `resolve_any_case`: the file of an
  export-root path in any case (the face choice images, WOR-1671).
- `slot_block`: the `outfit` block of `outfit.Outfit` for a result: one row for
  each wear port of the dressed character (`slots[]`) that accepts a catalogue
  type, with the piece on it (the `outfit` piece whose `port_path` is the
  slot's), its category (`armour` or `clothes`: section 4 shows one at a time),
  its slot word as the label (a type with no slot word: the port's name in the
  data, else the port name) and the piece that owns the port. A slot that a worn
  item hides (`hidden_by`: its `HiddenParts`, so an undersuit hides the clothes
  but head wear, a helmet the hat) has that item's name as its `reason`. When two
  rows share a word (a helmet port and a helmet hook), a row takes the port's
  name from the game data (`display_name`), else the word with the port name.
  A row's key (`port`) is its port path joined with "/". Its `anchor` is the
  bone the worn piece hangs on most (`armour_scene.slot_anchors`); an empty
  slot keeps the anchor of the `previous` rows' same port (none on a new character).
- `wear_after` / `wear_with_set`: the `--wear` list after a pick, a clear or a
  set. A piece that comes off takes the pieces worn on its ports with it.
- `plan_change`: from the outfit in the scene to the result's outfit, the
  garments (`garments`, by mesh asset) to remove, to add and to give another
  material file (rigid items: `gear_scene`);
  `zone_values`, `covered_assets` and `assets_of` (the objects the face choices
  hide, WOR-1671) for the hiding (`armour_scene`).
"""

from __future__ import annotations

import json
import os
from dataclasses import dataclass
from pathlib import Path
from typing import Any

CATALOGUE_FILE = "character_catalogue.json"
CATALOGUE_SCHEMA = "starbreaker.character_catalogue"
CATALOGUE_VERSION = 3
SEP = "/"
ARMOUR = "armour"  # the catalogue's `category` values
CLOTHES = "clothes"


@dataclass(frozen=True)
class Piece:
    key: str  # the class name (the CLI argument)
    name: str  # the display name from the game data
    type: str  # AttachDef.Type
    category: str  # ARMOUR or CLOTHES
    set: str  # the set key ("" = none)
    sexes: tuple[str, ...]
    mesh_assets: tuple[tuple[str, str], ...] = ()  # (sex, export-root path)

    def mesh_asset(self, sex: str) -> str:
        return dict(self.mesh_assets).get(sex, "")


class Catalogue:
    def __init__(self, pieces: list[Piece], slot_words: dict[str, str]) -> None:
        self.pieces = pieces
        self.slot_words = slot_words
        self._by_key = {p.key.lower(): p for p in pieces}

    @classmethod
    def parse(cls, text: str) -> Catalogue:
        value = json.loads(text)
        if value.get("schema") != CATALOGUE_SCHEMA or value.get("version") != CATALOGUE_VERSION:
            raise ValueError(
                f"The armour catalogue is {value.get('schema')} version {value.get('version')}; "
                f"this add-on reads {CATALOGUE_SCHEMA} version {CATALOGUE_VERSION}."
            )
        pieces = [
            Piece(str(p["class"]), str(p["display_name"]), str(p["type"]), str(p["category"]), str(p.get("set") or ""),
                  tuple(p.get("sexes") or ()), tuple(sorted((p.get("mesh_assets") or {}).items())))
            for p in value["pieces"]
        ]
        return cls(pieces, {str(k): str(v) for k, v in (value.get("slot_words") or {}).items()})

    @property
    def types(self) -> set[str]:
        return {p.type for p in self.pieces}

    def category(self, types: list[str]) -> str:
        """The category of the first of `types` that a piece has ("" = none)."""
        found = {p.type.lower(): p.category for p in self.pieces}
        return next((found[t.lower()] for t in types if t.lower() in found), "")

    def piece(self, key: str) -> Piece | None:
        return self._by_key.get(key.lower())

    def name(self, key: str) -> str:
        piece = self.piece(key)
        return piece.name if piece else key

    def choices(self, types: list[str], gender: str) -> list[Piece]:
        """The pieces a slot of `types` takes for `gender`, by display name."""
        wanted = {t.lower() for t in types}
        found = [p for p in self.pieces if p.type.lower() in wanted and gender in p.sexes]
        return sorted(found, key=lambda p: p.name.lower())

    def sets(self, gender: str) -> dict[str, list[Piece]]:
        """Set key to its pieces for `gender` (a set has two pieces or more; armour only)."""
        sets: dict[str, list[Piece]] = {}
        for piece in self.pieces:
            if piece.set and piece.category == ARMOUR and gender in piece.sexes:
                sets.setdefault(piece.set, []).append(piece)
        return {k: v for k, v in sorted(sets.items(), key=lambda kv: kv[0].lower()) if len(v) > 1}


_loaded: dict[str, tuple[float, Catalogue]] = {}


def load_catalogue(export_root: str) -> Catalogue:
    """The catalogue of an export root (read again when the file changes)."""
    path = Path(export_root) / CATALOGUE_FILE
    try:
        stamp = os.stat(path).st_mtime
    except OSError as exc:
        raise ValueError(f"The export folder has no armour and clothes catalogue ({path}): {exc.strerror}.") from exc
    cached = _loaded.get(str(path))
    if cached is None or cached[0] != stamp:
        cached = (stamp, Catalogue.parse(path.read_text(encoding="utf-8")))
        _loaded[str(path)] = cached
    return cached[1]


def _names(folder: Path, listed: dict[Path, dict[str, list[str]]]) -> dict[str, list[str]]:
    if folder not in listed:
        names: dict[str, list[str]] = {}
        for name in os.listdir(folder) if folder.is_dir() else ():
            names.setdefault(name.lower(), []).append(name)
        listed[folder] = names
    return listed[folder]


def _find_any_case(folder: Path, parts: list[str], listed: dict[Path, dict[str, list[str]]]) -> Path | None:
    if not parts:
        return folder if folder.is_file() else None
    for name in _names(folder, listed).get(parts[0].lower(), ()):
        found = _find_any_case(folder / name, parts[1:], listed)
        if found is not None:
            return found
    return None


def _exists_any_case(folder: Path, parts: list[str], listed: dict[Path, dict[str, list[str]]]) -> bool:
    return _find_any_case(folder, parts, listed) is not None


def resolve_any_case(export_root: str | Path, relative: str) -> Path | None:
    """The file of an export-root path, compared in any case (as `not_exported`)."""
    return _find_any_case(Path(export_root), relative.replace("\\", SEP).split(SEP), {})


def not_exported(pieces: list[Piece], sex: str, export_root: str) -> set[str]:
    """The keys of `pieces` whose mesh asset for `sex` is not in `export_root`.

    The path is compared in any case: the exporter gives a new file the case of
    the first file it stored in a folder (contract, "Character catalogue").
    Each folder is listed once.
    """
    listed: dict[Path, dict[str, list[str]]] = {}
    root = Path(export_root)
    return {
        p.key for p in pieces
        if p.mesh_asset(sex) and not _exists_any_case(root, p.mesh_asset(sex).split(SEP), listed)
    }


def _key(port_path: list[str]) -> str:
    return SEP.join(port_path)


def _worn(outfit: dict[str, Any] | None) -> list[dict[str, Any]]:
    outfit = outfit or {}
    return [p for kind in ("pieces", "rigid") for p in outfit.get(kind) or []]


def slot_block(
    result: dict[str, Any],
    catalogue: Catalogue,
    anchors: dict[str, str] | None = None,
    previous: dict[str, Any] | None = None,
) -> dict[str, Any]:
    """The `outfit.Outfit` block for a `character build` result (see the module doc).

    `anchors`: port key to the bone of the piece worn there; `previous`: the
    block it replaces.
    """
    anchors = anchors or {}
    before = {row["port"]: row.get("anchor") or "" for row in (previous or {}).get("slots") or []}
    types = {t.lower() for t in catalogue.types}
    worn = {_key(p["port_path"]): p for p in _worn(result.get("outfit"))}
    rows = []
    for slot in result.get("slots") or []:
        slot_types = [t for t in slot["types"] if t.lower() in types]
        if not slot_types:
            continue
        port = _key(slot["port_path"])
        piece = worn.get(port)
        word = catalogue.slot_words.get(slot_types[0])
        label = word[:1].upper() + word[1:] if word else slot.get("display_name") or slot["port_path"][-1]
        hider = slot.get("hidden_by")
        rows.append({
            "port": port,
            "label": label,
            "category": catalogue.category(slot_types),
            "reason": f"Hidden by {catalogue.name(hider)}" if hider else "",
            "types": slot_types,
            "anchor": anchors.get(port) or before.get(port, ""),
            "owner": catalogue.name(slot["owner"]) if slot["owner"] else "",
            "current": {"class": piece["class"], "name": catalogue.name(piece["class"]),
                        "object": piece.get("object", "")} if piece else None,
        })
    names = {_key(s["port_path"]): s.get("display_name") or "" for s in result.get("slots") or []}
    def with_port(label: str, port: str) -> str:
        return f"{label} ({port.rsplit(SEP, 1)[-1]})"

    words = [row["label"] for row in rows]
    for row in rows:
        if words.count(row["label"]) > 1:
            row["label"] = names[row["port"]] or with_port(row["label"], row["port"])
    labels = [row["label"] for row in rows]
    for row in rows:
        if labels.count(row["label"]) > 1:  # two ports with one name in the data
            row["label"] = with_port(row["label"], row["port"])
    build = result.get("build") or {}
    return {"slots": rows, "package": result.get("package", ""), "gender": build.get("gender", "")}


def worn_classes(block: dict[str, Any]) -> list[str]:
    return [row["current"]["class"] for row in block.get("slots") or [] if row.get("current")]


def wear_after(block: dict[str, Any], port: str, key: str | None) -> list[str]:
    """The outfit with `key` on `port` (`None`: taken off), as a `--wear` list.

    The pieces on the ports of a piece that comes off come off too (an
    undersuit takes its core, arms, legs and helmet with it).
    """
    below = port + SEP
    wear = [
        row["current"]["class"]
        for row in block.get("slots") or []
        if row.get("current") and row["port"] != port and not row["port"].startswith(below)
    ]
    return wear + [key] if key else wear


def items(outfit: dict[str, Any] | None) -> dict[str, dict[str, Any]]:
    """The body, the garments and the rigid items of an `outfit` block, by mesh asset.

    The mesh asset is how the scene knows a piece: each object of a package
    records it (`starbreaker_mesh_asset`), and two worn items never share one.
    """
    outfit = outfit or {}
    found = [outfit.get("body"), *(outfit.get("pieces") or []), *(outfit.get("rigid") or [])]
    return {str(item["mesh_asset"]): item for item in found if item and item.get("mesh_asset")}


def garments(outfit: dict[str, Any] | None) -> dict[str, dict[str, Any]]:
    """The body and the garments of an `outfit` block, by mesh asset (no rigid item:
    the same rigid item can be on two ports, `gear_scene` knows them by object)."""
    outfit = outfit or {}
    found = [outfit.get("body"), *(outfit.get("pieces") or [])]
    return {str(item["mesh_asset"]): item for item in found if item and item.get("mesh_asset")}


@dataclass(frozen=True)
class OutfitChange:
    """What the scene must do to go from one outfit to the next (all by mesh asset)."""

    remove: list[str]  # items that came off
    add: list[str]  # items the scene does not have
    restyle: list[str]  # items in the scene that now use another material file


def plan_change(previous: dict[str, Any] | None, outfit: dict[str, Any], present: dict[str, str]) -> OutfitChange:
    """The change of the garments from `previous` to `outfit`; `present` maps the mesh
    assets in the scene to their material file. Rigid items are `gear_scene`'s."""
    old, new = garments(previous), garments(outfit)
    remove = [asset for asset in old if asset not in new and asset in present]
    add = [asset for asset in new if asset not in present]
    restyle = [
        asset for asset, item in new.items()
        if asset in present and item.get("material_sidecar") and present[asset] != item["material_sidecar"]
    ]
    return OutfitChange(remove, add, restyle)


def zone_values(zones: list[int]) -> list[int]:
    """`covered_zones` (u32 hashes) as the `starbreaker_zone` face values (the same bits as i32)."""
    return [z - (1 << 32) if z >= (1 << 31) else z for z in zones]


def assets_of(names: list[str] | set[str], outfit: dict[str, Any], scene: dict[str, Any]) -> set[str]:
    """The mesh assets of the package objects `names`.

    The names are package entity names (`scene.json`): the root (the head) and
    its children (head items, outfit items).
    """
    root = scene.get("root_entity") or {}
    assets = {str(root.get("entity_name")): root.get("mesh_asset")}
    for child in scene.get("children") or []:
        assets[str(child.get("entity_name"))] = child.get("mesh_asset")
    for item in items(outfit).values():
        assets[str(item.get("object"))] = item.get("mesh_asset")
    return {str(assets[name]) for name in names if assets.get(name)}


def covered_assets(outfit: dict[str, Any], scene: dict[str, Any]) -> set[str]:
    """The mesh assets of the objects that `outfit.covered_objects` hides."""
    return assets_of(outfit.get("covered_objects") or [], outfit, scene)


def wear_with_set(block: dict[str, Any], pieces: list[Piece]) -> list[str]:
    """The outfit with each piece of a set on its slot; the other slots keep theirs."""
    set_types = {p.type.lower() for p in pieces}
    keep = [
        row["current"]["class"]
        for row in block.get("slots") or []
        if row.get("current") and not set_types.intersection(t.lower() for t in row.get("types") or [])
    ]
    return keep + [p.key for p in pieces]
