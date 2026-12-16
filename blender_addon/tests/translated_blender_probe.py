"""Run in Blender: the values of the emitted node groups against the graph, in Cycles.

``blender -b --factory-startup --python translated_blender_probe.py -- <result.json>``

For each synthetic graph (``shader_graph_samples``) the add-on builds the
material on a plane. For each surface value, the probe renders what goes into
``SB To Principled`` as an emission (one pixel, a narrow camera at a known
point of the plane) and writes the rendered value next to the value of the
graph (``shader_graph_eval``). ``test_translated_blender.py`` runs this file
and compares. All data is synthetic: the textures are made here.
"""

from __future__ import annotations

import json
import math
import struct
import sys
import tempfile
import types
import zlib
from pathlib import Path

import bpy

TESTS = Path(__file__).resolve().parent
sys.path[:0] = [str(TESTS.parent), str(TESTS)]

import shader_graph_samples as samples  # noqa: E402
from shader_graph_eval import evaluate, vec  # noqa: E402
from starbreaker_addon.runtime import shader_graph  # noqa: E402
from starbreaker_addon.runtime import shader_graph_plan as planning  # noqa: E402
from starbreaker_addon.manifest import MaterialSidecar, PaletteRecord, SubmaterialRecord  # noqa: E402
from starbreaker_addon.runtime.constants import (  # noqa: E402
    MATERIAL_BUILT_TRANSLATED,
    MATERIAL_SOURCE_TRANSLATED,
    PROP_MATERIAL_SOURCE,
    SCENE_MATERIAL_SOURCE_PROP,
    SCENE_SEASON_PROP,
)
from starbreaker_addon.runtime.importer import PackageImporter  # noqa: E402
from starbreaker_addon.runtime.importer.to_principled import TO_PRINCIPLED_INPUTS  # noqa: E402

FIXTURES = TESTS.parents[1] / "crates" / "starbreaker-shadergraph" / "tests" / "fixtures" / "contract_v12"
SIZE = 4  # texels on each side of a test texture
POINT = (0.3, -0.2)  # where the camera looks, on a plane from -1 to 1
CAMERA_DISTANCE = 3.0
SEASON = 0.6  # synthetic: the scene setting that the ``season`` view input reads
VERTEX_COLOR = (128 / 255, 64 / 255, 191 / 255, 102 / 255)  # stored bytes
PALETTE = {
    "Primary": (0.8, 0.2, 0.1), "Primary SpecColor": (0.3, 0.4, 0.5), "Primary Glossiness": 0.6,
    "Decal Red": (0.9, 0.1, 0.2), "Decal Green": (0.1, 0.7, 0.3), "Decal Blue": (0.2, 0.3, 0.6),
}
# An emission cannot be negative: the probe renders `value * SCALE + OFFSET`.
SCALE, OFFSET = 0.1, 0.5
EXACT, NEAR = 2e-4, 2e-2  # tolerance: a value of constants, and a value that changes over the pixel


def texel_bytes(name: str, x: int, row_from_bottom: int) -> tuple[int, int, int, int]:
    k = sum(map(ord, name))
    alpha = 0 if (x, row_from_bottom) == (1, 2) else (k * 7 + 50 * x + 20 * row_from_bottom) % 200 + 40
    return (k * 3 + 61 * x + 17 * row_from_bottom) % 256, (k * 5 + 29 * x + 83 * row_from_bottom) % 256, (k + 113 * x + 47 * row_from_bottom) % 256, alpha


