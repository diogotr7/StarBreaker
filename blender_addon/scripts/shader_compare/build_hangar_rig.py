"""Run in Blender: make the light-only hangar rig from a hangar export (WOR-1320).

    blender -b --factory-startup <hangar package>/scene.blend \
        --python blender_addon/scripts/shader_compare/build_hangar_rig.py -- \
        <rig.blend> --probe X,Y,Z [--report rig.json]

The full hangar does not fit in 12 GB of VRAM. The rig keeps only:

- every light of the hangar export (position, colour, energy as the export wrote them);
- a flat floor, four walls and a flat ceiling, each with the hangar's own material
  at that place.

``--probe`` is one point inside the hangar, in hangar space (the package root's
frame). Everything else comes from rays cast from it: the floor (the most common
surface under a grid of downward rays), the ceiling (a ray up; it must hit), the
four walls, and the texture scale of each surface (UV area per world area of the
face the ray hit). The rig is moved so the floor point under the probe is the
origin: the ship stands there.

The floor is cast with the hangar's animated entities at the last frame of their
``door_open`` clip (WOR-1489): the ship lift up and its shaft doors open, as in every
game shot of a delivered ship. So the floor plane takes the lift top's material (its
palette, textures and relief); the lift itself is not in the rig (an approximation).
The walls and the ceiling are cast in the export's pose: ``door_open`` also opens the
roof doors, which are shut in the game shots.

A wall is not flat: it steps out and hangs over (WOR-1355: the New Babbage wall leans
over a dark band near the floor). Each wall is ``BANDS`` horizontal bands, floor to
ceiling, each at the depth of a ray cast along +-X or +-Y at the band's middle height,
with that ray's material. Where two bands have different depths a step face joins
them: an overhang's underside looks down, a ledge's top looks up.

The rig is written with ``bpy.data.libraries.write``: one collection
(``ShaderCompare Hangar``) and what it uses. ``build_ship_scene.py`` appends it.
"""

from __future__ import annotations

import json
import math
import sys
from collections import Counter
from pathlib import Path

import bpy
from mathutils import Matrix, Vector

ADDON_PARENT = Path(__file__).resolve().parents[2]
RIG_COLLECTION = "ShaderCompare Hangar"
GRID = 9  # downward rays per side over the floor between the walls
BANDS = 16  # horizontal wall bands, floor to ceiling (about 7 m each in New Babbage)
STEP_MIN_M = 0.01  # two bands closer than this are one flat face (float noise of the ray hits)
OVERLAY_TEMPLATE = "decal_stencil"  # the add-on's template of a thin overlay (templates.py): not a wall
WALLS = (("+X", "x", 1), ("-X", "x", -1), ("+Y", "y", 1), ("-Y", "y", -1))
OPEN_CLIP = "__door_open"  # a clip id is ``<owner key>__<clip>`` (decomposed-export-contract.md)


def parse_args() -> dict:
    argv = sys.argv[sys.argv.index("--") + 1 :] if "--" in sys.argv else []
    if not argv:
        raise SystemExit(__doc__)
    opts = {"output": Path(argv[0]), "probe": None, "report": None}
    rest = iter(argv[1:])
    for flag in rest:
        if flag == "--probe":
            opts["probe"] = Vector(float(v) for v in next(rest).split(","))
        elif flag == "--report":
            opts["report"] = Path(next(rest))
        else:
            raise SystemExit(f"unknown argument {flag}")
    if opts["probe"] is None:
        raise SystemExit("--probe X,Y,Z is required (a point inside the hangar)")
    return opts


def register_addon():
    sys.path.insert(0, str(ADDON_PARENT))
    import starbreaker_addon

    starbreaker_addon.register()
    from starbreaker_addon.runtime import package_ops
    from starbreaker_addon.runtime.constants import LIGHTING_MODE_GAME_MATCH, PROP_PACKAGE_ROOT, SCENE_LIGHTING_MODE_PROP

    # Compares use the engine's limits; the add-on default is Realistic (WOR-1897).
    setattr(bpy.context.scene, SCENE_LIGHTING_MODE_PROP, LIGHTING_MODE_GAME_MATCH)

    roots = [o for o in bpy.data.objects if o.get(PROP_PACKAGE_ROOT)]
    if len(roots) != 1:
        raise SystemExit(f"expected one package root in the hangar file, found {len(roots)}")
    return package_ops, roots[0]


