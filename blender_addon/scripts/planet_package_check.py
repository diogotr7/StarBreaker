"""Check a planet package or a star package in Blender with no add-on, and render it.

Move or copy the export root first: the package must find its images from its new place.

    blender -b --factory-startup --python-exit-code 1 <root>/Packages/<body>/scene.blend \
        --python blender_addon/scripts/planet_package_check.py -- <picture.png>

It fails when an image is missing, when the scene is not as ``scene.json`` says, or when Cycles
shows another colour than the rule of the game, which is worked out here a second time from
the images and ``scene.json`` for each pixel of the disc. The colour of a planet is that of its ground
with the air and the clouds hidden (of water without the part that depends on the view), the colour of a star is its light.
It fails too when the shell of the air has another size, or when the shell or an empty of the water does not
turn with the sun, when the display of the game is not on for a planet, when the check box of the collection of the clouds does not take them away, and when EEVEE would draw the air over them.
"""

from __future__ import annotations

import json
import sys
import tempfile
from pathlib import Path

import bpy
import numpy as np
from mathutils import Quaternion

SAMPLES = 64
#: The picture of the colour check, in percent of the picture of the package.
CHECK_PERCENT = 40
#: A colour channel is linear, 0 to 1. A graphics card filters images with steps of 1/256 texel.
LARGEST_DIFFERENCE = 0.02
#: The faces of the sphere are flat, so a shaded point is a little off the sphere. In pixels of the check picture.
LARGEST_SHIFT = 0.1
#: Pixels with a flatter view of the ground than this cosine are not compared.
FLATTEST_VIEW = 0.25


def _pixels(image: bpy.types.Image) -> np.ndarray:
    """RGB with the first row at the top."""
    width, height = image.size
    values = np.empty(width * height * 4, np.float32)
    image.pixels.foreach_get(values)
    return values.reshape(height, width, 4)[::-1, :, :3].astype(np.float64)


def _sample(texels: np.ndarray, u: np.ndarray, v: np.ndarray, wrap: bool) -> np.ndarray:
    """Linear filtering between the texel centres, ``v`` from the top."""
    height, width, _ = texels.shape

    def axis(place: np.ndarray, size: int) -> tuple[np.ndarray, np.ndarray, np.ndarray]:
        place = place * size - 0.5
        low = np.floor(place).astype(int)
        index = (lambda i: i % size) if wrap else (lambda i: np.clip(i, 0, size - 1))
        return index(low), index(low + 1), (place - low)[:, None]

    left, right, across = axis(u, width)
    top, bottom, down = axis(v, height)
    upper = texels[top, left] * (1 - across) + texels[top, right] * across
    lower = texels[bottom, left] * (1 - across) + texels[bottom, right] * across
    return upper * (1 - down) + lower * down


def _file(root: Path, path: str) -> np.ndarray:
    image = bpy.data.images.load(str(root / path))
    image.colorspace_settings.name = "Non-Color"
    return _pixels(image)


def _directions(planet: dict, width: int, height: int) -> tuple[np.ndarray, np.ndarray]:
    """For each pixel: is it on the disc, and there the direction from the centre in body axes."""
    camera = planet["camera"]
    position = np.array(camera["position"])
    forward = np.array(camera["target"]) - position
    forward /= np.linalg.norm(forward)
    right = np.cross(forward, camera["up"])
    right /= np.linalg.norm(right)
    up = np.cross(right, forward)
    scale = camera["sensor_width_mm"] / camera["lens_mm"] / width
    x, y = np.meshgrid((np.arange(width) + 0.5 - width / 2) * scale, (height / 2 - np.arange(height) - 0.5) * scale)
    rays = forward + x[..., None] * right + y[..., None] * up
    rays /= np.linalg.norm(rays, axis=2, keepdims=True)
    along = rays @ position
    below = along**2 - position @ position + planet["radius"] ** 2
    hit = below > 0
    points = position + rays[hit] * (-along[hit] - np.sqrt(below[hit]))[:, None]
    turn = np.array(Quaternion(planet["rotation"]).to_matrix())  # body axes to system axes
    return hit, points @ turn / planet["radius"]


def _check_display(scene: bpy.types.Scene, planet: dict) -> None:
    """A planet is shown through the display of the game, a star through the view transform of a new file."""
    tree = scene.compositing_node_group
    found = (scene.render.use_compositing, scene.view_settings.view_transform, tree.name if tree else None)
    wanted = (True, "Standard", "Display") if "display" in planet else (False, "AgX", None)
    assert found == wanted, f"compositing, view transform and compositor tree are {found}, not {wanted}"
    print(f"CHECK display: compositing {found[0]}, view transform {found[1]}, compositor tree {found[2]}")


