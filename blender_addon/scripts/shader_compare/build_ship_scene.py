"""Run in Blender: one ship in the light-only hangar (WOR-1320).

    blender -b --factory-startup <ship package>/scene.blend \
        --python blender_addon/scripts/shader_compare/build_ship_scene.py -- \
        <rig.blend> <out.blend> [--yaw-deg 0] [--pitch-deg 0] [--roll-deg 0] [--offset-m X,Y]
        [--paint <palette id>] [--pose <animation>[:snap_first|snap_last]]
        [--layer <clip>[:snap_first|snap_last]]

Steps: build the ship's materials with the add-on (Refresh Materials, the way a user
opens a package: every object keeps its authored palette), apply ``--paint`` the way the
add-on's paint switch does (the exterior only, with the paint's own material sidecar from
``paints.json``; WOR-1337), apply ``--pose`` (one animation's first or last frame, by
default the last, with the add-on's animation tools; WOR-1369), append the rig of ``build_hangar_rig.py``, give
the ship its landed attitude (``--pitch-deg``/``--roll-deg``, Euler XYZ in the ship's
frame) and turn it by ``--yaw-deg`` about +Z, move it by ``--offset-m`` on the floor, stand its
lowest vertex on the floor (z = 0), and save. The world gives no light: all light comes from the hangar's lights.

The landed attitude is game data: ``landingRotationOffset`` x (pitch) and y (roll) of the
vehicle's ``VehicleComponentParams`` (the Hyun lands on its gear at x = 73.2; most ships
at 0; WOR-1385). The export does not carry it yet, so it is given here.

The rig's origin is the ship's data spot: the centre of the hangar's landing area (New
Babbage: ``LandingArea_ShipElevator_HangarXLTop`` on the lift pad), with the vehicle's
``landingOffset`` 0 for the ships compared so far. A game shot can show a delivered ship
turned and moved off that spot; ``--yaw-deg`` and ``--offset-m`` give that measured
placement (Clipper shot 1: WOR-1663). They are measured from the shot, never invented.

The saved .blend is the one space of the compare: run the camera solve on it, and give
the solved camera files to ``render_shots.py``. The placement is kept on the scene
(``sc_ship_placement``), so a later rebuild can use the same attitude and pose.

Without ``--pose`` the ship keeps the bind pose of its skeleton, which can mix states
that the game never shows together (the Clipper: gear down, wings flat). A shot of the
ship landed needs ``--pose Landing_Gear/Deploy`` (the fragment in every scope: a gear
with a body-side clip needs it too; WOR-1407); a shot in flight, ``Landing_Gear/Retract``.

``--layer <clip>[:snap_first|snap_last]`` snaps one more clip on top of the pose: its
bones take the clip's value and win the bones it shares with the pose, the way a higher
engine layer does. It is for a clip the game plays outside Mannequin while landed: a
ship's interaction state can follow the landing gear and play a sequencer task. The
Hyun's ``Cargobay_State`` goes to ``Cargobay_LandingOverride_*`` while the gear is
deployed and plays ``cargo_deploy`` to its end on layer 17, which lowers the cargo
column (WOR-1684). The export does not carry that link yet, so it is given here:
``--pose Landing_Gear/Deploy --layer cargo_deploy``.
"""

from __future__ import annotations

import json
import math
import sys
from pathlib import Path

import bpy
import numpy as np
from mathutils import Euler, Matrix, Vector

HERE = Path(__file__).resolve().parent
ADDON_PARENT = HERE.parents[1]
sys.path.insert(0, str(HERE))
from build_hangar_rig import RIG_COLLECTION  # noqa: E402

PLACEMENT_PROP = "sc_ship_placement"
POSE_MODES = ("snap_first", "snap_last")


def parse_args() -> dict:
    argv = sys.argv[sys.argv.index("--") + 1 :] if "--" in sys.argv else []
    if len(argv) < 2:
        raise SystemExit(__doc__)
    opts = {"rig": Path(argv[0]), "output": Path(argv[1]), "yaw-deg": "0", "pitch-deg": "0",
            "roll-deg": "0", "offset-m": (0.0, 0.0), "paint": None, "pose": None, "layer": None}
    rest = iter(argv[2:])
    for flag in rest:
        if flag.startswith("--") and flag[2:] in opts:
            opts[flag[2:]] = next(rest)
        else:
            raise SystemExit(f"unknown argument {flag}")
    for key in ("pose", "layer"):
        if opts[key] is not None:
            opts[key] = parse_pose(opts[key])
    if isinstance(opts["offset-m"], str):
        opts["offset-m"] = parse_offset(opts["offset-m"])
    return opts


