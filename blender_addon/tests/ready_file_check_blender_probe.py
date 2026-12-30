"""Write the small scenes of ``test_ready_file_check_blender.py``: ``base.blend``, a second
save of it, and one copy with a single fault for each case (run in headless Blender).

    blender -b --factory-startup --python-exit-code 1 --python <this file> -- <folder>
"""

import json
import sys
from pathlib import Path

import bmesh
import bpy

FOLDER = Path(sys.argv[sys.argv.index("--") + 1])


def image(name: str):
    block = bpy.data.images.new(name, 4, 2)
    block.filepath_raw = str(FOLDER / f"{name}.png")
    block.file_format = "PNG"
    block.save()
    bpy.data.images.remove(block)
    return bpy.data.images.load(str(FOLDER / f"{name}.png"))


def group():
    tree = bpy.data.node_groups.new("Tint", "ShaderNodeTree")
    tree.interface.new_socket("Colour", in_out="INPUT", socket_type="NodeSocketColor")
    tree.interface.new_socket("Strength", in_out="INPUT", socket_type="NodeSocketFloat")
    tree.interface.new_socket("Shader", in_out="OUTPUT", socket_type="NodeSocketShader")
    source, target = tree.nodes.new("NodeGroupInput"), tree.nodes.new("NodeGroupOutput")
    shader = tree.nodes.new("ShaderNodeEmission")
    tree.links.new(source.outputs["Colour"], shader.inputs["Color"])
    tree.links.new(source.outputs["Strength"], shader.inputs["Strength"])
    tree.links.new(shader.outputs[0], target.inputs[0])
    return tree


def material(name: str, tint, picture):
    block = bpy.data.materials.new(name)
    block.use_nodes = True
    nodes, links = block.node_tree.nodes, block.node_tree.links
    nodes.clear()
    texture = nodes.new("ShaderNodeTexImage")
    texture.name, texture.image = "Texture", picture
    call = nodes.new("ShaderNodeGroup")
    call.name, call.node_tree = "Tint", tint
    call.inputs["Strength"].default_value = 0.5
    output = nodes.new("ShaderNodeOutputMaterial")
    links.new(texture.outputs["Color"], call.inputs["Colour"])
    links.new(call.outputs[0], output.inputs["Surface"])
    return block


def add_modifiers(obj) -> None:
    """One plain modifier, and one node group with an input (they save their values apart)."""
    obj.modifiers.new("Offset", "DISPLACE").strength = 0.0
    tree = bpy.data.node_groups.new("Zones", "GeometryNodeTree")
    tree.interface.new_socket("Geometry", in_out="INPUT", socket_type="NodeSocketGeometry")
    tree.interface.new_socket("Amount", in_out="INPUT", socket_type="NodeSocketFloat")
    tree.interface.new_socket("Geometry", in_out="OUTPUT", socket_type="NodeSocketGeometry")
    source, target = tree.nodes.new("NodeGroupInput"), tree.nodes.new("NodeGroupOutput")
    tree.links.new(source.outputs["Geometry"], target.inputs[0])
    obj.modifiers.new("Zones", "NODES").node_group = tree


def set_node_input():
    modifier = bpy.data.objects["hull"].modifiers["Zones"]
    amount = next(i.identifier for i in modifier.node_group.interface.items_tree if i.name == "Amount")
    if hasattr(modifier, "properties"):  # Blender 5.3
        getattr(modifier.properties.inputs, amount).value = 0.25
    else:
        modifier[amount] = 0.25


def add_palettes(scopes) -> None:
    """Two palettes as the add-on makes them: a random scope each, in the names of their nodes."""
    hull = bpy.data.objects["hull"]
    hull["starbreaker_palette_scope_map"] = json.dumps(scopes)
    for block, scope in zip(("Paint", "Metal"), scopes.values()):
        node = bpy.data.materials[block].node_tree.nodes.new("ShaderNodeRGB")
        node.name = f"STARBREAKER_PALETTE_{scope.upper()}"


def wrong_palette():
    scopes = json.loads(bpy.data.objects["hull"]["starbreaker_palette_scope_map"])
    node = next(n for n in bpy.data.materials["Metal"].node_tree.nodes if n.bl_idname == "ShaderNodeRGB")
    node.name = f"STARBREAKER_PALETTE_{scopes['outside'].upper()}"


def add_fade_driver(lamp) -> None:
    """A driven value as in ``lamp_camera_fade.py``: the scene camera against the lamp."""
    node = bpy.data.materials["Metal"].node_tree.nodes.new("ShaderNodeValue")
    node.name = "Distance"
    driver = node.outputs[0].driver_add("default_value").driver
    camera, own = driver.variables.new(), driver.variables.new()
    camera.name, camera.type = "camera", "CONTEXT_PROP"
    target = camera.targets[0]
    target.context_property, target.data_path = "ACTIVE_SCENE", "camera.matrix_world[3][0]"
    target.use_fallback_value, target.fallback_value = True, 0.0
    own.name, own.type = "own", "TRANSFORMS"
    own.targets[0].id, own.targets[0].transform_space = lamp, "WORLD_SPACE"
    driver.expression = "camera - own"


