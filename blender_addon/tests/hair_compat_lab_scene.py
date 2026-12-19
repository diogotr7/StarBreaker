"""WOR-1068 lab scene: the old-Hair two-lobe compatibility graph on its witness cap.

blender -b --factory-startup --python-exit-code 1 --python blender_addon/tests/hair_compat_lab_scene.py -- \
    <blender_addon dir> <lab export root> <skin .blend from `skin export`> <out dir>

1. Package: the cap faces (material index 0 = submaterial 0, cap_m) of the
   skin's mesh go into a mesh asset; scene.json names it and the sidecar the
   example `hair_compat_lab` wrote. The add-on imports it with
   PackageImporter.import_scene (the normal translated route).
2. Lab: camera, one sun, black world, checker backdrop, Cycles; renders.
3. lab.json next to the renders.
Game-derived output: never commit anything this writes.
"""

from __future__ import annotations

import json
import math
import os
import sys
from pathlib import Path

import bmesh
import bpy
from mathutils import Vector

ARGS = sys.argv[sys.argv.index("--") + 1:]
ADDON, ROOT, SKIN, OUT = (Path(a).resolve() for a in ARGS[:4])
sys.path.insert(0, str(ADDON))

from starbreaker_addon import register  # noqa: E402
from starbreaker_addon.manifest import PackageBundle  # noqa: E402
from starbreaker_addon.runtime.constants import (  # noqa: E402
    PROP_IMPORTED_SLOT_MAP, PROP_MATERIAL_SOURCE, PROP_PACKAGE_ROOT, PROP_TRANSLATED_CLASS, PROP_TRANSLATED_VARIANT,
)
from starbreaker_addon.runtime.importer import PackageImporter  # noqa: E402
from starbreaker_addon.runtime.importer.to_principled import TO_PRINCIPLED_INPUTS, to_principled_name  # noqa: E402
from starbreaker_addon.runtime.render_rule import DEFAULT_SAMPLES, apply_render_rule, check_samples  # noqa: E402

MATERIAL_FILE = "Data/Objects/Characters/Human/heads/shared/hair/mtl_var/f_undercut_hair_01/f_undercut_hair_27.mtl"
SIDECAR = MATERIAL_FILE.removesuffix(".mtl") + ".materials.json"
SUBMATERIAL = "cap_m"
SUBMATERIAL_INDEX = 0
MESH_SOURCE = "Data/Objects/Characters/Human/heads/shared/hair/f_undercut_hair_01.skin(m)"
MESH_ASSET = "Data/Objects/Characters/Human/heads/shared/hair/f_undercut_hair_01_cap_lab.blend"
GROUP = to_principled_name("hair_lobes")
HAIR_OUTPUTS = ("hair_tangent", "hair_exponent", "hair_colour",
                "hair_tangent_secondary", "hair_exponent_secondary", "hair_colour_secondary")
EXTRA_OUTPUTS = ("albedo", "transmission", "discard")

# Lab conditions (stated, not tuned to any look).
RESOLUTION = int(os.environ.get("LAB_RESOLUTION", 1024))
SAMPLES = check_samples(os.environ.get("LAB_SAMPLES", DEFAULT_SAMPLES))  # the render rule (WOR-1986)
RENDER_RULE: dict = {}  # what apply_render_rule set, for lab.json
CAMERA = {"azimuth_deg": 45.0, "elevation_deg": 30.0, "focal_mm": 50.0, "sensor_mm": 36.0, "fit_margin": 1.15}
SUN = {"strength_w_m2": 3.0, "angle_deg": 0.526, "azimuth_offset_from_camera_deg": -30.0, "elevation_deg": 45.0,
       "colour": [1.0, 1.0, 1.0]}
SWEEP = (15.0, 45.0, 75.0)
WORLD = {"colour": [0.0, 0.0, 0.0], "strength": 0.0}
BACKDROP = {"distance_behind_target_m": 0.25, "size_m": 1.0, "checker_scale": 12.0,
            "colour_a_linear": [0.18, 0.18, 0.18], "colour_b_linear": [0.5, 0.5, 0.5], "shader": "Diffuse BSDF"}


