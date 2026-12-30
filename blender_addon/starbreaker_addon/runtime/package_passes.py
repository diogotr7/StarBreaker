"""The passes that the add-on runs on a package that the exporter finished (WOR-3924).

The exporter writes each material and the state of the Realistic lighting mode. What is left for the add-on
depends on the scene: the mode of the scene, its sliders, its light limit, and a change of the outfit or the hair.
No pass makes a material. A slot or a step that the exporter did not finish is a fault of the export
(``old_export.fault_message``), and the add-on does not repair it.

- ``complete_package(context, root)``: after a file opens or an append. It runs the steps of
  ``material_handoff.PACKAGE_PASSES`` that are not finished in this scene. On an export that is finished, in a new
  scene, there are none, and it reads no package file.
- ``run_passes(context, root, names)``: the named passes, in their order. The mark of a pass goes first and comes
  back at the end, so one that an error stops runs again on the next open.
- ``link_duplicates(context)``: after the user duplicated a ship in Game match. One that fails does not stop the others.
- ``PackagePasses``: the passes that need the records of ``scene.json``.
"""

from __future__ import annotations

import traceback
from typing import Any, Callable, Iterable

from . import package_settings
from .constants import PROP_PACKAGE_ROOT
from .container_scope import separate_lamp_data
from .importer.area_lights import AreaLightsMixin, has_links_of_another_ship, remove_area_lights
from .importer.environment_probes import EnvironmentProbesMixin
from .importer.fog_volumes import FogVolumesMixin
from .importer.shared_groups import merge_double_groups
from .importer.skin_medium import apply_skin_media
from .lighting_mode import is_game_match, lighting_mode, sync_game_match_flag
from .material_handoff import AREA_LIGHTS, PACKAGE_PASSES, finished_steps, set_package_mode, set_steps_finished, steps_to_run
from .old_export import is_old_export
from .paint_lamps import lamps_are_open
from .paint_table import has_paint_table
from .parallax import sync_parallax
from .projected_decal_control import sync_projected_decals
from .skybox_world import apply_package_world
from .transparent_depth import apply_to_context as apply_transparent_depth


class PackagePasses(EnvironmentProbesMixin, FogVolumesMixin, AreaLightsMixin):
    """A package in the scene of ``context``, with the records of its ``scene.json``."""

    def __init__(self, context: Any, package_root: Any) -> None:
        from .package_ops import _load_package_from_root

        self.context, self.package_root = context, package_root
        separate_lamp_data(package_root, context.scene.objects)
        self.package = _load_package_from_root(package_root)


def _sync_engine_glow(package_root: Any) -> None:
    from .package_ops import engine_glow_control_enabled, sync_engine_glow

    if has_paint_table(package_root):
        package_settings.take_off_glow(package_root)  # ``_sync_settings`` puts it on again
    elif engine_glow_control_enabled(package_root):
        sync_engine_glow(package_root)


def _sync_shared_glow(package_root: Any) -> None:
    from .package_ops import apply_shared_glow_to_package_root, shared_glow_control_enabled, shared_glow_strength

    if has_paint_table(package_root):
        package_settings.take_off_glow(package_root)
    elif shared_glow_control_enabled(package_root):
        apply_shared_glow_to_package_root(package_root, shared_glow_strength(package_root))


def _sync_settings(context: Any, package_root: Any) -> None:
    """After the passes that copy or change what the slots show, and before the emission sampling."""
    package_settings.sync_wear(package_root)
    if has_paint_table(package_root):
        package_settings.sync_glow(package_root, sample=False)
    sync_parallax(context.scene)
    sync_projected_decals(context.scene)
    sync_game_match_flag(context)


#: The call of each pass, by its name in ``material_handoff.PACKAGE_PASSES``. Each one is idempotent. A step that is
#: not here is the exporter's alone. ``package`` is a function: only some passes read the files of the package.
_CALLS: dict[str, Callable[[Any, Any, Callable[[], PackagePasses]], Any]] = {
    "engine_glow": lambda context, root, package: _sync_engine_glow(root),
    "shared_glow": lambda context, root, package: _sync_shared_glow(root),
    "game_match": lambda context, root, package: _sync_settings(context, root),
    "environment_probes": lambda context, root, package: package().apply_environment_probes(),
    "fog_volumes": lambda context, root, package: package().apply_fog_volumes(),
    AREA_LIGHTS: lambda context, root, package: package().apply_area_lights(),
    "skin_media": lambda context, root, package: apply_skin_media(root),
    "world": lambda context, root, package: apply_package_world(context, package().package),
    "transparent_depth": lambda context, root, package: apply_transparent_depth(context),
}