class Hit:
    def __init__(self, location: Vector, obj: bpy.types.Object, polygon: int) -> None:
        self.location, self.obj, self.polygon = location, obj, polygon
        poly = obj.data.polygons[polygon]
        self.slot = poly.material_index

    @property
    def key(self) -> tuple[str, int]:
        return (self.obj.name, self.slot)


def cast(scene, depsgraph, origin: Vector, direction: Vector) -> Hit | None:
    ok, location, _normal, index, obj, _matrix = scene.ray_cast(depsgraph, origin, direction)
    if not ok or obj is None or obj.type != "MESH":
        return None
    return Hit(location, obj.original, index)


def face_areas(hit: Hit) -> tuple[float, float]:
    """World area and UV area of the hit face."""
    mesh = hit.obj.data
    uv = mesh.uv_layers.active
    poly = mesh.polygons[hit.polygon]
    if uv is None or len(poly.loop_indices) < 3:
        raise SystemExit(f"{hit.obj.name} face {hit.polygon}: no UV layer or not a face, so no texture scale")
    world = [hit.obj.matrix_world @ mesh.vertices[mesh.loops[i].vertex_index].co for i in poly.loop_indices]
    uvs = [Vector((*uv.data[i].uv, 0.0)) for i in poly.loop_indices]

    def area(points):
        return sum(((points[i] - points[0]).cross(points[i + 1] - points[0])).length for i in range(1, len(points) - 1)) / 2

    return area(world), area(uvs)


def textured_hit(hits: list[Hit]) -> Hit:
    """The first hit whose face has a texture scale (world and UV area above zero): a
    sliver face at a UV seam has none (WOR-2519)."""
    for hit in hits:
        if min(face_areas(hit)) > 0:
            return hit
    raise SystemExit(f"none of the {len(hits)} hits is on a face with world and UV area")


def uv_per_metre(hit: Hit) -> float:
    """UV units per metre on the hit face: sqrt(UV area / world area)."""
    world_area, uv_area = face_areas(hit)
    if world_area <= 0 or uv_area <= 0:
        raise SystemExit(f"{hit.obj.name} face {hit.polygon}: zero area (world {world_area}, UV {uv_area})")
    return math.sqrt(uv_area / world_area)


def find_box(probe: Vector) -> dict:
    """The four walls (one ray each at probe height) and the ceiling above the probe."""
    scene, depsgraph = bpy.context.scene, bpy.context.evaluated_depsgraph_get()
    walls = {}
    for name, direction in (("+X", (1, 0, 0)), ("-X", (-1, 0, 0)), ("+Y", (0, 1, 0)), ("-Y", (0, -1, 0))):
        hit = cast(scene, depsgraph, probe, Vector(direction))
        if hit is None:
            raise SystemExit(f"no wall along {name} from the probe {tuple(probe)}: move the probe inside the hangar")
        walls[name] = hit
    ceiling = cast(scene, depsgraph, probe, Vector((0, 0, 1)))
    if ceiling is None:
        raise SystemExit(f"no ceiling above the probe {tuple(probe)}: move the probe inside the hangar")
    return {"walls": walls, "ceiling": ceiling}


