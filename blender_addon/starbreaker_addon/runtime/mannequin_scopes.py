"""bpy-free: the option a Mannequin fragment plays in each of its scopes (WOR-1407).

A fragment (``Landing_Gear``) has several options. Mannequin plays one option per scope:
the option whose tags are all set on the scope (``ScopeDefs`` ``Tags`` in the
ControllerDef, exported as the fragment's ``scope_defs``, WOR-1409), the most specific one
when several match. Scopes stack by layer, so a higher layer wins a bone both animate.
A ship whose gears each have a body-side clip (tagged for that gear's ``_Body`` scope)
needs all of them to stand on its gear.

Each entity runs its own controller: a fragment several items carry (``SeatState`` on a
seat and on the arms it drives) plays in each of them, grouped by ``owner_entity``
(WOR-1856).
"""

from __future__ import annotations

from typing import Any


def _lower_set(values: Any) -> frozenset[str]:
    if not isinstance(values, list):
        return frozenset()
    return frozenset(str(value).strip().lower() for value in values if str(value).strip())


def fragment_scope_options(
    clips: list[dict[str, Any]], fragment: str, frag_tag: str
) -> list[tuple[str, int]]:
    """``(clip name, fragment index)`` of the option each scope plays, lowest layer first.

    A clip chosen by several scopes is listed once. Raises ``ValueError`` when the
    fragment has no option with ``frag_tag`` or the export has no ``scope_defs``."""
    fragment_key, tag_key = fragment.strip().lower(), frag_tag.strip().lower()
    # Each entity has its own controller (``owner_entity``; the root has none), so each
    # owner plays its own option in its own scopes (WOR-1856).
    by_owner: dict[str, list[tuple[str, int, dict[str, Any]]]] = {}
    for clip in clips:
        name = str(clip.get("name", "")).strip()
        owner = str(clip.get("owner_entity") or "")
        for index, record in enumerate(clip.get("fragments") or []):
            if not (name and isinstance(record, dict)):
                continue
            if str(record.get("fragment", "")).strip().lower() != fragment_key:
                continue
            if _lower_set(record.get("frag_tags")) <= {tag_key}:  # an option's frag tags: a subset of the request
                by_owner.setdefault(owner, []).append((name, index, record))
    if not by_owner:
        raise ValueError(f"fragment {fragment}/{frag_tag} has no option in the package")
    chosen: list[tuple[int, str, int, str, int]] = []
    for owner, options in by_owner.items():
        scope_defs = next((r["scope_defs"] for _, _, r in options if isinstance(r.get("scope_defs"), list)), None)
        if scope_defs is None:
            raise ValueError(f"fragment {fragment} has no scope_defs: re-export the package (WOR-1409)")
        for order, scope in enumerate(scope_defs):
            scope_tags = _lower_set(scope.get("tags"))
            matching = [(len(_lower_set(r.get("tags"))) + len(_lower_set(r.get("frag_tags"))),
                         _option_weight(r), -position, name, index)
                        for position, (name, index, r) in enumerate(options)
                        if _lower_set(r.get("tags")) <= scope_tags]
            if matching:
                *_, name, index = max(matching)
                chosen.append((int(scope.get("layer", 0)), owner, order, name, index))
    seen: set[str] = set()
    result: list[tuple[str, int]] = []
    for *_, name, index in sorted(chosen):
        if name not in seen:
            seen.add(name)
            result.append((name, index))
    return result


def _option_weight(record: dict[str, Any]) -> float:
    """An option with no ``OptionWeight`` in its ADB weighs 1 (an older export wrote ``null``)."""
    weight = record.get("option_weight")
    return 1.0 if weight is None else float(weight)


def skeleton_key(path: str | None) -> str:
    return (path or "").replace("\\", "/").casefold().removeprefix("data/")


def rig_scope_options(clips, fragment, tag, scope, skeleton):
    """Clips for the selected authored option, restricted to one skeleton."""
    options = []
    scope_tags = _lower_set(scope.get("tags"))
    for clip in clips:
        if clip.get("owner_entity"):
            continue
        for record in clip.get("fragments", ()):
            if record.get("fragment", "").casefold() != fragment.casefold():
                continue
            tags = _lower_set(record.get("tags"))
            frag_tags = _lower_set(record.get("frag_tags"))
            if not tags <= scope_tags or not frag_tags <= {tag.casefold()}:
                continue
            if record.get("scopes") and scope["name"] not in record["scopes"]:
                continue
            options.append(((len(tags) + len(frag_tags), _option_weight(record)), clip, record))

    if not options or not skeleton:
        return []
    _, _, selected = max(options, key=lambda entry: entry[0])
    result = []
    for _, clip, record in options:
        guid = selected.get("guid")
        same_option = record.get("guid") == guid if guid else record == selected
        rig_sources = {skeleton_key(source.get("skeleton_path")) for source in clip.get("sources", ())}
        if same_option and skeleton in rig_sources:
            result.append((clip, record))
    return result