def parse_offset(text: str) -> tuple[float, float]:
    """``X,Y``: the ship's shift on the floor in metres, in the rig's frame (WOR-1663)."""
    parts = text.split(",")
    try:
        if len(parts) != 2:
            raise ValueError
        return float(parts[0]), float(parts[1])
    except ValueError:
        raise SystemExit(f"--offset-m wants X,Y in metres, got {text!r}") from None


def parse_pose(text: str) -> tuple[str, str]:
    """``<animation>[:<mode>]``: an animation (clip or fragment name) and a snap mode,
    by default the last frame. A playing action has no single pose, so it is refused."""
    animation, sep, mode = text.partition(":")
    mode = mode if sep else "snap_last"
    if not animation or mode not in POSE_MODES:
        raise SystemExit(f"--pose wants <animation>[:{'|'.join(POSE_MODES)}], got {text!r}")
    return animation, mode


def apply_pose(context, root_name: str, pose: tuple[str, str], animation_tools) -> None:
    """Snap the ship to one frame of one animation, before it is grounded.

    ``<fragment>/<frag tag>`` (``Landing_Gear/Deploy``) plays the fragment in each of
    its scopes, with each scope's own option (each gear's body clip too; WOR-1407)."""
    animation, mode = pose
    fragment, sep, frag_tag = animation.partition("/")
    if sep:
        result = animation_tools.apply_fragment_pose(context, root_name, fragment, frag_tag, mode)
    else:
        result = animation_tools.apply_animation_mode(context, root_name, animation, mode)
    if result.get("status") != "ok":
        raise SystemExit(f"--pose {animation}:{mode}: {result.get('message')}")


def apply_layer(context, root_name: str, layer: tuple[str, str], animation_tools) -> None:
    """Snap one clip on top of the ``--pose``: its bones take the clip's value, every
    other bone keeps the pose (a higher engine layer wins a shared bone; WOR-1684)."""
    animation, mode = layer
    result = animation_tools.apply_animation_layer(context, root_name, animation, mode)
    if result.get("status") != "ok":
        raise SystemExit(f"--layer {animation}:{mode}: {result.get('message')}")


def apply_materials(context, root, package_ops, paints: dict, paint_id: str | None) -> int:
    """Authored palettes on every object, then the paint on the exterior only.

    A palette id given to the refresh would override every object's palette, the interior
    too, and would not use the paint's exterior material sidecar (WOR-1337)."""
    if paint_id is not None and paint_id not in paints:
        raise SystemExit(f"the package has no paint {paint_id!r}; its paints: {sorted(paints)}")
    applied = package_ops.refresh_materials_for_package_root(context, root, None)
    if paint_id is not None:
        applied += package_ops.apply_paint_to_package_root(context, root, paint_id)
    return applied


def build_materials(paint_id: str | None):
    sys.path.insert(0, str(ADDON_PARENT))
    import starbreaker_addon

    starbreaker_addon.register()
    from starbreaker_addon.manifest import PackageBundle
    from starbreaker_addon.runtime import package_ops
    from starbreaker_addon.runtime.constants import LIGHTING_MODE_GAME_MATCH, PROP_PACKAGE_ROOT, SCENE_LIGHTING_MODE_PROP

    # Compares use the engine's limits; the add-on default is Realistic (WOR-1897).
    setattr(bpy.context.scene, SCENE_LIGHTING_MODE_PROP, LIGHTING_MODE_GAME_MATCH)

    roots = [o for o in bpy.data.objects if o.get(PROP_PACKAGE_ROOT)]
    if len(roots) != 1:
        raise SystemExit(f"expected one package root in the ship file, found {len(roots)}")
    paints = PackageBundle.load(package_ops.resolve_package_scene_path(roots[0])).paints
    applied = apply_materials(bpy.context, roots[0], package_ops, paints, paint_id)
    return roots[0], applied


def append_rig(rig_path: Path) -> bpy.types.Collection:
    with bpy.data.libraries.load(str(rig_path), link=False) as (src, dst):
        if RIG_COLLECTION not in src.collections:
            raise SystemExit(f"{rig_path} has no collection {RIG_COLLECTION!r}")
        dst.collections = [RIG_COLLECTION]
    rig = dst.collections[0]
    bpy.context.scene.collection.children.link(rig)
    return rig


def subtree(root: bpy.types.Object) -> list[bpy.types.Object]:
    out, todo = [], [root]
    while todo:
        obj = todo.pop()
        out.append(obj)
        todo.extend(obj.children)
    return out