def write_json(path: Path, value: object) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value, indent=2), encoding="utf-8")


def clear_scene() -> None:
    bpy.ops.wm.read_homefile(use_factory_startup=True, app_template="")
    for obj in list(bpy.data.objects):
        bpy.data.objects.remove(obj, do_unlink=True)


# -- 1. package ---------------------------------------------------------------------------------

def build_package() -> Path:
    clear_scene()
    with bpy.data.libraries.load(str(SKIN)) as (src, dst):
        dst.objects = [name for name in src.objects if not name.endswith("_armature")]
    obj = dst.objects[0]
    bpy.context.scene.collection.objects.link(obj)
    obj.parent = None
    obj.modifiers.clear()
    mesh = obj.data
    bm = bmesh.new()
    bm.from_mesh(mesh)
    bmesh.ops.delete(bm, geom=[f for f in bm.faces if f.material_index != SUBMATERIAL_INDEX], context="FACES")
    bm.to_mesh(mesh)
    bm.free()
    # Faces left all have index 0; drop the later slots only (clear() would drop material_index).
    while len(mesh.materials) > 1:
        mesh.materials.pop(index=len(mesh.materials) - 1)
    mesh[PROP_IMPORTED_SLOT_MAP] = json.dumps([SUBMATERIAL_INDEX])
    asset = ROOT / MESH_ASSET
    asset.parent.mkdir(parents=True, exist_ok=True)
    bpy.data.libraries.write(str(asset), {obj})
    instance = {"entity_name": "f_undercut_hair_01_cap_lab", "mesh_asset": MESH_ASSET, "material_sidecar": SIDECAR}
    scene = ROOT / "Packages/hair_compat_lab/scene.json"
    write_json(scene, {"package_rule": {"package_dir": "Packages/hair_compat_lab"}, "root_entity": instance, "children": []})
    write_json(scene.with_name("palettes.json"), {"palettes": []})
    write_json(scene.with_name("liveries.json"), {"liveries": []})
    return scene


def import_package(scene_path: Path):
    clear_scene()
    register()
    importer = PackageImporter(bpy.context, PackageBundle.load(scene_path))
    root = importer.import_scene()
    report = importer._translated_state()["report"]
    meshes = [o for o in [root, *root.children_recursive] if o.type == "MESH"]
    mats = {s.material for o in meshes for s in o.material_slots if s.material}
    assert len(mats) == 1, [m.name for m in mats]
    material = mats.pop()
    return root, meshes, material, report


# -- 2. lab -------------------------------------------------------------------------------------

def direction(azimuth_deg: float, elevation_deg: float) -> Vector:
    a, e = math.radians(azimuth_deg), math.radians(elevation_deg)
    return Vector((math.cos(e) * math.cos(a), math.cos(e) * math.sin(a), math.sin(e)))


def world_bounds(meshes) -> tuple[Vector, float]:
    points = [o.matrix_world @ v.co for o in meshes for v in o.data.vertices]
    lo = Vector([min(p[i] for p in points) for i in range(3)])
    hi = Vector([max(p[i] for p in points) for i in range(3)])
    return (lo + hi) / 2, (hi - lo).length / 2, lo, hi


