"""Scene lighting mode, Game match or Realistic (WOR-1897; constants ``SCENE_LIGHTING_MODE_*``).

``lighting_mode`` reads the scene setting; the probe pass (``importer/environment_probes.py``) and
the area light pass (``importer/area_lights.py``) read it each time they run, at import and at each
material refresh. ``apply_lighting_mode`` runs the two passes again on every package of the scene
when the setting changes (the setting's update callback): each pass first undoes its last run, so a
switch in either direction restores the state of the other mode. The probe boxes and the fog take their
materials from the table of the exporter (``game_match_table.py``, WOR-3858): a switch builds one only for
an older file, or for a ship that the user moved.

``sync_game_match_flag`` writes the scene flag ``SCENE_GAME_MATCH_FLAG_PROP`` (1.0 in Game match)
that the emission gate of each material reads at render time (``importer/emission_gate.py``,
WOR-1973): a mode change, an import and a material refresh call it. It also sets the emission
sampling of the gated materials (``emission_gate.sync_emission_sampling``, WOR-2041), and hides
from the render the UI screens that show only in the seated pilot view (``sync_pilot_view_ui``,
WOR-2196): Game match compares are free-cam frames, where the game does not draw them.
"""

from __future__ import annotations

from typing import Any, Iterable

from .constants import (
    LIGHTING_MODE_GAME_MATCH,
    PILOT_VIEW_OWNER_TAGS,
    PROP_UI_PILOT_VIEW_HIDDEN,
    PROP_UI_PILOT_VIEW_ONLY,
    SCENE_GAME_MATCH_FLAG_PROP,
    SCENE_LIGHTING_MODE_DEFAULT,
    SCENE_LIGHTING_MODE_PROP,
)


def lighting_mode(context: Any) -> str:
    scene = getattr(context, "scene", None)
    return getattr(scene, SCENE_LIGHTING_MODE_PROP, SCENE_LIGHTING_MODE_DEFAULT)


def is_game_match(context: Any) -> bool:
    return lighting_mode(context) == LIGHTING_MODE_GAME_MATCH


def is_pilot_view_only(ui_binding: dict) -> bool:
    """True when the binding's UI owner shows only in the seated pilot view: its
    ``owner_visibility_tags`` holds a ``PILOT_VIEW_OWNER_TAGS`` tag (absent in older exports: none)."""
    tags = ui_binding.get("owner_visibility_tags") or []
    return any(tag in PILOT_VIEW_OWNER_TAGS for tag in tags if isinstance(tag, str))


def _undo_pilot_view_hide(obj: Any) -> None:
    """Show again an object this sync hid (recorded ``PROP_UI_PILOT_VIEW_HIDDEN``), drop the record."""
    if obj.get(PROP_UI_PILOT_VIEW_HIDDEN) is not None:
        obj.hide_render = False
        del obj[PROP_UI_PILOT_VIEW_HIDDEN]


def clear_pilot_view_mark(obj: Any) -> None:
    """Remove the pilot-view mark (a re-export dropped the tag) and undo a Game match hide."""
    _undo_pilot_view_hide(obj)
    if obj.get(PROP_UI_PILOT_VIEW_ONLY) is not None:
        del obj[PROP_UI_PILOT_VIEW_ONLY]


def sync_pilot_view_ui(objects: Iterable[Any], game_match: bool) -> int:
    """Hide from the render (Game match) each visible object marked ``PROP_UI_PILOT_VIEW_ONLY``,
    recording that hide; Realistic undoes only recorded hides, so an object hidden for another
    reason (port ``invisible``, damage/debris clone, the user) stays hidden. Returns the number
    of objects this sync hides in Game match."""
    count = 0
    for obj in objects:
        if not (game_match and obj.get(PROP_UI_PILOT_VIEW_ONLY)):
            _undo_pilot_view_hide(obj)
            continue
        if obj.get(PROP_UI_PILOT_VIEW_HIDDEN) is None:
            if obj.hide_render:
                continue
            obj.hide_render = True
            obj[PROP_UI_PILOT_VIEW_HIDDEN] = True
        count += 1
    return count


def sync_game_match_flag(context: Any, shown_before: dict | None = None) -> None:
    """Set the scene flag of the emission gate from the lighting mode (no scene: nothing renders),
    and the emission sampling of the gated materials to match. ``shown_before``: the
    ``emission_evenness.shown_slots`` from before a change of slots or meshes in the same mode. Only the
    materials that this change shows on other faces are then set."""
    scene = getattr(context, "scene", None)
    if scene is not None:
        game_match = is_game_match(context)
        scene[SCENE_GAME_MATCH_FLAG_PROP] = 1.0 if game_match else 0.0
        import bpy

        from .importer.emission_evenness import shown_slots
        from .importer.emission_gate import sync_emission_sampling
        from .old_export import materials_of_old_exports

        old = materials_of_old_exports(bpy.data.objects)
        materials = [m for m in bpy.data.materials if m not in old]
        if shown_before is not None:
            shown = shown_slots(bpy.data.objects)
            materials = [m for m in materials if shown.get(m.session_uid) != shown_before.get(m.session_uid)]
        sync_emission_sampling(materials, game_match, bpy.data.objects)
        sync_pilot_view_ui(bpy.data.objects, game_match)


def apply_lighting_mode(context: Any) -> int:
    """Run the probe, fog and area light passes again on each package root. Returns the root count.
    An old export (``old_export.py``) gets only the area lights: its materials stay as they are."""
    sync_game_match_flag(context)
    import bpy

    from .constants import PROP_PACKAGE_ROOT
    from .importer import PackageImporter
    from .material_handoff import set_package_mode
    from .old_export import is_old_export
    from .package_ops import _load_package_from_root

    roots = [obj for obj in bpy.data.objects if obj.get(PROP_PACKAGE_ROOT)]
    for root in roots:
        importer = PackageImporter(context, _load_package_from_root(root), package_root=root,
                                   create_template_collection=False)
        if not is_old_export(root):
            importer.apply_environment_probes(root)
            importer.apply_fog_volumes(root)  # the fog's probe ambient is Game match only (WOR-2467)
        importer.apply_area_lights(root)
        set_package_mode(root, lighting_mode(context))
    return len(roots)