def _check_air(planet: dict) -> None:
    """The shell has the size of the air, and its +Z stays at the sun when the lamp turns."""
    shell, sun = bpy.data.objects[f"{planet['id']} Air"], bpy.data.objects["Sun"]
    radius = max(shell.dimensions) / 2 * planet["blender_meters_per_unit"]
    assert abs(radius / planet["air"]["top_radius"] - 1) < 1e-5, f"the air has the radius {radius}"
    axes = [bpy.data.objects[f"{planet['id']} Sun {axis}"] for axis in "XYZ"] if "water" in planet["surface"].get("sea", {}) else []
    if "clouds" in planet:
        axes += [bpy.data.objects[f"{planet['id']} Clouds Sun {axis}"] for axis in "XYZ"]
    for item in (shell, *axes):
        turns = item.constraints["Copy Rotation"]
        assert (turns.target, turns.mix_mode, turns.influence) == (sun, "REPLACE", 1.0), f"the constraint of {item.name}"
    kept = tuple(sun.rotation_euler)
    for turn in (0.0, 1.0):
        sun.rotation_euler.x = kept[0] + turn
        bpy.context.view_layer.update()
        toward = sun.matrix_world.to_3x3().col[2].normalized()
        for item in (shell, *axes):
            up = item.matrix_world.to_3x3().col[2].normalized()
            assert (up - toward).length < 1e-5, f"{item.name} has its sun at {up}, the lamp is at {toward}"
    sun.rotation_euler = kept
    bpy.context.view_layer.update()


def _check_clouds(planet: dict) -> bpy.types.LayerCollection:
    """The shell is around the air, and a turn around its Z moves it over the body. Gives the collection of the clouds."""
    name = f"{planet['id']} Clouds"
    shell, body, air = (bpy.data.objects[item] for item in (name, planet["id"], f"{planet['id']} Air"))
    assert shell.parent == body and not shell.constraints, "the clouds do not belong to the body"
    corners = [vertex.co.length for vertex in shell.data.vertices]
    faces = [polygon.center.dot(polygon.normal) for polygon in shell.data.polygons]
    outer = planet["air"]["top_radius"] / planet["blender_meters_per_unit"]
    assert min(corners) > min(faces) > outer, f"the shell of the clouds is at {min(faces)}, the air at {outer}"
    order = [item.name for item in bpy.context.view_layer.objects]
    assert order.index(air.name) < order.index(name), "EEVEE draws the air over the clouds"
    shell.rotation_euler.z = 1.0
    bpy.context.view_layer.update()
    turn = (body.matrix_world.inverted() @ shell.matrix_world).to_euler()
    assert np.allclose(turn, (0, 0, 1), atol=1e-5), f"the clouds turned by {turn}"
    shell.rotation_euler.z = 0.0
    collection = bpy.context.view_layer.layer_collection.children[name]
    collection.exclude = True
    bpy.context.view_layer.update()
    shown = [item.name for item in bpy.context.view_layer.objects]
    assert not any(item.startswith(name) for item in shown) and air.name in shown, f"without the clouds there are {shown}"
    return collection


def _ground(root: Path, planet: dict, up: np.ndarray) -> np.ndarray:
    surface = planet["surface"]
    u = 0.5 + np.arctan2(-up[:, 1], -up[:, 0]) / (2 * np.pi)
    v = 0.5 - np.arcsin(np.clip(up[:, 2], -1, 1)) / np.pi
    if "cloud_map" in surface:
        clouds = _sample(_file(root, surface["cloud_map"]["image"]), u, v, wrap=True)
        return _sample(_file(root, surface["tint_gradient"]["image"]), clouds[:, 1], np.zeros(len(up)), wrap=False)
    climate = _sample(_file(root, surface["climate_map"]["image"]), u, v, wrap=True)
    ground = sum(_sample(_file(root, path), climate[:, 0], climate[:, 1], wrap=False) for path in surface["near_colors"]) / 2
    if "sea" not in surface:
        return ground
    sea = surface["sea"]
    heights = _file(root, sea["height_map"]["image"])
    # The game reads the first texel at 0, not at its centre.
    height = _sample(heights, u + 0.5 / heights.shape[1], v + 0.5 / heights.shape[0], wrap=True)[:, :1]
    if "water" in sea:
        water = sea["water"]
        share = np.clip((sea["level"] - height) * sea["height_map"]["scale"] / water["full_depth"], 0, 1)
        return np.where(height < sea["level"], np.array(water["shore_albedo"]) * (1 - share) + np.array(water["albedo"]) * share, ground)
    snow = _sample(_file(root, sea["snow_share"]["image"]), u, v, wrap=True)[:, :1]
    ice = np.array(sea["ice"]["albedo"]) * (1 - snow) + np.array(sea["ice"]["albedo_under_snow"]) * snow
    return np.where(height < sea["level"], ice * (1 - snow) + np.array(sea["snow"]["albedo"]) * snow, ground)