def setup_lab(meshes) -> dict:
    scene = bpy.context.scene
    target, radius, lo, hi = world_bounds(meshes)
    view = direction(CAMERA["azimuth_deg"], CAMERA["elevation_deg"])
    fov = 2 * math.atan(CAMERA["sensor_mm"] / (2 * CAMERA["focal_mm"]))
    distance = radius * CAMERA["fit_margin"] / math.sin(fov / 2)
    camera = bpy.data.objects.new("lab camera", bpy.data.cameras.new("lab camera"))
    camera.data.lens, camera.data.sensor_width, camera.data.sensor_fit = CAMERA["focal_mm"], CAMERA["sensor_mm"], "HORIZONTAL"
    camera.location = target + view * distance
    camera.rotation_euler = (-view).to_track_quat("-Z", "Y").to_euler()
    scene.collection.objects.link(camera)
    scene.camera = camera

    sun = bpy.data.objects.new("lab sun", bpy.data.lights.new("lab sun", "SUN"))
    sun.data.energy, sun.data.angle, sun.data.color = SUN["strength_w_m2"], math.radians(SUN["angle_deg"]), SUN["colour"]
    scene.collection.objects.link(sun)

    world = bpy.data.worlds.new("lab world")
    world.use_nodes = True
    background = world.node_tree.nodes["Background"]
    background.inputs["Color"].default_value = (*WORLD["colour"], 1.0)
    background.inputs["Strength"].default_value = WORLD["strength"]
    scene.world = world

    bpy.ops.mesh.primitive_plane_add(size=BACKDROP["size_m"])
    backdrop = bpy.context.object
    backdrop.name = "lab backdrop"
    backdrop.location = target - view * BACKDROP["distance_behind_target_m"]
    backdrop.rotation_euler = view.to_track_quat("Z", "Y").to_euler()
    material = bpy.data.materials.new("lab backdrop checker")
    material.use_nodes = True
    nodes, links = material.node_tree.nodes, material.node_tree.links
    nodes.clear()
    checker = nodes.new("ShaderNodeTexChecker")
    checker.inputs["Scale"].default_value = BACKDROP["checker_scale"]
    checker.inputs["Color1"].default_value = (*BACKDROP["colour_a_linear"], 1.0)
    checker.inputs["Color2"].default_value = (*BACKDROP["colour_b_linear"], 1.0)
    diffuse = nodes.new("ShaderNodeBsdfDiffuse")
    out = nodes.new("ShaderNodeOutputMaterial")
    links.new(checker.outputs["Color"], diffuse.inputs["Color"])
    links.new(diffuse.outputs[0], out.inputs["Surface"])
    backdrop.data.materials.append(material)

    scene.render.engine = "CYCLES"
    scene.cycles.device = "CPU"
    RENDER_RULE.update(apply_render_rule(scene.cycles, SAMPLES, bpy.context.preferences.addons["cycles"].preferences))
    scene.cycles.use_adaptive_sampling = False
    scene.cycles.seed = 0
    scene.cycles.transparent_max_bounces = 64
    scene.render.resolution_x = scene.render.resolution_y = RESOLUTION
    scene.render.resolution_percentage = 100
    scene.render.film_transparent = False
    scene.view_settings.view_transform = "Standard"
    scene.view_settings.look = "None"
    scene.view_settings.exposure = 0.0
    scene.view_settings.gamma = 1.0
    scene.render.image_settings.file_format = "PNG"
    scene.render.image_settings.color_mode = "RGBA"
    scene.render.image_settings.color_depth = "8"
    return {"camera": camera, "sun": sun, "backdrop": backdrop, "target": target, "radius": radius, "view": view,
            "distance": distance, "bounds": (lo, hi)}


def aim_sun(sun, elevation_deg: float) -> Vector:
    toward = direction(CAMERA["azimuth_deg"] + SUN["azimuth_offset_from_camera_deg"], elevation_deg)
    # A sun shines along its local -Z: point -Z away from the light's side.
    sun.rotation_euler = (-toward).to_track_quat("-Z", "Y").to_euler()
    return toward


def assign(meshes, original, material) -> None:
    for obj in meshes:
        for slot in obj.material_slots:
            if slot.material in (original, material) or slot.material is None:
                slot.material = material


def lighting_node(material):
    return next(n for n in material.node_tree.nodes
                if n.bl_idname == "ShaderNodeGroup" and n.node_tree and n.node_tree.name.startswith(GROUP))


def variant(original, name: str, rewire) -> bpy.types.Material:
    """A copy of the material with a copy of the lighting group, changed by ``rewire(tree)``."""
    copy = original.copy()
    copy.name = f"lab {name}"
    node = lighting_node(copy)
    node.node_tree = node.node_tree.copy()
    node.node_tree.name = f"{GROUP} lab {name}"
    rewire(node.node_tree)
    return copy