def lowest_z(objects: list[bpy.types.Object], depsgraph) -> float:
    """The lowest world z of any evaluated vertex. A box corner is only a lower bound
    (a turned part's box reaches below its mesh), so the boxes only order the search."""
    meshes = [o.evaluated_get(depsgraph) for o in objects if o.type == "MESH" and not o.hide_render]
    boxed = sorted(((min((o.matrix_world @ Vector(c)).z for c in o.bound_box), o) for o in meshes),
                   key=lambda item: item[0])
    low = math.inf
    for box_low, obj in boxed:
        if box_low >= low:
            break  # no vertex of this or any later object can be lower
        mesh = obj.data
        if not mesh.vertices:
            continue
        co = np.empty(len(mesh.vertices) * 3, dtype=np.float64)
        mesh.vertices.foreach_get("co", co)
        row = np.array(obj.matrix_world.row[2])  # world z = row 2 . (x, y, z, 1)
        low = min(low, float((co.reshape(-1, 3) @ row[:3]).min() + row[3]))
    return low


def attitude_euler(pitch_deg: float, roll_deg: float, yaw_deg: float) -> tuple[float, float, float]:
    """The ship's attitude as Euler XYZ radians.

    ``pitch``/``roll`` are the engine's landed attitude, ``landingRotationOffset`` x/y of
    the vehicle's ``VehicleComponentParams`` (an Ang3: R = Rz Ry Rx, which is Blender's
    Euler XYZ). A yaw about world +Z after it only adds to the z angle."""
    return math.radians(pitch_deg), math.radians(roll_deg), math.radians(yaw_deg)


def place_ship(root: bpy.types.Object, pitch_deg: float, roll_deg: float, yaw_deg: float,
               offset_m: tuple[float, float] = (0.0, 0.0)) -> dict:
    """Give the ship its attitude, move it by ``offset_m`` on the floor and stand its lowest
    vertex on z = 0."""
    turn = Euler(attitude_euler(pitch_deg, roll_deg, yaw_deg), "XYZ").to_matrix().to_4x4()
    root.matrix_world = Matrix.Translation((*offset_m, 0.0)) @ turn @ root.matrix_world
    bpy.context.view_layer.update()
    low = lowest_z(subtree(root), bpy.context.evaluated_depsgraph_get())
    if low == math.inf:
        raise SystemExit("the ship has no rendered mesh")
    root.matrix_world = Matrix.Translation((0.0, 0.0, -low)) @ root.matrix_world
    return {"ship_pitch_deg": pitch_deg, "ship_roll_deg": roll_deg, "ship_yaw_deg": yaw_deg,
            "ship_offset_m": list(offset_m), "lifted_m": -low}


def no_world_light(scene: bpy.types.Scene) -> None:
    world = scene.world or bpy.data.worlds.new("SC no light")
    scene.world = world
    world.use_nodes = True
    background = next((n for n in world.node_tree.nodes if n.type == "BACKGROUND"), None)
    if background is not None:
        background.inputs["Strength"].default_value = 0.0


def main() -> None:
    opts = parse_args()
    root, applied = build_materials(opts["paint"])
    if opts["pose"] is not None or opts["layer"] is not None:
        from starbreaker_addon.runtime import animation_tools

        if opts["pose"] is not None:
            apply_pose(bpy.context, root.name, opts["pose"], animation_tools)
        if opts["layer"] is not None:
            apply_layer(bpy.context, root.name, opts["layer"], animation_tools)
    append_rig(opts["rig"])
    placed = place_ship(root, float(opts["pitch-deg"]), float(opts["roll-deg"]), float(opts["yaw-deg"]),
                        opts["offset-m"])
    placed["pose"] = ":".join(opts["pose"]) if opts["pose"] else "bind"
    if opts["layer"] is not None:
        placed["layer"] = ":".join(opts["layer"])
    scene = bpy.context.scene
    scene[PLACEMENT_PROP] = json.dumps(placed)
    no_world_light(scene)
    scene.render.engine = "CYCLES"
    out = opts["output"].resolve()
    out.parent.mkdir(parents=True, exist_ok=True)
    bpy.ops.wm.save_as_mainfile(filepath=str(out), relative_remap=True)  # keeps the linked libraries found
    print("SC_SCENE_REPORT " + json.dumps({"materials_applied": applied, "paint": opts["paint"], **placed,
                                          "output": str(out)}))


if __name__ == "__main__":
    main()