def write_png(path: Path) -> None:
    rows = [bytes(c for x in range(SIZE) for c in texel_bytes(path.name, x, SIZE - 1 - row)) for row in range(SIZE)]

    def chunk(tag: bytes, data: bytes) -> bytes:
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)

    header = struct.pack(">IIBBBBB", SIZE, SIZE, 8, 6, 0, 0, 0)
    body = zlib.compress(b"".join(b"\x00" + row for row in rows))
    path.write_bytes(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", body) + chunk(b"IEND", b""))


def srgb_to_linear(c: float) -> float:
    return c / 12.92 if c <= 0.04045 else math.pow((c + 0.055) / 1.055, 2.4)


def sampler(files: dict[str, str], encodings: dict[str, str]):
    """What the shader's sampler returns: nearest texel, the texture repeats, V goes down."""

    def sample(texture: str, uv: tuple) -> tuple:
        x = int(math.floor((uv[0] - math.floor(uv[0])) * SIZE))
        v_up = 1.0 - uv[1]
        row = int(math.floor((v_up - math.floor(v_up)) * SIZE))
        r, g, b, a = (c / 255 for c in texel_bytes(Path(files[texture]).name, x, row))
        color = (r, g, b)
        if encodings[texture] == "srgb":
            color = tuple(srgb_to_linear(c) for c in color)
        if encodings[texture] == "signed":
            color = tuple(2.0 * c - 1.0 for c in color)
        return color, a

    return sample


class Importer(PackageImporter):
    """The real importer, with no package: only what the translated builder uses."""

    def __init__(self, root: Path) -> None:
        self.package = types.SimpleNamespace(
            package_name="probe", export_root=root, resolve_path=lambda relative: root / relative, scene=types.SimpleNamespace(raw={}),
        )
        self.context = types.SimpleNamespace(scene=types.SimpleNamespace(**{SCENE_MATERIAL_SOURCE_PROP: MATERIAL_SOURCE_TRANSLATED}))
        self.package_root = None

    def _palette_group_node(self, nodes, links, palette, *, x, y):
        name = "StarBreaker Palette probe"
        tree = bpy.data.node_groups.get(name)
        if tree is None:
            tree = bpy.data.node_groups.new(name, "ShaderNodeTree")
            output = tree.nodes.new("NodeGroupOutput")
            for socket_name, value in PALETTE.items():
                is_float = isinstance(value, float)
                tree.interface.new_socket(name=socket_name, in_out="OUTPUT", socket_type="NodeSocketFloat" if is_float else "NodeSocketColor")
                source = tree.nodes.new("ShaderNodeValue" if is_float else "ShaderNodeRGB")
                source.outputs[0].default_value = value if is_float else (*value, 1.0)
                tree.links.new(source.outputs[0], output.inputs[socket_name])
        node = nodes.new("ShaderNodeGroup")
        node.node_tree = tree
        return node


def setup_scene() -> tuple:
    bpy.ops.wm.read_factory_settings(use_empty=True)
    scene = bpy.context.scene
    scene.render.engine = "CYCLES"
    scene.cycles.device = "CPU"
    scene.cycles.samples = 1
    scene.cycles.use_denoising = False
    scene.render.resolution_x = scene.render.resolution_y = 1
    scene.render.resolution_percentage = 100
    scene.render.image_settings.file_format = "OPEN_EXR"
    scene.render.image_settings.color_depth = "32"
    bpy.ops.mesh.primitive_plane_add(size=2)
    plane = bpy.context.object
    mesh = plane.data
    second = mesh.uv_layers.new(name="UVMap.001")
    for first, other in zip(mesh.uv_layers["UVMap"].data, second.data):
        other.uv = (0.5 * first.uv[0] + 0.25, 0.5 * first.uv[1] + 0.1)
    colors = mesh.color_attributes.new("Color", "BYTE_COLOR", "CORNER")
    for item in colors.data:
        item.color_srgb = VERTEX_COLOR
    camera = bpy.data.objects.new("camera", bpy.data.cameras.new("camera"))
    camera.data.lens = 20000.0  # the pixel is 0.005 wide on the plane
    scene.collection.objects.link(camera)
    scene.camera = camera
    return scene, plane, camera


def look(camera, front: bool) -> None:
    camera.location = (POINT[0], POINT[1], CAMERA_DISTANCE if front else -CAMERA_DISTANCE)
    camera.rotation_euler = (0.0, 0.0, 0.0) if front else (math.pi, 0.0, 0.0)


def mesh_attributes(front: bool) -> dict[str, object]:
    """The mesh attributes at ``POINT`` as the pixel shader gets them (the contract's table)."""
    u, v = (POINT[0] + 1.0) / 2.0, (POINT[1] + 1.0) / 2.0
    return {
        "uv": (u, 1.0 - v, 0.0),
        "uv2": (0.5 * u + 0.25, 1.0 - (0.5 * v + 0.1), 0.0),
        "tangent": (1.0, 0.0, 0.0),
        "bitangent": (0.0, -1.0, 0.0),  # along rising V of the game's UV, on both faces
        "normal": (0.0, 0.0, 1.0),  # the normal of the mesh, on both faces
        "position": (0.0, 0.0, -CAMERA_DISTANCE if front else CAMERA_DISTANCE),
        "color": VERTEX_COLOR[:3],
        "color_alpha": VERTEX_COLOR[3],
        "front_facing": 1.0 if front else 0.0,
    }


def render_pixel(scene) -> list[float]:
    path = str(Path(bpy.app.tempdir) / "probe.exr")
    scene.render.filepath = path
    bpy.ops.render.render(write_still=True)
    image = bpy.data.images.load(path, check_existing=False)
    pixel = list(image.pixels[:3])
    bpy.data.images.remove(image)
    return pixel


def use_nearest_texel(tree, seen: set) -> None:
    """The test textures are 4 texels wide: a filtered read would mix them."""
    if tree.name in seen:
        return
    seen.add(tree.name)
    for node in tree.nodes:
        if node.bl_idname == "ShaderNodeTexImage":
            node.interpolation = "Closest"
        elif node.bl_idname == "ShaderNodeGroup" and node.node_tree is not None:
            use_nearest_texel(node.node_tree, seen)


def surface_values(scene, material) -> dict[str, list[float]]:
    """Render what goes into each input of ``SB To Principled``."""
    tree = material.node_tree
    nodes, links = tree.nodes, tree.links
    lighting = next(n for n in nodes if n.bl_idname == "ShaderNodeGroup" and n.node_tree.name.startswith("SB To Principled"))
    output = next(n for n in nodes if n.bl_idname == "ShaderNodeOutputMaterial")
    remap, emission = nodes.new("ShaderNodeVectorMath"), nodes.new("ShaderNodeEmission")
    remap.operation = "MULTIPLY_ADD"
    remap.inputs[1].default_value, remap.inputs[2].default_value = (SCALE,) * 3, (OFFSET,) * 3
    links.new(remap.outputs[0], emission.inputs["Color"])
    links.new(emission.outputs[0], output.inputs["Surface"])
    values = {}
    for name, socket_name in TO_PRINCIPLED_INPUTS.items():
        socket = lighting.inputs[socket_name]
        for link in list(remap.inputs[0].links):
            links.remove(link)
        if socket.is_linked:
            links.new(socket.links[0].from_socket, remap.inputs[0])
        else:
            constant = socket.default_value
            remap.inputs[0].default_value = (constant,) * 3 if isinstance(constant, float) else tuple(constant)[:3]
        values[name] = [(c - OFFSET) / SCALE for c in render_pixel(scene)]
    nodes.remove(remap)
    nodes.remove(emission)
    links.new(lighting.outputs[0], output.inputs["Surface"])
    return values


def main(result_path: str) -> None:
    scene, plane, camera = setup_scene()
    scene[SCENE_SEASON_PROP] = SEASON
    directory = tempfile.TemporaryDirectory()
    root = Path(directory.name)
    full = json.loads((FIXTURES / "valid" / "full.json").read_text(encoding="utf-8"))
    full["inputs"] = [i for i in full["inputs"] if i["class"] != "view"]
    full["inputs"][2]["entry"] = 1
    del full["outputs"]["emission"]
    cases = [(samples.one_op(op), samples.OP_VALUES, True, ("albedo",), EXACT) for op in samples.OPERANDS]
    # Compare minimum epsilon is FLT_EPSILON, not an arbitrary tolerance.
    cases += [(samples.one_op("compare"), {"A": 0.0, "B": b, "C": 0.0}, True, ("albedo",), EXACT)
              for b in (2.0 ** -23, 2.0 ** -22)]
    cases += [
        (samples.constants(), {}, True, None, EXACT),
        (samples.attributes(), {}, True, None, NEAR),
        (samples.attributes(), {}, False, None, NEAR),
        (samples.parallax(2), {"Tiling": 2.0, "Depth": 0.3}, True, None, EXACT),
        (samples.view_distance(), {"Fade": 0.1}, True, None, NEAR),
        (samples.season(), {}, True, None, NEAR),
        (full, {"Test Amount": 0.4, "Test Field": [0.2, 0.5, 0.9]}, True, None, NEAR),
    ]
    rows = []
    importer = Importer(root)
    decal = {colour: list(PALETTE["Decal " + colour.title()]) for colour in ("red", "green", "blue")}
    palette = PaletteRecord.from_value({"id": "probe", "finish": {"primary": {"specular": [0.3, 0.4, 0.5], "glossiness": 0.6}}, "decal": decal})
    for document, values, front, only, tolerance in cases:
        key = document["variant_key"]
        graph_path = root / planning.graph_relative_path(key)
        graph_path.parent.mkdir(parents=True, exist_ok=True)
        graph_path.write_text(json.dumps(document), encoding="utf-8")
        textures = {i["name"]: f"Data/Textures/{i['name'].replace(' ', '_')}.png" for i in document["inputs"] if "encoding" in i}
        for relative in textures.values():
            (root / relative).parent.mkdir(parents=True, exist_ok=True)
            write_png(root / relative)
        binding = {"variant_key": key, "values": values, "textures": textures}
        record = SubmaterialRecord.from_value({"index": 0, "submaterial_name": key, "shader_family": document["family"], planning.SIDECAR_FIELD: binding})
        sidecar = MaterialSidecar.from_value({"source_material_path": f"Data/{key}.mtl", "submaterials": []})
        material = bpy.data.materials.new(f"{key} {'front' if front else 'back'}")
        # The entry that the import, the material refresh and the paint rebuild use.
        importer._build_managed_material(material, f"Data/{key}.materials.json", sidecar, record, palette, key)
        if material.get(PROP_MATERIAL_SOURCE) != MATERIAL_BUILT_TRANSLATED:
            rows.append({"case": material.name, "output": "built from the graph", "got": [0.0], "want": [1.0], "tolerance": 0.0, "note": str(importer.translation_report())})
            continue
        plane.data.materials.clear()
        plane.data.materials.append(material)
        look(camera, front)
        if key.startswith("parallax"):  # the complete material renders, with the Principled BSDF
            scene.world = scene.world or bpy.data.worlds.new("world")
            lit = render_pixel(scene)
            rows.append({"case": material.name, "output": "complete material is finite", "got": [float(all(map(math.isfinite, lit)))], "want": [1.0], "tolerance": 0.0})
        use_nearest_texel(material.node_tree, set())
        graph = shader_graph.parse_graph(document)
        inputs = dict(values)
        attributes = mesh_attributes(front)
        for item in graph.inputs:
            if item.attribute:
                inputs[item.name] = attributes[item.attribute]
            if item.input_class == "view":  # the camera looks straight at the point
                inputs[item.name] = SEASON if item.name == planning.VIEW_SEASON else CAMERA_DISTANCE
            if item.input_class == "palette_entry":
                inputs[item.name] = PALETTE[planning.palette_output(item.entry, item.part)]
        want = evaluate(graph, inputs, sampler(textures, {i.name: i.encoding for i in graph.inputs}))
        got = surface_values(scene, material)
        for name, value in want.items():
            if only is None or name in only:
                is_vector = shader_graph.SURFACE_OUTPUTS[name] == "vector"
                rows.append({"case": material.name, "output": name, "got": got[name] if is_vector else got[name][:1],
                             "want": list(vec(value)) if is_vector else [value], "tolerance": tolerance})
    Path(result_path).write_text(json.dumps({"blender": bpy.app.version_string, "rows": rows}), encoding="utf-8")
    directory.cleanup()


if __name__ == "__main__":
    main(sys.argv[sys.argv.index("--") + 1])