def parts(tree) -> dict:
    nodes = tree.nodes
    lobes = {n.label: n for n in nodes if n.bl_idname == "ShaderNodeBsdfHair"}
    return {
        "diffuse": next(n for n in nodes if n.bl_idname == "ShaderNodeBsdfDiffuse"),
        "primary": lobes["Hair Lobe"],
        "secondary": lobes["Hair Lobe Secondary"],
        "behind": next(n for n in nodes if n.bl_idname == "ShaderNodeBsdfTransparent" and n.inputs["Color"].is_linked),
        "kept": next(n for n in nodes if n.bl_idname == "ShaderNodeMixShader"),
    }


def only(closure: str):
    """Keep one closure plus the transmission (behind) and the discard mix."""
    def rewire(tree):
        p = parts(tree)
        add = tree.nodes.new("ShaderNodeAddShader")
        tree.links.new(p[closure].outputs[0], add.inputs[0])
        tree.links.new(p["behind"].outputs[0], add.inputs[1])
        tree.links.new(add.outputs[0], p["kept"].inputs[1])
    return rewire


def opacity(tree):
    """Emission = 1 - transmission (per channel); discarded pixels stay transparent (black world)."""
    p = parts(tree)
    transmission = p["behind"].inputs["Color"].links[0].from_socket
    invert = tree.nodes.new("ShaderNodeInvert")
    invert.inputs["Fac"].default_value = 1.0
    tree.links.new(transmission, invert.inputs["Color"])
    emission = tree.nodes.new("ShaderNodeEmission")
    emission.inputs["Strength"].default_value = 1.0
    tree.links.new(invert.outputs[0], emission.inputs["Color"])
    tree.links.new(emission.outputs[0], p["kept"].inputs[1])


def render(path: Path) -> None:
    bpy.context.scene.render.filepath = str(path)
    bpy.ops.render.render(write_still=True)
    print(f"lab: wrote {path}", flush=True)