def _star_light(root: Path, star: dict, up: np.ndarray) -> np.ndarray:
    """The light of the disc, as a part of its largest channel."""
    surface = star["surface"]
    light = np.array(surface["light"])
    if surface["image"]:
        u = 0.5 + np.arctan2(up[:, 1], up[:, 0]) / np.pi
        v = 0.5 - np.arcsin(np.clip(up[:, 2], -1, 1)) / np.pi
        place = np.stack([u, v, np.ones(len(up))], axis=1) @ np.array(surface["image"]["matrix"])
        light = light * _sample(_file(root, surface["image"]["image"]), place[:, 0], place[:, 1], wrap=True)
    return np.broadcast_to(light / max(surface["light"]), up.shape)


def _render(scene: bpy.types.Scene, path: Path) -> np.ndarray:
    scene.render.filepath = str(path)
    bpy.ops.render.render(write_still=True)
    image = bpy.data.images.load(str(path))
    image.colorspace_settings.name = "Non-Color"
    return _pixels(image)


def _check_colors(scene: bpy.types.Scene, root: Path, planet: dict, folder: Path) -> None:
    """Show the shaded point, then the albedo of a planet or the light of a star, and compare each pixel of the disc."""
    is_star = "light" in planet["surface"]
    rule = _star_light if is_star else _ground
    tree = bpy.data.objects[planet["id"]].data.materials[0].node_tree
    output = next(node for node in tree.nodes if node.type == "OUTPUT_MATERIAL")
    surface = output.inputs["Surface"].links[0].from_socket
    emission = tree.nodes.new("ShaderNodeEmission")
    coordinates = tree.nodes.new("ShaderNodeTexCoord")
    # From -radius .. radius to 0 .. 1: light is not negative.
    place = tree.nodes.new("ShaderNodeVectorMath")
    place.operation = "MULTIPLY_ADD"
    place.inputs[1].default_value = [scene.unit_settings.scale_length / planet["radius"] / 2] * 3
    place.inputs[2].default_value = [0.5] * 3
    added = [emission, coordinates, place]
    tree.links.new(coordinates.outputs["Object"], place.inputs[0])
    tree.links.new(emission.outputs[0], output.inputs["Surface"])
    cycles, render = scene.cycles, scene.render
    kept = (cycles.samples, cycles.use_denoising, cycles.pixel_filter_type, cycles.filter_width, render.resolution_percentage, render.use_compositing)
    cycles.samples, cycles.use_denoising, cycles.pixel_filter_type, cycles.filter_width = 1, False, "GAUSSIAN", 0.01
    # The numbers as Cycles has them, not as the display shows them.
    render.use_compositing = False
    render.resolution_percentage = CHECK_PERCENT
    render.image_settings.file_format, render.image_settings.color_depth = "OPEN_EXR", "32"
    tree.links.new(place.outputs[0], emission.inputs["Color"])
    point = _render(scene, folder / "point.exr") * 2 - 1
    if is_star:
        tree.links.new(surface, output.inputs["Surface"])
    else:
        albedo = next(node for node in tree.nodes if node.label == "Sunlit Albedo").inputs[0].links[0].from_socket
        tree.links.new(albedo, emission.inputs["Color"])
        labels = {node.label: node for node in tree.nodes}
        if "Water Colour" in labels:
            water, mix = tree.nodes.new("ShaderNodeEmission"), tree.nodes.new("ShaderNodeMixShader")
            tree.links.new(labels["Water Colour"].outputs[0], water.inputs["Color"])
            tree.links.new(labels["Is Sea"].outputs[0], mix.inputs[0])
            tree.links.new(emission.outputs[0], mix.inputs[1])
            tree.links.new(water.outputs[0], mix.inputs[2])
            tree.links.new(mix.outputs[0], output.inputs["Surface"])
            added += [water, mix]
    shown = _render(scene, folder / "ground.exr")
    if is_star:
        shown = shown / max(planet["surface"]["light"])

    # The outline is a polygon, so the pixels at the edge can miss the body.
    height, width, _ = shown.shape
    hit, up = _directions(planet, width, height)
    eye = np.array(planet["camera"]["position"]) @ np.array(Quaternion(planet["rotation"]).to_matrix())
    seen = up @ eye / np.linalg.norm(eye) > FLATTEST_VIEW
    up, point, shown = up[seen], point[hit][seen], shown[hit][seen]
    away = np.linalg.norm(eye) / planet["radius"] - 1
    pixel = away * planet["camera"]["sensor_width_mm"] / planet["camera"]["lens_mm"] / width
    # As the camera sees it: without the part along the view.
    view = eye / planet["radius"] - up
    view /= np.linalg.norm(view, axis=1, keepdims=True)
    shift = point - up
    shape = np.linalg.norm(shift - (shift * view).sum(axis=1, keepdims=True) * view, axis=1).max() / pixel
    print(f"CHECK shape: {len(up)} pixels, a point is at most {shape:.3f} pixels from its place on the sphere, "
          f"and {1 - np.linalg.norm(point, axis=1).min():.6f} radii under it")
    assert shape < LARGEST_SHIFT, "the body, its rotation or the camera is not as scene.json says"
    for name, direction in (("the point that Cycles shades", point / np.linalg.norm(point, axis=1)[:, None]), ("the ideal sphere", up)):
        difference = np.abs(shown - rule(root, planet, direction)).max(axis=1)
        print(f"CHECK colour at {name}: mean difference {difference.mean():.6f}, 99.9 % below {np.quantile(difference, 0.999):.5f}, largest {difference.max():.5f}")
        if direction is not up:
            assert np.quantile(difference, 0.999) < LARGEST_DIFFERENCE, "Cycles shows another colour than the rule of the game"
    tree.links.new(surface, output.inputs["Surface"])
    for node in added:
        tree.nodes.remove(node)
    cycles.samples, cycles.use_denoising, cycles.pixel_filter_type, cycles.filter_width, render.resolution_percentage, render.use_compositing = kept


