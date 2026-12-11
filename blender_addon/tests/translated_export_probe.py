"""Run in Blender: the emitted node groups against the graphs of a real export, in Cycles.

``blender -b --factory-startup --python translated_export_probe.py -- <export root> <result.json> [<variant key> ...]``

``translated_blender_probe.py`` does this check with synthetic graphs. This
file does it with the graphs, the material records and the textures of an
export that the user made (``starbreaker entity export ... --shader-graphs``).
The export is game data: it is not in the repository, and the result file
must stay out of it also.

For each graph file the probe takes the first material record of that
variant, builds the material with the add-on on a plane, and renders each
surface value at ``POINTS`` (see ``translated_blender_probe.surface_values``).
It calls the translated builder directly. Refused records stay errors in the
result; the partial probe importer must never enter a legacy builder.
The reference is ``shader_graph_eval`` with the stored texels of the export's
images. Texture reads are "nearest texel" on both sides.

A point counts only if the value of the graph is stable there: the reference
is computed again with the texture coordinate moved by ``NUDGE`` in four
directions. If a value changes (the point is on the edge of a texel, or on a
step of the graph), the point is set aside. Blender computes with 32-bit
floats, so on such a point it can be on the other side of the edge.

The result also has, for each variant: the number of Image Texture nodes
that Cycles gets (groups expanded) and of different images, and whether the
complete material renders a finite pixel.
"""

from __future__ import annotations

import json
import math
import sys
from collections import OrderedDict
from pathlib import Path

import bpy
import numpy

TESTS = Path(__file__).resolve().parent
sys.path[:0] = [str(TESTS.parent), str(TESTS)]

import translated_blender_probe as probe  # noqa: E402
from shader_graph_eval import evaluate, vec  # noqa: E402
from starbreaker_addon.manifest import PaletteRecord, SubmaterialRecord  # noqa: E402
from starbreaker_addon.runtime import shader_graph  # noqa: E402
from starbreaker_addon.runtime import shader_graph_plan as planning  # noqa: E402
from starbreaker_addon.templates import template_plan_for_submaterial  # noqa: E402

#: (point on the plane, front face). The plane goes from -1 to 1.
POINTS = (((0.3, -0.2), True), ((-0.61, 0.47), True), ((0.113, 0.829), True), ((-0.37, -0.74), False))
NUDGE = 4e-6  # in texture coordinate units; much more than the error of a 32-bit float near 1
PIXEL = 1e-6  # width of the rendered pixel on the plane
TOLERANCE = 1e-3  # times max(1, |value|)
IMAGES_KEPT = 24
PALETTE = {
    "Primary": (0.8, 0.2, 0.1), "Primary SpecColor": (0.3, 0.4, 0.5), "Primary Glossiness": 0.6,
    "Secondary": (0.1, 0.5, 0.7), "Secondary SpecColor": (0.6, 0.2, 0.3), "Secondary Glossiness": 0.35,
    "Tertiary": (0.4, 0.9, 0.2), "Tertiary SpecColor": (0.15, 0.25, 0.7), "Tertiary Glossiness": 0.8,
    "Decal Red": (0.9, 0.1, 0.2), "Decal Green": (0.1, 0.7, 0.3), "Decal Blue": (0.2, 0.3, 0.6),
}


class Texels:
    """The stored texels of the export's images (not through the add-on's loader)."""

    def __init__(self) -> None:
        self.images: OrderedDict[str, numpy.ndarray] = OrderedDict()

    def image(self, path: str) -> numpy.ndarray:
        if path == planning.RENDER_TO_TEXTURE:
            # The probe has no object: the render target has no image, all four channels 0
            # (docs/decomposed-export-contract.md, `shader_graph` textures; WOR-1416).
            return numpy.zeros((1, 1, 4), dtype=numpy.uint8)
        if path in self.images:
            self.images.move_to_end(path)
            return self.images[path]
        image = bpy.data.images.load(path, check_existing=False)
        image.colorspace_settings.name = "Non-Color"
        image.alpha_mode = "CHANNEL_PACKED"
        image.reload()
        width, height = image.size
        pixels = numpy.empty(width * height * 4, dtype=numpy.float32)
        image.pixels.foreach_get(pixels)
        pixels = pixels.reshape(height, width, 4)  # row 0 is the bottom row
        if not image.is_float:
            pixels = numpy.rint(pixels * 255.0).astype(numpy.uint8)
        bpy.data.images.remove(image)
        self.images[path] = pixels
        if len(self.images) > IMAGES_KEPT:
            self.images.popitem(last=False)
        return pixels

    def sampler(self, files: dict[str, str], encodings: dict[str, str]):
        def sample(texture: str, uv: tuple) -> tuple:
            pixels = self.image(files[texture])
            height, width = pixels.shape[:2]
            x = int(math.floor((uv[0] - math.floor(uv[0])) * width)) % width
            v_up = 1.0 - uv[1]
            row = int(math.floor((v_up - math.floor(v_up)) * height)) % height
            scale = 255.0 if pixels.dtype == numpy.uint8 else 1.0
            r, g, b, a = (float(c) / scale for c in pixels[row, x])
            color = (r, g, b)
            if encodings[texture] == "srgb":
                color = tuple(probe.srgb_to_linear(c) for c in color)
            if encodings[texture] == "signed":
                color = tuple(2.0 * c - 1.0 for c in color)
            return color, a

        return sample