def find_floor(probe: Vector, walls: dict) -> dict:
    """The most common floor material under a grid of downward rays between the walls,
    one hit on it and the median height of its hits."""
    scene, depsgraph = bpy.context.scene, bpy.context.evaluated_depsgraph_get()
    x0, x1 = walls["-X"].location.x, walls["+X"].location.x
    y0, y1 = walls["-Y"].location.y, walls["+Y"].location.y
    floor_hits = []
    for i in range(GRID):
        for j in range(GRID):
            origin = Vector((x0 + (x1 - x0) * (i + 0.5) / GRID, y0 + (y1 - y0) * (j + 0.5) / GRID, probe.z))
            hit = cast(scene, depsgraph, origin, Vector((0, 0, -1)))
            if hit is not None:
                floor_hits.append(hit)
    if not floor_hits:
        raise SystemExit("no floor under the probe height")
    by_material = Counter(_material_name(h) for h in floor_hits)
    floor_material = by_material.most_common(1)[0][0]
    floor = [h for h in floor_hits if _material_name(h) == floor_material]
    floor_z = sorted(h.location.z for h in floor)[len(floor) // 2]
    return {"floor": textured_hit(floor), "floor_z": floor_z, "floor_votes": dict(by_material.most_common(5))}


def is_open_clip(name: str) -> bool:
    """A ``door_open`` clip of any owner."""
    return name.endswith(OPEN_CLIP) and len(name) > len(OPEN_CLIP)


def set_open_pose(package_ops, root, mode: str) -> list[str]:
    """Each ``door_open`` clip of the package at ``mode`` (``snap_last``, or ``none``:
    back to the export's pose). Returns the clips."""
    clips = [c["name"] for c in package_ops._animation_clips(package_ops._load_package_from_root(root))
             if is_open_clip(str(c.get("name", "")))]
    for name in clips:
        package_ops.apply_animation_mode_to_package_root(bpy.context, root, name, mode)
    bpy.context.view_layer.update()
    return clips


def band_heights(top: float, count: int) -> list[tuple[float, float]]:
    """``count`` equal bands from the floor (0) to ``top``."""
    return [(top * i / count, top * (i + 1) / count) for i in range(count)]


def _point(axis: str, depth: float, t: float, z: float) -> tuple[float, float, float]:
    return (depth, t, z) if axis == "x" else (t, depth, z)


def _facing(corners: list[tuple], normal: tuple) -> list[tuple]:
    """The quad wound counter-clockwise seen from ``normal``'s side."""
    a, b, c = corners[0], corners[1], corners[2]
    u = [b[i] - a[i] for i in range(3)]
    v = [c[i] - a[i] for i in range(3)]
    n = (u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0])
    return corners if sum(n[i] * normal[i] for i in range(3)) > 0 else corners[::-1]


def wall_quads(axis: str, side: int, span: tuple[float, float],
               bands: list[tuple[float, float, float]]) -> list[tuple[str, int, list[tuple]]]:
    """The quads of one wall: ``("band", i, corners)`` for each band ``(z0, z1, depth)``
    and ``("step", i, corners)`` between two bands at different depths, where ``i`` is the
    band whose material the face takes (the nearer of the two: the hanging band of an
    overhang, the lower band of a ledge). ``axis``/``side``: the wall is on the
    ``side`` end of ``axis``; ``span``: its extent along the other horizontal axis.
    Every face looks into the hangar."""
    t0, t1 = span
    inward = _point(axis, -side, 0.0, 0.0)
    out = []
    for i, (z0, z1, depth) in enumerate(bands):
        quad = [_point(axis, depth, t0, z0), _point(axis, depth, t1, z0),
                _point(axis, depth, t1, z1), _point(axis, depth, t0, z1)]
        out.append(("band", i, _facing(quad, inward)))
    for i in range(len(bands) - 1):
        _z0, z, lower = bands[i]
        upper = bands[i + 1][2]
        if abs(lower - upper) < STEP_MIN_M:
            continue
        overhang = side * (lower - upper) > 0  # the lower band is further out
        quad = [_point(axis, lower, t0, z), _point(axis, lower, t1, z),
                _point(axis, upper, t1, z), _point(axis, upper, t0, z)]
        out.append(("step", i + 1 if overhang else i, _facing(quad, (0.0, 0.0, -1.0 if overhang else 1.0))))
    return out


def _material_name(hit: Hit) -> str:
    slot = hit.obj.material_slots[hit.slot] if hit.slot < len(hit.obj.material_slots) else None
    return slot.material.name if slot is not None and slot.material is not None else ""


def wall_profiles(probe: Vector, floor_z: float, top: float) -> dict[str, list[tuple[Hit, tuple[float, float]]]]:
    """For each wall, one ray per band from the probe's vertical line at the band's middle
    height: ``[(hit, (z0, z1)), ...]`` from the floor up, heights in rig space."""
    scene, depsgraph = bpy.context.scene, bpy.context.evaluated_depsgraph_get()
    out = {}
    for name, axis, side in WALLS:
        direction = Vector(_point(axis, side, 0.0, 0.0))
        bands = []
        for z0, z1 in band_heights(top, BANDS):
            origin = Vector((probe.x, probe.y, floor_z + (z0 + z1) / 2))
            hit = cast(scene, depsgraph, origin, direction)
            if hit is None:
                raise SystemExit(f"no wall along {name} at {(z0 + z1) / 2:.1f} m above the floor: "
                                 "move the probe inside the hangar")
            bands.append((hit, (z0, z1)))
        out[name] = bands
    return out