def main(picture: Path) -> None:
    package = Path(bpy.data.filepath).parent
    root = package.parents[1]
    manifest = json.loads((package / "scene.json").read_text())
    planet = manifest[manifest["assembly_kind"]]
    scene = bpy.context.scene
    assert not any("starbreaker" in name for name in bpy.context.preferences.addons.keys()), "the add-on is on"
    for image in bpy.data.images:
        if image.source == "FILE":
            path = Path(bpy.path.abspath(image.filepath)).resolve()
            assert path.is_file() and path.is_relative_to(root), f"{image.name}: {path}"
    body = bpy.data.objects[planet["id"]]
    assert scene.unit_settings.scale_length == planet["blender_meters_per_unit"], "units"
    radius = max(body.dimensions) / 2 * scene.unit_settings.scale_length
    assert abs(radius / planet["radius"] - 1) < 1e-5, f"the body has the radius {radius}"
    assert scene.camera and scene.camera.data.clip_end > scene.camera.location.length > scene.camera.data.clip_start, "camera"
    lamps = [item for item in scene.objects if item.type == "LIGHT"]
    assert len(lamps) == ("sun" in planet), "a planet has one lamp, a star has none"
    for sun in lamps:
        toward = sun.matrix_world.to_3x3().col[2]
        assert np.allclose(toward, planet["sun"]["direction"], atol=1e-5), f"the sun is at {toward}"
        assert abs(sun.data.energy / planet["sun"]["lamp_strength"] - 1) < 1e-6 and sun.data.type == "SUN", "sun"
    print(f"CHECK scene: {len(bpy.data.images)} images, camera {scene.camera.name}, world {scene.world.name}, engine {scene.render.engine}")

    _check_display(scene, planet)

    devices = bpy.context.preferences.addons["cycles"].preferences
    devices.compute_device_type = "OPTIX"
    devices.refresh_devices()
    for device in devices.devices:
        device.use = device.type == "OPTIX"
    scene.cycles.device = "GPU"
    shell = bpy.data.objects.get(f"{planet['id']} Air")
    assert (shell is not None) == ("air" in planet), "a planet has air, a star has none"
    if shell:
        _check_air(planet)
        shell.hide_render = True
    clouds = _check_clouds(planet) if "clouds" in planet else None
    with tempfile.TemporaryDirectory() as folder:
        _check_colors(scene, root, planet, Path(folder))
    if shell:
        shell.hide_render = False
    if clouds:
        clouds.exclude = False
    scene.cycles.samples, scene.cycles.use_denoising = SAMPLES, True
    scene.cycles.denoiser, scene.cycles.denoising_use_gpu = "OPENIMAGEDENOISE", True
    scene.render.image_settings.file_format, scene.render.image_settings.color_depth = "PNG", "8"
    scene.render.filepath = str(picture)
    bpy.ops.render.render(write_still=True)
    print(f"CHECK picture: {picture}")


main(Path(sys.argv[sys.argv.index("--") + 1]).resolve())