def fade_target(variable: str):
    return bpy.data.materials["Metal"].node_tree.animation_data.drivers[0].driver.variables[variable].targets[0]


def set_target(variable: str, name: str, value):
    return lambda: setattr(fade_target(variable), name, value)


def bend_driver_curve():
    curve = bpy.data.materials["Metal"].node_tree.animation_data.drivers[0]
    curve.modifiers.new("GENERATOR").coefficients = (0.0, 2.0)


def drive_from_itself():
    """A driver that reads its own material: the reader must not follow it round."""
    block = bpy.data.materials["Metal"]
    driver = block.node_tree.nodes["Tint"].inputs["Strength"].driver_add("default_value").driver
    target = driver.variables.new().targets[0]
    target.id_type, target.id, target.data_path = "MATERIAL", block, "pass_index"


def move_collection():
    scene, room = bpy.context.scene.collection, bpy.data.collections["SB Area room"]
    scene.children.unlink(room)
    bpy.data.collections["Ship"].children.link(room)


def exclude_collection():
    bpy.context.view_layer.layer_collection.children["SB Area room"].exclude = True


def add_vertex_groups(hull, names) -> None:
    """A weight on some vertices, as the decal offset has it; the order of ``names`` numbers the groups."""
    weights = {"Lift": 0.5, "Edge": 1.0}
    for name in names:
        hull.vertex_groups.new(name=name).add([0, 1, 2], weights[name], "REPLACE")


def lose_weights():
    hull = bpy.data.objects["hull"]
    hull.vertex_groups["Lift"].remove(range(len(hull.data.vertices)))


def build(faces=((0, 1, 2, 3), (1, 4, 5, 2)), groups=("Lift", "Edge")) -> None:
    bpy.ops.wm.read_factory_settings(use_empty=True)
    tint = group()
    paint, metal = (material(name, tint, image(name.lower())) for name in ("Paint", "Metal"))
    mesh = bpy.data.meshes.new("hull")
    mesh.from_pydata([(0, 0, 0), (1, 0, 0), (1, 1, 0), (0, 1, 0), (2, 0, 0), (2, 1, 0)], [], faces)
    uv = mesh.uv_layers.new(name="UVMap")
    for loop in mesh.loops:
        uv.data[loop.index].uv = mesh.vertices[loop.vertex_index].co.xy
    mesh.materials.append(None)
    mesh.materials.append(None)
    for face in mesh.polygons:
        face.material_index = int(4 in face.vertices)
    hull = bpy.data.objects.new("hull", mesh)
    hull["starbreaker_material_sidecar"] = "hull.materials.json"
    lamp = bpy.data.objects.new("lamp", bpy.data.lights.new("lamp", "POINT"))
    room = bpy.data.collections.new("SB Area room")
    room.objects.link(hull)
    lamp.light_linking.receiver_collection = room
    for collection in (room, bpy.data.collections.new("Ship")):
        bpy.context.scene.collection.children.link(collection)
    hull.display_type = "WIRE"
    bpy.context.scene["starbreaker_game_match"] = 0.0
    for obj in (hull, lamp):
        bpy.context.scene.collection.objects.link(obj)
    for slot, block in zip(hull.material_slots, (paint, metal)):
        slot.link, slot.material = "OBJECT", block
    add_vertex_groups(hull, groups)
    add_modifiers(hull)
    add_fade_driver(lamp)
    add_package_passes(hull, lamp)
    add_paints(hull, paint, metal)


def add_package_passes(hull, lamp) -> None:
    """The marks that the add-on leaves for a room, a skybox and a projected decal."""
    lamp["starbreaker_area_light_room"] = "0/room-guid"
    world = bpy.data.worlds.new("Skybox")
    world["starbreaker_skybox_environment"] = "Data/sky.world.exr"
    bpy.context.scene.world = world
    decal = bpy.data.objects.new("decal", bpy.data.meshes.new("decal"))
    decal["starbreaker_decal_projector"] = "0.projector"
    decal.parent = hull
    bpy.context.scene.collection.objects.link(decal)