def skip_overlays(package_ops, root, profiles: dict) -> None:
    """A band ray that hit a decal (a thin overlay on the wall) is cast again past it.

    The material template is known only after the refresh, so refresh, recast the bands
    that hit an overlay, and repeat until none does."""
    from starbreaker_addon.runtime.constants import PROP_TEMPLATE_KEY

    scene, depsgraph = bpy.context.scene, bpy.context.evaluated_depsgraph_get()
    while True:
        materials = build_materials(package_ops, root, [hit for bands in profiles.values() for hit, _ in bands])
        recast = 0
        for name, axis, side in WALLS:
            direction = Vector(_point(axis, side, 0.0, 0.0))
            for i, (hit, heights) in enumerate(profiles[name]):
                if materials[hit.key].get(PROP_TEMPLATE_KEY) != OVERLAY_TEMPLATE:
                    continue
                behind = cast(scene, depsgraph, hit.location + direction * 1e-3, direction)
                if behind is None:
                    raise SystemExit(f"wall {name}: nothing behind the decal {hit.obj.name}")
                profiles[name][i] = (behind, heights)
                recast += 1
        if not recast:
            return


def build_materials(package_ops, root, hits: list[Hit]) -> dict[tuple[str, int], bpy.types.Material]:
    objects = list({h.obj.name: h.obj for h in hits}.values())
    package_ops.refresh_materials_for_package_root(bpy.context, root, target_objects=objects)
    out = {}
    for h in hits:
        material = h.obj.material_slots[h.slot].material
        if material is None:
            raise SystemExit(f"{h.obj.name} slot {h.slot} has no material after the refresh")
        out[h.key] = material
    return out


def face_colours(hit: Hit) -> dict[str, tuple[float, ...]]:
    """Each colour attribute of the hit mesh, averaged over the hit face.

    The translated graphs read the mesh's vertex colour (RGB and alpha feed the
    layer blend); a plane without it reads black and the material has no albedo.
    """
    mesh = hit.obj.data
    poly = mesh.polygons[hit.polygon]
    out = {}
    for attr in mesh.color_attributes:
        if attr.domain == "CORNER":
            values = [attr.data[i].color for i in poly.loop_indices]
        elif attr.domain == "POINT":
            values = [attr.data[mesh.loops[i].vertex_index].color for i in poly.loop_indices]
        else:
            raise SystemExit(f"{hit.obj.name}: colour attribute {attr.name} on domain {attr.domain}")
        out[attr.name] = tuple(sum(v[c] for v in values) / len(values) for c in range(4))
    return out


def plane(name: str, corners: list[Vector], material, uv_scale: float, colours: dict, collection) -> bpy.types.Object:
    """A quad through four corners (counter-clockwise seen from the front), UVs in metres * scale,
    one flat value per colour attribute."""
    mesh = bpy.data.meshes.new(name)
    mesh.from_pydata([tuple(c) for c in corners], [], [(0, 1, 2, 3)])
    uv = mesh.uv_layers.new(name="UVMap")
    u_axis = (corners[1] - corners[0]).normalized()
    v_axis = (corners[3] - corners[0]).normalized()
    for loop in mesh.loops:
        offset = corners[loop.vertex_index] - corners[0]
        uv.data[loop.index].uv = (offset.dot(u_axis) * uv_scale, offset.dot(v_axis) * uv_scale)
    for attr_name, colour in colours.items():
        attr = mesh.color_attributes.new(attr_name, "FLOAT_COLOR", "CORNER")
        for item in attr.data:
            item.color = colour
    mesh.materials.append(material)
    obj = bpy.data.objects.new(name, mesh)
    collection.objects.link(obj)
    return obj


def retarget_drivers(tree, source, target) -> int:
    """Point every driver target of ``tree`` that reads ``source`` at ``target``; the count moved."""
    animation = getattr(tree, "animation_data", None) if tree is not None else None
    moved = 0
    for curve in animation.drivers if animation is not None else ():
        for variable in curve.driver.variables:
            for slot in variable.targets:
                if slot.id == source:
                    slot.id = target
                    moved += 1
    return moved


