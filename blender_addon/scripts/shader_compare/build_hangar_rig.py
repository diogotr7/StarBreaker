"""Run in Blender: make the light-only hangar rig from a hangar export (WOR-1320).

    blender -b --factory-startup <hangar package>/scene.blend \
        --python blender_addon/scripts/shader_compare/build_hangar_rig.py -- \
        <rig.blend> --probe X,Y,Z [--report rig.json]

The full hangar does not fit in 12 GB of VRAM. The rig keeps only:

- every light of the hangar export (position, colour, energy as the export wrote them);
- a flat floor, four flat walls and a flat ceiling, each with the hangar's own material
  at that place.

``--probe`` is one point inside the hangar, in hangar space (the package root's
frame). Everything else comes from rays cast from it: the floor (the most common
surface under a grid of downward rays), the four walls (rays along +-X and +-Y),
the ceiling (a ray up; each one must hit), and the texture scale of each surface (UV area per
world area of the face the ray hit). The rig is moved so the floor point under the
probe is the origin: the ship stands there.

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
    from starbreaker_addon.runtime.constants import PROP_PACKAGE_ROOT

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


def uv_per_metre(hit: Hit) -> float:
    """UV units per metre on the hit face: sqrt(UV area / world area)."""
    mesh = hit.obj.data
    uv = mesh.uv_layers.active
    poly = mesh.polygons[hit.polygon]
    if uv is None or len(poly.loop_indices) < 3:
        raise SystemExit(f"{hit.obj.name} face {hit.polygon}: no UV layer or not a face, so no texture scale")
    world = [hit.obj.matrix_world @ mesh.vertices[mesh.loops[i].vertex_index].co for i in poly.loop_indices]
    uvs = [Vector((*uv.data[i].uv, 0.0)) for i in poly.loop_indices]

    def area(points):
        return sum(((points[i] - points[0]).cross(points[i + 1] - points[0])).length for i in range(1, len(points) - 1)) / 2

    world_area, uv_area = area(world), area(uvs)
    if world_area <= 0 or uv_area <= 0:
        raise SystemExit(f"{hit.obj.name} face {hit.polygon}: zero area (world {world_area}, UV {uv_area})")
    return math.sqrt(uv_area / world_area)


def find_surfaces(probe: Vector) -> dict:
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
    return {"walls": walls, "ceiling": ceiling, "floor": floor[0], "floor_z": floor_z,
            "floor_votes": dict(by_material.most_common(5))}


def _material_name(hit: Hit) -> str:
    slot = hit.obj.material_slots[hit.slot] if hit.slot < len(hit.obj.material_slots) else None
    return slot.material.name if slot is not None and slot.material is not None else ""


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


def build_rig(opts: dict) -> dict:
    package_ops, root = register_addon()
    to_hangar = root.matrix_world.copy()
    probe = to_hangar @ opts["probe"]
    found = find_surfaces(probe)
    walls, floor_z = found["walls"], found["floor_z"]
    ceiling_z = found["ceiling"].location.z
    surfaces = {"floor": found["floor"], **{f"wall {k}": h for k, h in walls.items()}, "ceiling": found["ceiling"]}
    materials = build_materials(package_ops, root, list(surfaces.values()))

    # The origin of the rig: the floor point under the probe.
    shift = Matrix.Translation(-Vector((probe.x, probe.y, floor_z)))
    x0, x1 = walls["-X"].location.x - probe.x, walls["+X"].location.x - probe.x
    y0, y1 = walls["-Y"].location.y - probe.y, walls["+Y"].location.y - probe.y
    top = ceiling_z - floor_z
    rig = bpy.data.collections.new(RIG_COLLECTION)
    bpy.context.scene.collection.children.link(rig)
    corners = {
        "floor": [Vector((x0, y0, 0)), Vector((x1, y0, 0)), Vector((x1, y1, 0)), Vector((x0, y1, 0))],
        "ceiling": [Vector((x0, y0, top)), Vector((x0, y1, top)), Vector((x1, y1, top)), Vector((x1, y0, top))],
        # Walls face into the hangar.
        "wall +X": [Vector((x1, y1, 0)), Vector((x1, y0, 0)), Vector((x1, y0, top)), Vector((x1, y1, top))],
        "wall -X": [Vector((x0, y0, 0)), Vector((x0, y1, 0)), Vector((x0, y1, top)), Vector((x0, y0, top))],
        "wall +Y": [Vector((x0, y1, 0)), Vector((x1, y1, 0)), Vector((x1, y1, top)), Vector((x0, y1, top))],
        "wall -Y": [Vector((x1, y0, 0)), Vector((x0, y0, 0)), Vector((x0, y0, top)), Vector((x1, y0, top))],
    }
    report = {"probe_hangar_space": list(opts["probe"]), "floor_z": floor_z, "ceiling_height_m": top,
              "floor_votes": found["floor_votes"], "surfaces": {}}
    for name, hit in surfaces.items():
        scale = uv_per_metre(hit)
        colours = face_colours(hit)
        plane(f"SC {name}", corners[name], materials[hit.key], scale, colours, rig)
        report["surfaces"][name] = {
            "source_object": hit.obj.name, "material": materials[hit.key].name,
            "material_source": materials[hit.key].get("starbreaker_material_source"),
            "uv_per_metre": scale, "hit": list(shift @ hit.location),
            "colours": {k: list(v) for k, v in colours.items()},
        }

    lights = [o for o in bpy.data.objects if o.type == "LIGHT"]
    for light in lights:
        copy = bpy.data.objects.new(light.name, light.data)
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