def evaluate_outputs(original, meshes, lab) -> dict:
    """The hair outputs at one pixel, through Cycles AOVs (one sample, tiny pixel filter)."""
    import numpy
    import OpenImageIO as oiio
    scene, layer = bpy.context.scene, bpy.context.view_layer
    names = HAIR_OUTPUTS + EXTRA_OUTPUTS + ("covered",)
    for name in names:
        aov = layer.aovs.add()
        aov.name = name
        aov.type = "VALUE" if name in ("hair_exponent", "hair_exponent_secondary", "discard", "covered") else "COLOR"
    copy = original.copy()
    copy.name = "lab outputs"
    tree = copy.node_tree
    lighting = lighting_node(copy)
    constants = {}
    for name in names:
        node = tree.nodes.new("ShaderNodeOutputAOV")
        node.aov_name = name
        socket = node.inputs["Value"] if name in ("hair_exponent", "hair_exponent_secondary", "discard", "covered") else node.inputs["Color"]
        if name == "covered":
            socket.default_value = 1.0
            continue
        source = lighting.inputs[TO_PRINCIPLED_INPUTS[name]]
        if source.is_linked:
            tree.links.new(source.links[0].from_socket, socket)
        else:
            value = source.default_value
            constants[name] = list(value) if hasattr(value, "__len__") else value
            socket.default_value = value if not hasattr(value, "__len__") or len(value) == 4 else (*value, 1.0)
    assign(meshes, original, copy)
    lab["backdrop"].hide_render = True
    # A 1-sample data pass: the render rule's exception, denoise would change the values.
    saved = (scene.cycles.samples, scene.cycles.filter_width, scene.render.image_settings.file_format)
    scene.cycles.samples, scene.cycles.filter_width, scene.cycles.use_denoising = 1, 0.01, False
    scene.render.image_settings.media_type = "MULTI_LAYER_IMAGE"
    scene.render.image_settings.color_depth = "32"
    exr = OUT / "scratch_outputs.exr"
    render(exr)
    scene.cycles.samples, scene.cycles.filter_width, scene.cycles.use_denoising = *saved[:2], True
    scene.render.image_settings.media_type = "IMAGE"
    scene.render.image_settings.file_format = saved[2]
    scene.render.image_settings.color_depth = "8"
    lab["backdrop"].hide_render = False
    assign(meshes, copy, original)

    passes = {}
    first = oiio.ImageBuf(str(exr))
    for index in range(first.nsubimages):
        buf = oiio.ImageBuf(str(exr), index, 0)
        spec = buf.spec()
        name = spec.get_string_attribute("name").split(".", 1)[-1]
        keep = [i for i, c in enumerate(spec.channelnames) if not c.endswith(".A")]
        passes[name] = numpy.asarray(buf.get_pixels(oiio.FLOAT)).reshape(spec.height, spec.width, spec.nchannels)[:, :, keep]

    def plane(name: str) -> numpy.ndarray:
        return passes[name]

    covered = plane("covered")[:, :, 0] > 0.5
    kept = covered & (plane("discard")[:, :, 0] < 0.5) & (plane("transmission")[:, :, 0] < 0.5)
    rows, cols = numpy.nonzero(kept)
    centre = (spec.height / 2, spec.width / 2)
    pick = int(numpy.argmin((rows - centre[0]) ** 2 + (cols - centre[1]) ** 2))
    row, col = int(rows[pick]), int(cols[pick])
    values = {name: [float(x) for x in plane(name)[row, col]] for name in HAIR_OUTPUTS + EXTRA_OUTPUTS}
    # Diagnostic image: the primary tangent as colour (t * 0.5 + 0.5), black where not covered.
    for name in ("hair_tangent", "hair_tangent_secondary"):
        rgb = numpy.where(covered[:, :, None], plane(name) * 0.5 + 0.5, 0.0).clip(0, 1)
        out = oiio.ImageBuf(oiio.ImageSpec(spec.width, spec.height, 3, oiio.UINT8))
        out.set_pixels(oiio.ROI(), numpy.ascontiguousarray((rgb * 255 + 0.5).astype(numpy.uint8)))
        out.write(str(OUT / f"{name}.png"))
    exr.unlink()
    return {"pixel_xy_from_top_left": [col, row], "values": values, "unlinked_constants": constants,
            "method": "Cycles AOV outputs of the sockets that feed the lighting group, 1 sample, filter width 0.01 px, "
                      "the covered, kept (not discarded), transmission < 0.5 pixel nearest the image centre"}