def build_rig(opts: dict) -> dict:
    package_ops, root = register_addon()
    to_hangar = root.matrix_world.copy()
    probe = to_hangar @ opts["probe"]
    box = find_box(probe)
    open_clips = set_open_pose(package_ops, root, "snap_last")
    found = {**box, **find_floor(probe, box["walls"])}
    set_open_pose(package_ops, root, "none")
    floor_z = found["floor_z"]
    top = found["ceiling"].location.z - floor_z
    # The origin of the rig: the floor point under the probe.
    shift = Matrix.Translation(-Vector((probe.x, probe.y, floor_z)))
    profiles = wall_profiles(probe, floor_z, top)
    skip_overlays(package_ops, root, profiles)
    # Each wall spans the deepest band of the two walls beside it, so the corners overlap.
    deepest = {}
    for name, axis, side in WALLS:
        coords = [hit.location[0 if axis == "x" else 1] for hit, _ in profiles[name]]
        deepest[name] = max(coords) if side > 0 else min(coords)
    x0, x1 = deepest["-X"] - probe.x, deepest["+X"] - probe.x
    y0, y1 = deepest["-Y"] - probe.y, deepest["+Y"] - probe.y

    shapes = {
        "floor": (found["floor"], [Vector((x0, y0, 0)), Vector((x1, y0, 0)), Vector((x1, y1, 0)), Vector((x0, y1, 0))]),
        "ceiling": (found["ceiling"], [Vector((x0, y0, top)), Vector((x0, y1, top)),
                                       Vector((x1, y1, top)), Vector((x1, y0, top))]),
    }
    for name, axis, side in WALLS:
        bands = profiles[name]
        centre = probe.x if axis == "x" else probe.y
        span = (y0, y1) if axis == "x" else (x0, x1)
        rows = [(z0, z1, hit.location[0 if axis == "x" else 1] - centre) for hit, (z0, z1) in bands]
        for n, (kind, index, quad) in enumerate(wall_quads(axis, side, span, rows)):
            shapes[f"wall {name} {n:02d} {kind}"] = (bands[index][0], [Vector(c) for c in quad])

    materials = build_materials(package_ops, root, [hit for hit, _ in shapes.values()])
    rig = bpy.data.collections.new(RIG_COLLECTION)
    bpy.context.scene.collection.children.link(rig)
    report = {"probe_hangar_space": list(opts["probe"]), "floor_z": floor_z, "ceiling_height_m": top,
              "floor_votes": found["floor_votes"], "wall_bands": BANDS, "open_clips": open_clips, "surfaces": {}}
    for name, (hit, corners) in shapes.items():
        scale = uv_per_metre(hit)
        colours = face_colours(hit)
        plane(f"SC {name}", corners, materials[hit.key], scale, colours, rig)
        report["surfaces"][name] = {
            "source_object": hit.obj.name, "material": materials[hit.key].name,
            "material_source": materials[hit.key].get("starbreaker_material_source"),
            "uv_per_metre": scale, "hit": list(shift @ hit.location),
            "colours": {k: list(v) for k, v in colours.items()},
        }

    lights = [o for o in bpy.data.objects if o.type == "LIGHT"]
    for light in lights:
        # Own light data: the camera-fade driver (WOR-1966) reads the lamp's position, so it
        # must read the shifted copy; a driver left on the hangar lamp makes
        # ``libraries.write`` take the whole hangar and its package root along (WOR-2042).
        copy = bpy.data.objects.new(light.name, light.data.copy())
        retarget_drivers(copy.data.node_tree, light, copy)
        copy.matrix_world = shift @ light.matrix_world
        copy.hide_render = light.hide_render
        for key in light.keys():
            copy[key] = light[key]
        rig.objects.link(copy)
    report["lights"] = dict(Counter(o.data.type for o in lights))
    report["lights_hidden"] = sum(o.hide_render for o in lights)

    out = opts["output"].resolve()
    out.parent.mkdir(parents=True, exist_ok=True)
    bpy.data.libraries.write(str(out), {rig}, path_remap="ABSOLUTE", fake_user=True)
    report["rig_blend"] = str(out)
    return report


def main() -> None:
    opts = parse_args()
    report = build_rig(opts)
    text = json.dumps(report, indent=2, default=str)
    if opts["report"] is not None:
        opts["report"].write_text(text, encoding="utf-8")
    print("SC_RIG_REPORT " + json.dumps(report, default=str))


if __name__ == "__main__":
    main()