def glow_material(colour):
    """A glow whose colour is two groups deep, as a copy of a hull material has it."""
    inner = bpy.data.node_groups.new("Glow Colour", "ShaderNodeTree")
    outer = bpy.data.node_groups.new("Glow Host", "ShaderNodeTree")
    for tree in (inner, outer):
        tree.interface.new_socket("Shader", in_out="OUTPUT", socket_type="NodeSocketShader")
    shader = inner.nodes.new("ShaderNodeEmission")
    shader.inputs["Color"].default_value = colour
    call = outer.nodes.new("ShaderNodeGroup")
    call.node_tree = inner
    for tree, node in ((inner, shader), (outer, call)):
        tree.links.new(node.outputs[0], tree.nodes.new("NodeGroupOutput").inputs[0])
    block = bpy.data.materials.new("Glow")
    block.use_nodes = True
    block.node_tree.nodes.clear()
    use = block.node_tree.nodes.new("ShaderNodeGroup")
    use.node_tree = outer
    block.node_tree.links.new(use.outputs[0], block.node_tree.nodes.new("ShaderNodeOutputMaterial").inputs[0])
    return block


def add_paints(hull, paint, metal) -> None:
    """A paint table, and a helper with a copied glow material (WOR-3618)."""
    text = bpy.data.texts.new("SB Paint Materials")
    text["0"], text["1"] = paint, metal
    hull["starbreaker_paint_registry"] = text
    hull["starbreaker_paint_slots_0"], hull["starbreaker_paint_slots_1"] = [0, 1], [1, 1]
    mesh = bpy.data.meshes.new("glow")
    mesh.materials.append(glow_material((0.1, 0.8, 0.1, 1.0)))
    bpy.context.scene.collection.objects.link(bpy.data.objects.new("glow", mesh))


def keep_old_glow_copy():
    """The helper still has the glow of the paint before: only a value two groups deep differs."""
    new = bpy.data.meshes["glow"].materials[0]
    trees = [new.node_tree.nodes["Group"].node_tree]
    trees.append(trees[0].nodes["Group"].node_tree)
    bpy.data.meshes["glow"].materials[0] = glow_material((0.2, 0.4, 0.6, 1.0))
    bpy.data.materials.remove(new)
    for tree in trees:
        bpy.data.node_groups.remove(tree)


def lose_room():  # the mark of a lamp outside every room
    bpy.data.objects["lamp"]["starbreaker_area_light_room"] = "outside"


def swap_slots():
    first, second = bpy.data.objects["hull"].material_slots
    first.material, second.material = second.material, first.material


def cut_output():
    tree = bpy.data.materials["Metal"].node_tree
    tree.links.remove(next(link for link in tree.links if link.to_node.bl_idname == "ShaderNodeOutputMaterial"))


def wrong_socket():
    tree = bpy.data.node_groups["Tint"]
    source = next(n for n in tree.nodes if n.bl_idname == "NodeGroupInput")
    shader = next(n for n in tree.nodes if n.bl_idname == "ShaderNodeEmission")
    tree.links.new(source.outputs["Strength"], shader.inputs["Color"])


def lose_image():
    bpy.data.images["metal.png"].filepath = str(FOLDER / "gone" / "metal.png")


def set_image(name, value):
    if name == "colour_space":
        bpy.data.images["metal.png"].colorspace_settings.name = value
    else:
        bpy.data.images["metal.png"].alpha_mode = value


def empty_slot():
    bpy.data.materials["Metal"].node_tree.nodes.clear()


def hide_from_rays():
    bpy.data.objects["hull"].visible_diffuse = False


def unlink_receiver():
    room = bpy.data.collections["SB Area room"]
    room.objects.unlink(bpy.data.objects["hull"])


def leftover():
    bpy.data.materials.new("Old paint").use_fake_user = True


def drive():
    bpy.data.objects["hull"].driver_add("hide_render").driver.expression = "0"


def renumber_edges():
    mesh = bpy.data.meshes["hull"]
    before = [tuple(edge.vertices) for edge in mesh.edges]
    shape = bmesh.new()
    shape.from_mesh(mesh)
    shape.edges.sort(key=lambda edge: -edge.index)
    shape.to_mesh(mesh)
    shape.free()
    assert before != [tuple(edge.vertices) for edge in mesh.edges]


def flip_faces():
    bpy.data.meshes["hull"].flip_normals()


def swap_faces():  # as many faces per slot as before
    for face in bpy.data.meshes["hull"].polygons:
        face.material_index = 1 - face.material_index


def move_uv():
    bpy.data.meshes["hull"].uv_layers[0].data[2].uv = (0.5, 0.5)


def edit(path, value):
    def run():
        exec(f"{path} = value", {"D": bpy.data, "value": value})  # noqa: S102 - fixed strings below
    return run