def run_passes(context: Any, package_root: Any, names: Iterable[str], loaded_package: PackagePasses | None = None) -> None:
    """Run the passes ``names`` in their order, in the lighting mode of the scene. ``loaded_package``: the package,
    when the caller has read its files already."""
    names = set(names)
    loaded = [] if loaded_package is None else [loaded_package]

    def package() -> PackagePasses:
        if not loaded:
            loaded.append(PackagePasses(context, package_root))
        return loaded[0]

    set_steps_finished(package_root, names, False)
    context.view_layer.update()
    for step in PACKAGE_PASSES:
        if step.name in names:
            _CALLS[step.name](context, package_root, package)
    set_steps_finished(package_root, names, True)


def _refuse_unknown_version(package_root: Any) -> None:
    """Raise for a ``scene.json`` of an unknown version, also when no pass of this scene reads the file."""
    from .package_ops import _load_package_from_root

    try:
        _load_package_from_root(package_root)
    except (OSError, RuntimeError):
        pass  # The .blend is without its export: only a pass that reads the files needs them, and it raises itself.


def complete_package(context: Any, package_root: Any, *, appended: bool = False) -> set[str]:
    """Run what this scene still needs of the package; the names of the passes that ran.

    ``appended``: the package came into a scene that has its own state. The groups that both have are joined, the
    controls of the scene go over the new materials, the lamps are linked again when all packages together are over the
    limit of Cycles, and a scene with no world takes the one of the package."""
    if is_old_export(package_root):
        return set()
    _refuse_unknown_version(package_root)
    # Not the world: with no mark the exporter could not make it, and a user can have taken it off.
    names = steps_to_run(finished_steps(package_root, lighting_mode(context)), _CALLS.keys() - {"world"})
    if appended:
        merge_double_groups()
        apply_transparent_depth(context)
        sync_parallax(context.scene)
        sync_projected_decals(context.scene)
        if context.scene.world is None:
            names.add("world")
        if lamps_are_open(context.scene, package_root):  # the exporter counted the light sets of its own file
            names.add(AREA_LIGHTS)
    if names:
        run_passes(context, package_root, names)
        set_package_mode(package_root, lighting_mode(context))
    return names


def link_duplicates(context: Any) -> dict[str, Exception | None]:
    """Give each ship that the user duplicated in Game match the light links of its own rooms.
    These ships by name, with the error of one that failed. That one keeps no link: its boxes then light all that they
    reach at their own place, and the next call does not try it again."""
    if not is_game_match(context):
        return {}
    copies = [obj for obj in context.scene.objects if obj.get(PROP_PACKAGE_ROOT) and has_links_of_another_ship(obj)]
    done: dict[str, Exception | None] = {}
    for root in copies:
        done[root.name] = None
        try:
            run_passes(context, root, (AREA_LIGHTS,))
        except Exception as exc:
            traceback.print_exc()
            remove_area_lights(root)
            done[root.name] = exc
    return done


def after_a_change_of_parts(context: Any, package_root: Any, objects: Iterable[Any]) -> None:
    """The passes that follow the meshes and the materials of a character, after ``objects`` got other ones."""
    from .importer.glass_panes import separate_glass_panes
    from .importer.nodraw_faces import hide_nodraw_faces
    from .instance_glow import sync_instance_glow
    from .validators import (
        _purge_orphaned_file_backed_images, _purge_orphaned_managed_materials, _purge_orphaned_runtime_groups,
    )

    for obj in objects:
        sync_instance_glow(obj, keep_existing=True)
        if obj.type == "MESH":
            hide_nodraw_faces(obj)
            separate_glass_panes(obj)
    run_passes(context, package_root, ("engine_glow", "shared_glow", "game_match", AREA_LIGHTS, "skin_media"))
    _purge_orphaned_managed_materials()
    _purge_orphaned_runtime_groups()
    _purge_orphaned_file_backed_images()
