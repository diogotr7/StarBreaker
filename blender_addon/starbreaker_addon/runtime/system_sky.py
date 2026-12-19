"""System sky choice and the system star sun lamp (Lighting settings).

``system_sky_items`` builds the choice from the export root's
``Data/skyboxes.json`` (only systems whose sky baked); ``apply_system_sky`` sets
the chosen sky as the scene world, or the package's own ``world`` (a package
without one gets back the world that was active before the first system sky).
Each choice has a stable number (CRC-32 of the system name), so a re-export that
adds a system does not change the saved choice.
``sync_star_lamp`` keeps one sun lamp for the system star in step with the
scene settings. ``system_star`` gives the chosen system's star from the index:
its colour and strength are the lamp defaults (WOR-2494). The direction stays
the user's: a package has no position in the system to aim from.
``scene_has_sun`` tells whether the scene has a sun lamp of its own (WOR-2621).
``settle_direction`` applies a direction change only once the user stops
dragging a direction ball, because each light change restarts a slow render
(WOR-2600). ``lit_side`` is the ball-to-scene direction convention (WOR-2601)
that the Star Lamp and the Fill Light (``fill_light.py``) share.
"""

from __future__ import annotations

import math
import zlib
from time import monotonic
from pathlib import Path
from typing import TYPE_CHECKING, Callable

import bpy

from .constants import SCENE_WORLD_BEFORE_SYSTEM_SKY_PROP
from .skybox_world import apply_package_world, apply_skybox_world, find_skybox_world
from .system_skybox_index import SystemSkybox, SystemStar, index_path, load_index

if TYPE_CHECKING:
    from ..manifest import PackageBundle

PACKAGE_WORLD = "PACKAGE"
STAR_LAMP_NAME = "StarBreaker System Star"
# After the last direction change; Blender gives no drag-end event (UI timing, not game data).
DIRECTION_SETTLE_SECONDS = 0.4
_PACKAGE_ITEM = (PACKAGE_WORLD, "Package", "The package's own world from its scene.json, as imported", "", 0)

# index path -> (mtime, skies). The draw code asks for the items on each redraw.
_INDEX_CACHE: dict[Path, tuple[float, list[SystemSkybox] | None]] = {}


def system_skies(export_root: Path | None) -> list[SystemSkybox] | None:
    """The baked system skies of the export root, or None when it has no index."""
    if export_root is None:
        return None
    path = index_path(export_root)
    mtime = path.stat().st_mtime if path.is_file() else -1.0
    cached = _INDEX_CACHE.get(path)
    if cached is None or cached[0] != mtime:
        cached = (mtime, load_index(export_root))
        _INDEX_CACHE[path] = cached
    return cached[1]


def _item_number(system: str) -> int:
    # Blender stores an enum by its number: a hash of the name keeps a saved choice
    # when systems are added. Masked to the positive range of Blender's 32-bit int.
    return zlib.crc32(system.encode()) & 0x7FFFFFFF


def system_sky_items(export_root: Path | None) -> list[tuple[str, str, str, str, int]]:
    items = [_PACKAGE_ITEM]
    for sky in system_skies(export_root) or ():
        description = f"The {sky.system} system sky from Data/skyboxes.json"
        items.append((sky.system, sky.system.capitalize(), description, "", _item_number(sky.system)))
    return items


def system_star(export_root: Path | None, system: str) -> SystemStar | None:
    """The star of ``system`` in the index; None for the package world or no star data."""
    sky = next((sky for sky in system_skies(export_root) or () if sky.system == system), None)
    return sky.star if sky is not None else None


def _restore_world_before(scene: bpy.types.Scene) -> None:
    if SCENE_WORLD_BEFORE_SYSTEM_SKY_PROP not in scene:
        return
    world = scene[SCENE_WORLD_BEFORE_SYSTEM_SKY_PROP]
    del scene[SCENE_WORLD_BEFORE_SYSTEM_SKY_PROP]
    if world == "":
        scene.world = None
        return
    world.use_fake_user = False
    scene.world = world


def apply_system_sky(
    context: bpy.types.Context,
    package: PackageBundle,
    system: str,
) -> None:
    """Set the chosen system sky, or the package world, as the scene world."""
    scene = context.scene
    if system == PACKAGE_WORLD:
        _restore_world_before(scene)
        apply_package_world(context, package)
        return
    sky = next((sky for sky in system_skies(package.export_root) or () if sky.system == system), None)
    if sky is None:
        raise KeyError(f"No baked sky for system '{system}' in {index_path(package.export_root)}")
    if SCENE_WORLD_BEFORE_SYSTEM_SKY_PROP not in scene:
        before = scene.world
        if before is not None:
            before.use_fake_user = True  # no scene uses it while a system sky is shown
        scene[SCENE_WORLD_BEFORE_SYSTEM_SKY_PROP] = before if before is not None else ""
    built = find_skybox_world(sky.world.environment)
    if built is not None:
        scene.world = built  # apply_skybox_world reuses (and refreshes) the current world
    apply_skybox_world(context, sky.world, package.export_root / sky.world.environment, f"{system} System Sky")