FAULTS = {
    "swapped_slot": swap_slots,
    "cut_output": cut_output,
    "missing_image": lose_image,
    "face_slot": edit("D.meshes['hull'].polygons[1].material_index", 0),
    "swapped_faces": swap_faces,
    "group_value": edit("D.materials['Metal'].node_tree.nodes['Tint'].inputs['Strength'].default_value", 0.6),
    "group_link": wrong_socket,
    "colour_space": lambda: set_image("colour_space", "Non-Color"),
    "alpha_mode": lambda: set_image("alpha_mode", "CHANNEL_PACKED"),
    "slot_link": edit("D.objects['hull'].material_slots[0].link", "DATA"),
    "unbuilt_slot": empty_slot,
    "ray_visibility": hide_from_rays,
    "lamp_shadow": edit("D.lights['lamp'].use_shadow", False),
    "lamp_receivers": unlink_receiver,
    "game_match": edit("D.scenes[0]['starbreaker_game_match']", 1.0),
    "bounce_depth": edit("D.scenes[0].cycles.transparent_max_bounces", 99),
    "driver": drive,
    "driver_space": set_target("own", "transform_space", "LOCAL_SPACE"),
    "driver_fallback": set_target("camera", "use_fallback_value", False),
    "driver_fallback_value": set_target("camera", "fallback_value", 1.0),
    "driver_context": set_target("camera", "context_property", "ACTIVE_VIEW_LAYER"),
    "driver_curve": bend_driver_curve,
    "driver_loop": drive_from_itself,
    "display_type": edit("D.objects['hull'].display_type", "TEXTURED"),
    "hidden_object": lambda: bpy.data.objects["hull"].hide_set(True),
    "hidden_render": edit("D.collections['SB Area room'].hide_render", True),
    "hidden_viewport": edit("D.collections['SB Area room'].hide_viewport", True),
    "excluded": exclude_collection,
    "moved_collection": move_collection,
    "render_engine": edit("D.scenes[0].render.engine", "CYCLES"),
    "frame_rate": edit("D.scenes[0].render.fps", 30),
    "frame_rate_base": edit("D.scenes[0].render.fps_base", 1.001),
    "denoising_passes": edit("D.scenes[0].view_layers[0].cycles.denoising_store_passes", True),
    "no_room": lose_room,
    "no_skybox": edit("D.scenes[0].world", None),
    "no_projected_decal": lambda: bpy.data.objects.remove(bpy.data.objects["decal"]),
    "exposure": edit("D.scenes[0].view_settings.exposure", 1.0),
    "leftover": leftover,
    "flipped_face": flip_faces,
    "moved_uv": move_uv,
    "lost_weights": lose_weights,
    "changed_weight": lambda: bpy.data.objects["hull"].vertex_groups["Edge"].add([1], 0.25, "REPLACE"),
    "renamed_group": edit("D.objects['hull'].vertex_groups['Lift'].name", "Other"),
    "wrong_palette": wrong_palette,
    "modifier_setting": edit("D.objects['hull'].modifiers['Offset'].strength", 0.1),
    "modifier_input": set_node_input,
    "old_glow_copy": keep_old_glow_copy,
    "paint_hides": edit("D.objects['glow'].hide_render", True),
    "lamp_blockers": lambda: setattr(
        bpy.data.objects["lamp"].light_linking, "blocker_collection", bpy.data.collections["SB Area room"]),
    "paint_registry": lambda: bpy.data.objects["hull"]["starbreaker_paint_registry"].__setitem__(
        "1", bpy.data.materials["Paint"]),
    "paint_row": edit("D.objects['hull']['starbreaker_paint_slots_1']", [1, 0]),
    "object_name": edit("D.objects['hull'].name", "hull.001"),
}


def save(name: str) -> None:
    bpy.ops.wm.save_as_mainfile(filepath=str(FOLDER / f"{name}.blend"), copy=True)


for save_name, fault in {"base": None, "again": None, **FAULTS}.items():
    # Another run can number the same faces, edges and vertex groups differently, and start a face at another corner.
    build(((4, 5, 2, 1), (2, 3, 0, 1)), ("Edge", "Lift")) if save_name == "again" else build()
    first, second = "cd" if save_name == "again" else "ab"
    add_palettes({"outside": first * 32, "inside": second * 32})
    if save_name == "again":  # what differs between two runs of the add-on
        renumber_edges()
        bpy.data.materials["Paint"].name = "Paint#0a1b2c3d"
        bpy.data.node_groups["Tint"].name = "Tint.001"
        bpy.data.objects["hull"]["starbreaker_palette_scope"] = "f" * 32
        bpy.data.materials["Metal"].node_tree.nodes["Texture"].location = (50.0, 50.0)
    elif fault is None:
        bpy.data.objects["hull"]["starbreaker_palette_scope"] = "0" * 32
    else:
        bpy.data.objects["hull"]["starbreaker_palette_scope"] = "0" * 32
        fault()
    save(save_name)
(FOLDER / "faults.txt").write_text("\n".join(FAULTS), encoding="utf-8")
