"""Headless Blender probe for ``test_relief_pom_host_mesh_blender.py`` (WOR-1388).

One mesh: a host quad (slot 0) in the z = 0 plane whose corner values are linear in x and y,
and a decal quad (slot 1) just above it with its own (atlas) values. The decal quad reaches
past the host triangle under its centre, so the transfer must extrapolate. Runs
``move_host_values_under_decals`` twice and writes the corner values to the JSON file named
after ``--``. All values are synthetic.
"""

import json
import sys
from pathlib import Path

import bpy

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from starbreaker_addon.runtime.importer.relief_pom_host_mesh import (  # noqa: E402
    DECAL_LAYER_NAMES,
    move_host_values_under_decals,
    restore_decal_values,
)

result_path = Path(sys.argv[sys.argv.index("--") + 1])

verts = [
    (0.0, 0.0, 0.0), (4.0, 0.0, 0.0), (4.0, 4.0, 0.0), (0.0, 4.0, 0.0),  # host
    (0.5, 0.5, 0.001), (3.5, 0.5, 0.001), (3.5, 1.5, 0.001), (0.5, 1.5, 0.001),  # decal
]
mesh = bpy.data.meshes.new("relief_host_probe")
mesh.from_pydata(verts, [], [(0, 1, 2, 3), (4, 5, 6, 7)])
mesh.polygons[1].material_index = 1


def host_uv(p):
    return (0.1 * p[0] + 0.2, 0.05 * p[1] + 0.3)


def host_uv2(p):
    return (0.25 * p[0], -0.5 * p[1] + 1.0)


def host_color(p):
    return (0.1 + 0.2 * p[0], 0.2 * p[1], 0.5, 1.0)


uv = mesh.uv_layers.new(name="UVMap")
uv2 = mesh.uv_layers.new(name="UVMap.001")
color = mesh.color_attributes.new("Color", "FLOAT_COLOR", "CORNER")
decal_values = {}
for loop in mesh.loops:
    p = verts[loop.vertex_index]
    if loop.index < 4:
        uv.data[loop.index].uv = host_uv(p)
        uv2.data[loop.index].uv = host_uv2(p)
        color.data[loop.index].color = host_color(p)
    else:
        own = (0.9 - 0.01 * loop.index, 0.7 + 0.02 * loop.index)
        uv.data[loop.index].uv = own
        uv2.data[loop.index].uv = (own[1], own[0])
        color.data[loop.index].color = (0.3, 0.6, 0.9, 0.25)
        decal_values[loop.index] = {"uv": own, "uv2": (own[1], own[0]), "color": (0.3, 0.6, 0.9, 0.25)}


def corner_report():
    out = {}
    for loop in mesh.loops:
        if loop.index < 4:
            continue
        p = verts[loop.vertex_index]
        out[str(loop.index)] = {
            "uv": list(uv.data[loop.index].uv),
            "uv2": list(uv2.data[loop.index].uv),
            "color": list(mesh.color_attributes["Color"].data[loop.index].color),
            "want_uv": host_uv(p),
            "want_uv2": host_uv2(p),
            "want_color": host_color(p),
            "decal_uv": list(mesh.uv_layers[DECAL_LAYER_NAMES["UVMap"]].data[loop.index].uv),
            "decal_uv2": list(mesh.uv_layers[DECAL_LAYER_NAMES["UVMap.001"]].data[loop.index].uv),
            "decal_color": list(mesh.color_attributes[DECAL_LAYER_NAMES["Color"]].data[loop.index].color),
            "own": decal_values[loop.index],
        }
    return out


first = move_host_values_under_decals(mesh, [1], [0])
first_corners = corner_report()
second = move_host_values_under_decals(mesh, [1], [0])
second_corners = corner_report()
restored = restore_decal_values(mesh, [1])
restored_corners = corner_report()
result_path.write_text(
    json.dumps(
        {
            "first": {str(k): v for k, v in first.items()},
            "second": {str(k): v for k, v in second.items()},
            "first_corners": first_corners,
            "second_corners": second_corners,
            "restored": restored,
            "restored_corners": restored_corners,
            "host_uv": [list(uv.data[i].uv) for i in range(4)],
        }
    ),
    encoding="utf-8",
)