def first_records(root: Path) -> dict[str, tuple[str, dict, dict]]:
    """Variant key -> (sidecar path, sidecar, the first submaterial record of the variant)."""
    found: dict[str, tuple[str, dict, dict]] = {}
    for path in sorted((root / "Data").rglob("*.materials.json")):
        sidecar = json.loads(path.read_text(encoding="utf-8"))
        for record in sidecar.get("submaterials", []):
            binding = record.get(planning.SIDECAR_FIELD)
            if not isinstance(binding, dict):
                continue
            # The graph without parallax of the material is a variant also: the
            # same record, with that graph as its graph.
            flat = binding.get(planning.WITHOUT_PARALLAX_FIELD)
            for graph in (binding, flat) if isinstance(flat, dict) else (binding,):
                if graph.get("variant_key") not in found:
                    found[graph["variant_key"]] = (path.relative_to(root).as_posix(), sidecar, {**record, planning.SIDECAR_FIELD: graph})
    return found


def texture_reads(tree, images: set) -> int:
    """Image Texture nodes as Cycles gets them: a group counts each time it is used."""
    count = 0
    for node in tree.nodes:
        if node.bl_idname == "ShaderNodeTexImage":
            count += 1
            images.add(node.image.name if node.image else None)
        elif node.bl_idname == "ShaderNodeGroup" and node.node_tree is not None:
            count += texture_reads(node.node_tree, images)
    return count


def view_values(scene, material, camera, graph, front: bool) -> dict:
    """View inputs of this one-pixel camera; sample Blender's random input.

    Sampling its White Noise input checks graph arithmetic, not engine dither
    parity. No runtime value is written into a production graph or binding.
    """
    distance = probe.CAMERA_DISTANCE
    values = {planning.VIEW_DISTANCE: distance, planning.VIEW_DEPTH: distance,
              planning.VIEW_TANGENT: (0.0, 0.0, distance if front else -distance),
              planning.CAMERA_RIGHT: tuple(camera.rotation_euler.to_matrix().col[0]),
              planning.SCREEN_POSITION: (distance * 0.5, distance * 0.5, 0.0)}
    if not any(i.name == planning.VIEW_DITHER for i in graph.inputs):
        return values
    tree = material.node_tree
    output = next(n for n in tree.nodes if n.bl_idname == "ShaderNodeOutputMaterial")
    previous = output.inputs["Surface"].links[0].from_socket
    geometry = tree.nodes.new("ShaderNodeNewGeometry")
    noise = tree.nodes.new("ShaderNodeTexWhiteNoise")
    noise.noise_dimensions = "3D"
    emission = tree.nodes.new("ShaderNodeEmission")
    tree.links.new(geometry.outputs["Position"], noise.inputs["Vector"])
    tree.links.new(noise.outputs["Value"], emission.inputs["Color"])
    tree.links.new(emission.outputs[0], output.inputs["Surface"])
    values[planning.VIEW_DITHER] = probe.render_pixel(scene)[0]
    tree.links.new(previous, output.inputs["Surface"])
    for node in (emission, noise, geometry):
        tree.nodes.remove(node)
    return values


