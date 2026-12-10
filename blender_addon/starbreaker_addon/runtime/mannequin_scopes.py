"""bpy-free: the option a Mannequin fragment plays in each of its scopes (WOR-1407).

A fragment (``Landing_Gear``) has several options. Mannequin plays one option per scope:
the option whose tags are all set on the scope (``ScopeDefs`` ``Tags`` in the
ControllerDef, exported as the fragment's ``scope_defs``, WOR-1409), the most specific one
when several match. Scopes stack by layer, so a higher layer wins a bone both animate.
A ship whose gears each have a body-side clip (tagged for that gear's ``_Body`` scope)
needs all of them to stand on its gear.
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
    options: list[tuple[str, int, dict[str, Any]]] = []
    for clip in clips:
        name = str(clip.get("name", "")).strip()
        for index, record in enumerate(clip.get("fragments") or []):
            if not (name and isinstance(record, dict)):
                continue
            if str(record.get("fragment", "")).strip().lower() != fragment_key:
                continue
            if _lower_set(record.get("frag_tags")) <= {tag_key}:  # an option's frag tags: a subset of the request
                options.append((name, index, record))
    if not options:
        raise ValueError(f"fragment {fragment}/{frag_tag} has no option in the package")
    scope_defs = next((r["scope_defs"] for _, _, r in options if isinstance(r.get("scope_defs"), list)), None)
    if scope_defs is None:
        raise ValueError(f"fragment {fragment} has no scope_defs: re-export the package (WOR-1409)")

    chosen: list[tuple[int, int, str, int]] = []
    for order, scope in enumerate(scope_defs):
        scope_tags = _lower_set(scope.get("tags"))
        matching = [(len(_lower_set(r.get("tags"))) + len(_lower_set(r.get("frag_tags"))),
                     float(r.get("option_weight", 1.0)), -position, name, index)
                    for position, (name, index, r) in enumerate(options)
                    if _lower_set(r.get("tags")) <= scope_tags]
        if matching:
            *_, name, index = max(matching)
            chosen.append((int(scope.get("layer", 0)), order, name, index))
    seen: set[str] = set()
    result: list[tuple[str, int]] = []
    for _, _, name, index in sorted(chosen):
        if name not in seen:
            seen.add(name)
            result.append((name, index))
    return result