def lit_side(ball: tuple[float, float, float]) -> tuple[float, float, float]:
    """Unit scene vector toward the light for a direction-ball value (WOR-2601).

    ``ball`` is the value of a panel direction ball: x screen right, y screen
    up, z toward the viewer, and the ball is lit from where it points. The ship
    side to light is ball right -> +Y, top -> +Z, front -> +X. The Star Lamp and
    the Fill Light share this convention.
    """
    x, y, z = (ball[2], ball[0], ball[1])
    length = math.sqrt(x * x + y * y + z * z)
    if length == 0.0:
        raise ValueError("A light direction needs a nonzero vector")
    return (x / length, y / length, z / length)


def star_rotation(ball: tuple[float, float, float]) -> tuple[float, float, float]:
    """XYZ Euler angles of the sun lamp for the Star Direction ball (WOR-2601).

    The starlight travels opposite to ``lit_side(ball)``. A sun lamp shines
    along its local -Z: X by ``theta`` then Z by ``phi`` takes -Z to
    (-sin phi sin theta, cos phi sin theta, -cos theta).
    """
    x, y, z = (-c for c in lit_side(ball))  # the way the starlight travels, in scene space
    theta = math.acos(max(-1.0, min(1.0, -z)))  # rounding only: |z| <= 1 after normalising
    phi = math.atan2(-x, y) if theta != 0.0 and theta != math.pi else 0.0
    return (theta, 0.0, phi)


def scene_has_sun(scene: bpy.types.Scene) -> bool:
    """Whether a sun lamp other than the Star Lamp lights the scene render (Blender light type)."""
    return any(
        obj.type == "LIGHT" and obj.data.type == "SUN" and obj.name != STAR_LAMP_NAME and not obj.hide_render
        for obj in scene.objects
    )


def sync_star_lamp(
    scene: bpy.types.Scene,
    enabled: bool,
    strength: float,
    direction: tuple[float, float, float],
    color: tuple[float, float, float],
) -> bpy.types.Object | None:
    """Create, update or remove the system star sun lamp of the scene."""
    lamp = bpy.data.objects.get(STAR_LAMP_NAME)
    if not enabled:
        if lamp is not None:
            light = lamp.data
            bpy.data.objects.remove(lamp)
            if light is not None and light.users == 0:
                bpy.data.lights.remove(light)
        return None
    if lamp is None:
        light = bpy.data.lights.new(STAR_LAMP_NAME, type="SUN")
        lamp = bpy.data.objects.new(STAR_LAMP_NAME, light)
    if lamp.name not in scene.collection.objects:
        scene.collection.objects.link(lamp)
    lamp.data.energy = strength
    lamp.data.color = tuple(color)
    lamp.rotation_euler = star_rotation(tuple(direction))
    return lamp


# (scene name, light) -> (time of the last change, apply): one pending relight per ball.
_direction_pending: dict[tuple[str, str], tuple[float, Callable[[bpy.types.Scene], None]]] = {}


def _direction_settle_timer() -> float | None:
    now = monotonic()
    wait = None
    for key, (changed, apply) in list(_direction_pending.items()):
        left = DIRECTION_SETTLE_SECONDS - (now - changed)
        if left > 0.0:
            wait = left if wait is None else min(wait, left)
            continue
        del _direction_pending[key]
        scene = bpy.data.scenes.get(key[0])
        if scene is not None:
            apply(scene)
    return wait


def settle_direction(
    scene: bpy.types.Scene, light: str, apply: Callable[[bpy.types.Scene], None]
) -> None:
    """Run ``apply(scene)`` once ``light``'s direction has not changed for DIRECTION_SETTLE_SECONDS.

    The direction ball sends one update per drag step; each restarts the wait,
    so a drag relights the scene once. ``blender -b`` has no timers: at once.
    """
    if bpy.app.background:
        apply(scene)
        return
    _direction_pending[(scene.name, light)] = (monotonic(), apply)
    if not bpy.app.timers.is_registered(_direction_settle_timer):
        bpy.app.timers.register(_direction_settle_timer, first_interval=DIRECTION_SETTLE_SECONDS)