def reference(graph, values: dict, attributes: dict, sample, views: dict) -> dict | None:
    """The surface values of the graph, or ``None`` if they are not stable at this point."""

    def at(du: float, dv: float) -> dict:
        inputs = dict(values)
        for item in graph.inputs:
            if item.attribute:
                value = attributes[item.attribute]
                if item.attribute in planning.UV_ATTRIBUTES:
                    value = (value[0] + du, value[1] + dv, value[2])
                inputs[item.name] = value
            if item.input_class == "view":
                inputs[item.name] = views[item.name]
        return evaluate(graph, inputs, sample)

    try:
        want = at(0.0, 0.0)
        others = [at(du, dv) for du, dv in ((NUDGE, NUDGE), (NUDGE, -NUDGE), (-NUDGE, NUDGE), (-NUDGE, -NUDGE))]
    except (ArithmeticError, ValueError):  # the shader's value is not a finite number here
        return None
    for name, value in want.items():
        for other in others:
            for a, b in zip(vec(value), vec(other[name])):
                if not math.isfinite(a) or abs(a - b) > 0.1 * TOLERANCE * max(1.0, abs(a)):
                    return None
    return want


def main(root: Path, result_path: str, only: list[str]) -> None:
    probe.PALETTE = PALETTE
    scene, plane, camera = probe.setup_scene()
    camera.data.type = "ORTHO"
    camera.data.ortho_scale = PIXEL
    scene.render.use_persistent_data = True
    scene.world = bpy.data.worlds.new("world")
    importer = probe.Importer(root)
    finish = {"specular": [0.3, 0.4, 0.5], "glossiness": 0.6}
    decal = {colour: list(PALETTE["Decal " + colour.title()]) for colour in ("red", "green", "blue")}
    palette = PaletteRecord.from_value(
        {"id": "probe", "finish": {channel: finish for channel in planning.PALETTE_ENTRY_CHANNELS.values()}, "decal": decal}
    )
    texels = Texels()
    rows, variants = [], []
    graph_files = sorted(p for p in (root / planning.GRAPH_DIR).glob("*.json") if p.name != "index.json")
    records = first_records(root)
    for graph_path in graph_files:
        key = graph_path.stem
        if only and key not in only:
            continue
        summary = {"variant_key": key, "points": 0, "set_aside": 0}
        variants.append(summary)
        if key not in records:
            summary["error"] = "no material record has this variant"
            continue
        _, _, record_value = records[key]
        graph = shader_graph.load_graph(graph_path)
        binding = planning.material_binding(record_value)
        record = SubmaterialRecord.from_value(record_value)
        material = bpy.data.materials.new(key)
        material.use_nodes = True
        built = importer._build_translated_material(material, record, palette, template_plan_for_submaterial(record))
        summary.update(material=record.submaterial_name, family=graph.family, ops=len(graph.ops), regions=len(graph.regions))
        if not built:
            decision = importer._translated_state()["report"][material.name]
            summary["error"] = "not built from the graph: " + json.dumps([decision])
            bpy.data.materials.remove(material)
            continue
        images: set = set()
        summary["texture_reads"] = texture_reads(material.node_tree, images)
        summary["images"] = len(images)
        plane.data.materials.clear()
        plane.data.materials.append(material)
        probe.POINT = POINTS[0][0]
        probe.look(camera, True)
        summary["complete_material_is_finite"] = all(map(math.isfinite, probe.render_pixel(scene)))
        probe.use_nearest_texel(material.node_tree, set())
        values = dict(binding.values)
        for item in graph.inputs:
            if item.input_class == "palette_entry":
                values[item.name] = PALETTE[planning.palette_output(item.entry, item.part)]
        files = {name: relative if relative == planning.RENDER_TO_TEXTURE else str(root / relative)
                 for name, relative in binding.textures.items()}
        sample = texels.sampler(files, {i.name: i.encoding for i in graph.inputs})
        for point, front in POINTS:
            probe.POINT = point
            probe.look(camera, front)
            views = view_values(scene, material, camera, graph, front)
            want = reference(graph, values, probe.mesh_attributes(front), sample, views)
            if want is None:
                summary["set_aside"] += 1
                continue
            summary["points"] += 1
            got = probe.surface_values(scene, material)
            for name, value in want.items():
                is_vector = shader_graph.SURFACE_OUTPUTS[name] == "vector"
                rows.append({"case": f"{key} {record.submaterial_name} {point} {'front' if front else 'back'}", "output": name,
                             "got": got[name] if is_vector else got[name][:1],
                             "want": list(vec(value)) if is_vector else [value], "tolerance": TOLERANCE})
        plane.data.materials.clear()
        bpy.data.materials.remove(material)
        print(f"probe: {key} {summary}", flush=True)
    Path(result_path).write_text(json.dumps({"blender": bpy.app.version_string, "variants": variants, "rows": rows}), encoding="utf-8")


if __name__ == "__main__":
    arguments = sys.argv[sys.argv.index("--") + 1:]
    main(Path(arguments[0]), arguments[1], arguments[2:])