def main() -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    scene_path = build_package()
    root, meshes, material, report = import_package(scene_path)
    built = {
        "material": material.name,
        "source": material.get(PROP_MATERIAL_SOURCE),
        "translated_class": material.get(PROP_TRANSLATED_CLASS),
        "variant_key": material.get(PROP_TRANSLATED_VARIANT),
        "lighting_group": lighting_node(material).node_tree.name if material.get(PROP_MATERIAL_SOURCE) == "translated" else None,
        "lighting_node_label": lighting_node(material).label if material.get(PROP_MATERIAL_SOURCE) == "translated" else None,
        "import_report": report,
    }
    print("lab: built", json.dumps(built), flush=True)
    assert built["source"] == "translated" and built["lighting_group"] == GROUP, built
    lab = setup_lab(meshes)
    images = []

    def shot(name: str, material_variant, elevation: float, description: str, backdrop: bool = True) -> None:
        assign(meshes, material, material_variant)
        lab["backdrop"].hide_render = not backdrop
        toward = aim_sun(lab["sun"], elevation)
        render(OUT / f"{name}.png")
        images.append({"file": f"{name}.png", "sun_elevation_deg": elevation, "sun_toward_light": list(toward),
                       "backdrop": backdrop, "what": description})
        assign(meshes, material_variant, material)
        lab["backdrop"].hide_render = False

    shot("full", material, SUN["elevation_deg"], "the material as built by the importer")
    shot("lobe_primary", variant(material, "primary", only("primary")), SUN["elevation_deg"],
         "primary Hair BSDF lobe + transmission (Transparent) only; diffuse, secondary lobe, emission removed")
    shot("lobe_secondary", variant(material, "secondary", only("secondary")), SUN["elevation_deg"],
         "secondary Hair BSDF lobe + transmission (Transparent) only")
    shot("diffuse", variant(material, "diffuse", only("diffuse")), SUN["elevation_deg"],
         "Diffuse BSDF (albedo) + transmission (Transparent) only")
    shot("opacity", variant(material, "opacity", opacity), SUN["elevation_deg"],
         "emission = 1 - transmission (white = opaque); discarded pixels transparent onto the black world; no backdrop",
         backdrop=False)
    for elevation in SWEEP:
        shot(f"sweep_{int(elevation)}", material, elevation, "the material as built, sun elevation sweep")
    outputs = evaluate_outputs(material, meshes, lab)
    aim_sun(lab["sun"], SUN["elevation_deg"])
    images += [{"file": f"{n}.png", "what": f"diagnostic: {n} AOV as colour (t * 0.5 + 0.5, world space), black off the cap; "
                "1 sample, no backdrop/lighting"} for n in ("hair_tangent", "hair_tangent_secondary")]

    graph = json.loads((ROOT / f"Data/ShaderGraphs/{built['variant_key']}.json").read_text(encoding="utf-8"))
    sidecar = json.loads((ROOT / SIDECAR).read_text(encoding="utf-8"))
    record = sidecar["submaterials"][SUBMATERIAL_INDEX]
    scene = bpy.context.scene
    lo, hi = lab["bounds"]
    write_json(OUT / "lab.json", {
        "ticket": "WOR-1068",
        "material_file": MATERIAL_FILE,
        "submaterial": SUBMATERIAL,
        "mesh": MESH_SOURCE,
        "mesh_note": "only the cap_m faces (material index 0) of LOD0, armature removed, rest pose",
        "graph": {"variant_key": graph["variant_key"], "family": graph["family"], "contract_version": graph["contract_version"],
                  "lighting_type": graph["outputs"]["lighting_type"]},
        "record_values": record["shader_graph"]["values"],
        "record_textures": record["shader_graph"]["textures"],
        "import": {"path": "package: PackageImporter.import_scene (translated route)", **built},
        "hair_outputs_at_one_pixel": outputs,
        "lab": {
            "world": {**WORLD, "note": "the game's probes/sky are replaced by this Blender world"},
            "sun": {**SUN, "sweep_elevations_deg": list(SWEEP),
                    "direction_note": "azimuth/elevation of the direction TOWARD the light, world Z up, azimuth from +X toward +Y"},
            "camera": {**CAMERA, "location": list(lab["camera"].location), "target": list(lab["target"]),
                       "distance_m": lab["distance"], "projection": "perspective"},
            "backdrop": {**BACKDROP, "orientation": "facing the camera, behind the target along the view axis",
                         "hidden_in": ["opacity.png", "hair_tangent*.png"]},
            "cap_bounds_world_m": {"min": list(lo), "max": list(hi)},
        },
        "render": {"engine": "CYCLES", "device": "CPU", **RENDER_RULE, "adaptive_sampling": False,
                   "seed": 0, "resolution": [RESOLUTION, RESOLUTION], "pixel_filter": "Blackman-Harris 1.5 px",
                   "max_bounces": scene.cycles.max_bounces, "transparent_max_bounces": scene.cycles.transparent_max_bounces,
                   "view_transform": "Standard", "look": "None", "exposure": 0.0, "gamma": 1.0, "file": "PNG RGBA 8 bit"},
        "blender": bpy.app.version_string,
        "images": images,
        "game_reference": "none: no DataCore item or .chf uses this hair, so there is no game image and no "
                          "game-vs-Blender comparison is possible",
    })
    bpy.ops.wm.save_as_mainfile(filepath=str(OUT.parent / "hair_compat_lab.blend"))


main()
