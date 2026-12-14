"""Scene lighting mode, Game match or Realistic (WOR-1897; constants ``SCENE_LIGHTING_MODE_*``).

``lighting_mode`` reads the scene setting; the probe pass (``importer/environment_probes.py``) and
the area light pass (``importer/area_lights.py``) read it each time they run, at import and at each
material refresh. ``apply_lighting_mode`` runs the two passes again on every package of the scene
when the setting changes (the setting's update callback): each pass first undoes its last run, so a
switch in either direction restores the state of the other mode. No material is rebuilt.
"""

from __future__ import annotations

from typing import Any

from .constants import LIGHTING_MODE_GAME_MATCH, SCENE_LIGHTING_MODE_DEFAULT, SCENE_LIGHTING_MODE_PROP


def lighting_mode(context: Any) -> str:
    scene = getattr(context, "scene", None)
    return getattr(scene, SCENE_LIGHTING_MODE_PROP, SCENE_LIGHTING_MODE_DEFAULT)


def is_game_match(context: Any) -> bool:
    return lighting_mode(context) == LIGHTING_MODE_GAME_MATCH


def apply_lighting_mode(context: Any) -> int:
    """Run the probe and area light passes again on each package root. Returns the root count."""
    import bpy

    from .constants import PROP_PACKAGE_ROOT
    from .importer import PackageImporter
    from .package_ops import _load_package_from_root

    roots = [obj for obj in bpy.data.objects if obj.get(PROP_PACKAGE_ROOT)]
    for root in roots:
        importer = PackageImporter(context, _load_package_from_root(root), package_root=root,
                                   create_template_collection=False)
        importer.apply_environment_probes(root)
        importer.apply_area_lights(root)
    return len(roots)
