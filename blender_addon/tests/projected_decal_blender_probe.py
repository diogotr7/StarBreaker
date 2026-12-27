"""Run in Blender: authored projected decals composed into a translated receiver material.

``blender -b --factory-startup --python projected_decal_blender_probe.py -- <result.json>``

A synthetic package (written here: scene.json, two decal sidecars, uniform PNG
textures with visibly synthetic values) has one interior with five projectors: two
that overlap on the top of a UV sphere (Over, and InverseOverlay / AddDetail /
Overlay), two on its side with a tilted box (Overlay, Multiply), and one without a
proved box. Receivers: the sphere and a far plane that share one material built
around ``SB To Principled Standard``, a small hand-port cube inside a box, and an
unrelated object. The probe runs ``apply_projected_decals`` and renders, in Cycles,
what goes into the To Principled inputs at points of the sphere and the plane, next
to ``projected_decal_utils.compose`` applied in scene.json order. It also checks the
projector frames, the refusals and notes, and that repeated runs add no node.
``test_projected_decal_blender.py`` runs this file.
"""

from __future__ import annotations

import json
import math
import struct
import sys
import tempfile
import zlib
from pathlib import Path

import bpy
from mathutils import Matrix, Vector

TESTS = Path(__file__).resolve().parent
sys.path[:0] = [str(TESTS.parent), str(TESTS)]

import starbreaker_addon  # noqa: E402
from starbreaker_addon.manifest import PackageBundle  # noqa: E402
from starbreaker_addon.runtime import projected_decal_utils as pdu  # noqa: E402
from starbreaker_addon.runtime.constants import (  # noqa: E402
    PROJECTOR_DECAL_LIFT, PROP_DECAL_PROJECTOR, PROP_DECAL_RECEIVER, PROP_FOG_VOLUME_ID, PROP_HOLO_VOLUME_ID, PROP_INSTANCE_GLOW_JSON, PROP_INSTANCE_GLOW_RGB, PROP_PACKAGE_ROOT, PROP_PROJECTOR_ASSUMPTIONS, PROP_PROJECTOR_ID, PROP_PROJECTOR_RECEIVER_NOTES,
    PROP_PROJECTOR_REFUSALS, PROP_PROJECTOR_REPORT, PROP_SCENE_PATH, SCENE_PROJECTED_DECALS_PROP,
)
from starbreaker_addon.runtime.importer import PackageImporter  # noqa: E402
from starbreaker_addon.runtime.importer.to_principled import ensure_to_principled_group  # noqa: E402
from starbreaker_addon.runtime.importer.utils import _scene_container_matrix_to_blender  # noqa: E402

# Synthetic values (arbitrary, not game data).
RECEIVER = {"albedo": (0.6, 0.3, 0.2), "smoothness": 0.4, "reflectance": (0.04, 0.05, 0.06)}
CONTAINER = Matrix.Translation((2.0, -1.0, 0.5)) @ Matrix.Rotation(math.radians(30), 4, "Z")
TEXELS = {"a_diff": (51, 204, 102, 200), "a_ddna": (150, 110, 230, 153), "b_diff": (230, 77, 26, 180), "b_ddna": (100, 160, 240, 60)}
SCALE, OFFSET, TOLERANCE = 0.25, 0.5, 3e-3


def rows(matrix: Matrix) -> list[list[float]]:
    return [list(column) for column in matrix.transposed()]  # scene.json stores the columns as rows


def quat_xyzw(axis: str, degrees: float) -> list[float]:
    q = Matrix.Rotation(math.radians(degrees), 4, axis).to_quaternion()
    return [q.x, q.y, q.z, q.w]


def write_png(path: Path, rgba: tuple[int, int, int, int], size: int = 4) -> None:
    def chunk(tag: bytes, data: bytes) -> bytes:
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)

    body = zlib.compress(b"".join(b"\x00" + bytes(rgba) * size for _ in range(size)))
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0))
                     + chunk(b"IDAT", body) + chunk(b"IEND", b""))


def sidecar(diff: str, ddna: str, gen_mask: str, modes: tuple[int, int, int]) -> dict:
    params = {"AlphaFalloff": 3, "AngleFadeThreshold": 0.2, "ColorBlendFactor": 0.8, "NormalBlendFactor": 0.7,
              "GlossySpecularBlendFactor": 1.4, "AlbedoBlendMode": modes[0], "NormalBlendMode": modes[1], "SpecGlossBlendMode": modes[2],
              "ObjectTypeCullMask": 0, "IndoorCull": 0}
    attributes = {"Shader": "Decal", "StringGenMask": gen_mask, "Diffuse": "0.9,0.8,0.7", "Specular": "0.3,0.2,0.1",
                  "Opacity": "0.85", "Shininess": "191"}
    return {"submaterials": [{
        "shader": "Decal",
        "authored_attributes": [{"name": k, "value": str(v)} for k, v in attributes.items()],
        "authored_public_params": [{"name": k, "value": str(v)} for k, v in params.items()],
        "public_params": {},
        "texture_slots": [{"role": "base_color", "slot": "TexSlot1", "export_path": f"Data/Textures/{diff}.png"},
                          {"role": "normal_gloss", "slot": "TexSlot2", "export_path": f"Data/Textures/{ddna}.png", "alpha_semantic": "smoothness"}],
    }]}


def projector(offset: int, position, rotation, half, material: str | None, transform=Matrix.Identity(4)) -> dict:
    return {"source_soc": "synthetic_room.soc", "source_chunk_id": 2, "source_to_container_transform": rows(transform),
            "authored": {"record_offset": offset, "position": list(position), "rotation_xyzw": rotation, "source_size": half or 1.0,
                         "material_path": f"materials/synthetic/{material}"},
            "projection_box": {"half_extent": half, "evidence": "direct"} if half else None,
            "material_sidecar": f"Data/Materials/{material}_TEX0.materials.json" if material else None,
            "refusals": ["projector_unknown_fields"]}


def write_package(root: Path) -> Path:
    for name, rgba in TEXELS.items():
        write_png(root / "Data" / "Textures" / f"{name}.png", rgba)
    for name, payload in (("a", sidecar("a_diff", "a_ddna", "%NORMAL_MAP", (0, 0, 0))),
                          ("b", sidecar("b_diff", "b_ddna", "%NORMAL_MAP", (3, 1, 1))),
                          ("c", sidecar("a_diff", "b_ddna", "%NORMAL_MAP", (1, 0, 0))),
                          ("d", sidecar("b_diff", "a_ddna", "", (2, 0, 1)))):
        path = root / "Data" / "Materials" / f"{name}_TEX0.materials.json"
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(json.dumps(payload), encoding="utf-8")
    top = (0.4, 0.3, 1.2)
    # On the sphere under the top (radius 1), 40 degrees above its equator; the box Z turns
    # 50 degrees about Y onto the normal there.
    side = (top[0] + math.cos(math.radians(40)), top[1], top[2] - 1.0 + math.sin(math.radians(40)))
    projectors = [
        projector(136, top, quat_xyzw("Z", 20), 0.5, "a"),
        projector(272, (top[0] + 0.2, top[1], top[2]), [0.0, 0.0, 0.0, 1.0], 0.45, "b", Matrix.Translation((0.1, 0.0, 0.0))),
        projector(408, side, quat_xyzw("Y", 50), 0.35, "c"),
        projector(544, side, quat_xyzw("Y", 50), 0.3, "d"),
        projector(680, top, [0.0, 0.0, 0.0, 1.0], None, "a"),
    ]
    scene = {"version": 2, "package_rule": {"package_dir": "Packages/synthetic"},
             "root_entity": {"entity_name": "synthetic"},
             "interiors": [{"name": "room", "container_transform": rows(CONTAINER), "placements": [], "lights": [], "projectors": projectors}]}
    path = root / "Packages" / "synthetic" / "scene.json"
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(scene), encoding="utf-8")
    for name in ("palettes", "liveries"):
        (path.parent / f"{name}.json").write_text(json.dumps({name: []}), encoding="utf-8")
    return path


def receiver_material(name: str):
    material = bpy.data.materials.new(name)
    material.use_nodes = True
    nodes, links = material.node_tree.nodes, material.node_tree.links
    nodes.clear()
    group = nodes.new("ShaderNodeGroup")
    group.node_tree = ensure_to_principled_group("standard")
    albedo, reflectance = nodes.new("ShaderNodeCombineXYZ"), nodes.new("ShaderNodeCombineXYZ")
    for node, value in ((albedo, RECEIVER["albedo"]), (reflectance, RECEIVER["reflectance"])):
        for index, component in enumerate(value):
            node.inputs[index].default_value = component
    links.new(albedo.outputs[0], group.inputs["Albedo"])
    links.new(reflectance.outputs[0], group.inputs["Reflectance"])
    links.new(nodes.new("ShaderNodeNewGeometry").outputs["Normal"], group.inputs["Normal"])
    group.inputs["Smoothness"].default_value = RECEIVER["smoothness"]
    output = nodes.new("ShaderNodeOutputMaterial")
    links.new(group.outputs[0], output.inputs["Surface"])
    return material


def add_mesh(kind: str, name: str, location, material, parent, **kwargs):
    getattr(bpy.ops.mesh, f"primitive_{kind}_add")(location=location, **kwargs)
    obj = bpy.context.object
    obj.name = name
    obj.data.materials.append(material)
    obj.parent = parent
    if kind == "uv_sphere":
        bpy.ops.object.shade_flat()
    return obj


def render_value(scene, material, socket_name: str, hit: Vector, normal: Vector) -> list[float]:
    camera = scene.camera
    camera.location = hit + normal * 3.0
    camera.rotation_euler = normal.to_track_quat("Z", "Y").to_euler()
    tree = material.node_tree
    nodes, links = tree.nodes, tree.links
    lighting = next(n for n in nodes if n.bl_idname == "ShaderNodeGroup" and n.node_tree.name.startswith("SB To Principled"))
    output = next(n for n in nodes if n.bl_idname == "ShaderNodeOutputMaterial")
    remap, emission = nodes.new("ShaderNodeVectorMath"), nodes.new("ShaderNodeEmission")
    remap.operation = "MULTIPLY_ADD"
    remap.inputs[1].default_value, remap.inputs[2].default_value = (SCALE,) * 3, (OFFSET,) * 3
    socket = lighting.inputs[socket_name]
    if socket.is_linked:
        links.new(socket.links[0].from_socket, remap.inputs[0])
    else:
        value = socket.default_value
        remap.inputs[0].default_value = (value,) * 3 if isinstance(value, float) else tuple(value)[:3]
    links.new(remap.outputs[0], emission.inputs["Color"])
    links.new(emission.outputs[0], output.inputs["Surface"])
    path = str(Path(bpy.app.tempdir) / "projected_probe.exr")
    scene.render.filepath = path
    bpy.ops.render.render(write_still=True)
    image = bpy.data.images.load(path, check_existing=False)
    pixel = [(c - OFFSET) / SCALE for c in image.pixels[:3]]
    bpy.data.images.remove(image)
    nodes.remove(remap)
    nodes.remove(emission)
    links.new(lighting.outputs[0], output.inputs["Surface"])
    return pixel


def chain_keys(material) -> list:
    """The projectors a decal material composes, upstream first (its chain group, WOR-1630)."""
    group = next(n for n in material.node_tree.nodes if n.get("starbreaker_projector_role") == "chain")
    socket = next(n for n in group.node_tree.nodes if n.bl_idname == "NodeGroupOutput").inputs["Albedo"]
    keys = []
    while socket.is_linked and socket.links[0].from_node.get("starbreaker_projector_role") == "compose":
        keys.append(socket.links[0].from_node["starbreaker_projector"])
        socket = socket.links[0].from_node.inputs["Albedo"]
    return keys[::-1]


def decal_objects(package_root) -> list:
    return [obj for obj in package_root.children_recursive if obj.get(PROP_DECAL_PROJECTOR)]


def node_count(material) -> int:
    return len(material.node_tree.nodes)


def main(result_path: str) -> None:
    bpy.ops.wm.read_factory_settings(use_empty=True)
    starbreaker_addon.register()
    scene = bpy.context.scene
    scene.render.engine = "CYCLES"
    scene.cycles.device, scene.cycles.samples, scene.cycles.use_denoising = "CPU", 1, False
    scene.render.resolution_x = scene.render.resolution_y = 1
    scene.render.image_settings.file_format, scene.render.image_settings.color_depth = "OPEN_EXR", "32"
    camera = bpy.data.objects.new("camera", bpy.data.cameras.new("camera"))
    camera.data.lens = 20000.0
    scene.collection.objects.link(camera)
    scene.camera = camera
    default_on = getattr(scene, SCENE_PROJECTED_DECALS_PROP)  # not set: the registered default (WOR-1100)

    directory = tempfile.TemporaryDirectory(dir=bpy.app.tempdir or None)
    scene_path = write_package(Path(directory.name))
    package = PackageBundle.load(scene_path)
    records = package.scene.interiors[0].projectors

    package_root = bpy.data.objects.new("StarBreaker synthetic", None)
    package_root[PROP_PACKAGE_ROOT] = True
    package_root[PROP_SCENE_PATH] = str(scene_path)
    scene.collection.objects.link(package_root)
    anchor = bpy.data.objects.new("interior_room_000", None)  # the Rust .blend writer's anchor name
    anchor.parent = package_root
    anchor.matrix_local = _scene_container_matrix_to_blender(rows(CONTAINER))
    scene.collection.objects.link(anchor)

    def world_frame(index: int) -> Matrix:
        return Matrix(pdu.mat_mul(tuple(map(tuple, CONTAINER)), pdu.projector_container_matrix(records[index])))

    top_centre = world_frame(0).translation
    sphere_centre = top_centre - Vector((0.0, 0.0, 1.0))
    shared = receiver_material("Receiver Translated")
    sphere = add_mesh("uv_sphere", "Sphere", sphere_centre, shared, package_root, radius=1.0, segments=64, ring_count=32)
    plane = add_mesh("plane", "Far Plane", sphere_centre + Vector((8.0, 0.0, 0.0)), shared, package_root, size=2.0)
    hand = bpy.data.materials.new("Hand Port")
    hand.use_nodes = True
    add_mesh("cube", "Hand Port Cube", top_centre - Vector((0.0, 0.0, 0.1)), hand, package_root, size=0.1)
    # A GeomLink-linked brush: its material reads the instance glow from the object (WOR-1382).
    sphere[PROP_INSTANCE_GLOW_JSON], sphere[PROP_INSTANCE_GLOW_RGB] = '{"synthetic": true}', [0.25, 0.5, 0.75]
    # Hidden receivers in the box (a damage_ copy, an "invisible" port): Blender does not hide
    # children with their parent, so a decal mesh on them would draw. Inside the sphere, out of the rays.
    hidden = []
    for flag in ("hide_render", "hide_viewport"):
        obj = add_mesh("cube", f"Hidden {flag}", top_centre - Vector((0.0, 0.0, 0.15)), shared, package_root, size=0.1)
        setattr(obj, flag, True)
        hidden.append(obj)
    # A fog volume and a hologram card in the box: no surfaces, and scene.blend has them before this pass.
    for prop in (PROP_FOG_VOLUME_ID, PROP_HOLO_VOLUME_ID):
        volume = bpy.data.materials.new(prop)
        volume.use_nodes = True
        add_mesh("cube", f"Volume {prop}", top_centre - Vector((0.0, 0.0, 0.15)), volume, package_root, size=0.1)[prop] = "synthetic"
    unrelated_material = receiver_material("Unrelated Translated")
    add_mesh("cube", "Unrelated", sphere_centre + Vector((0.0, 9.0, 0.0)), unrelated_material, package_root, size=1.0)
    bpy.context.view_layer.update()
    base_nodes, hand_nodes = node_count(shared), node_count(hand)

    importer = PackageImporter(bpy.context, package, package_root=package_root, create_template_collection=False)
    report = importer.apply_projected_decals(package_root)
    bpy.context.view_layer.update()
    checks, rows_out = [], []

    def check(name: str, ok: bool, detail: object = "") -> None:
        checks.append({"name": name, "ok": bool(ok), "detail": str(detail)})

    check("projected decals are on by default", default_on is True, default_on)
    counts = json.loads(package_root[PROP_PROJECTOR_REPORT])
    check("report counts the compatibility rule apart from proved routes",
          (counts["proved"], counts["compatibility_rule"], counts["refused"]) == (0, 4, 1), counts)
    check("report names both assumptions",
          counts["assumed"] == {pdu.INSTANCE_OPACITY_ASSUMED: 4, pdu.DRAW_ORDER_ASSUMED: 4}, counts["assumed"])

    empties = {obj.get(PROP_PROJECTOR_ID): obj for obj in package_root.children_recursive if obj.get(PROP_PROJECTOR_ID)}
    check("five projector empties", len(empties) == 5, sorted(empties))
    ordered = [next(e for e in empties.values() if json.loads(e["starbreaker_projector_source"])["record_offset"] == r.record_offset) for r in records]
    for index in range(4):
        got = ordered[index].matrix_world
        want = world_frame(index)
        error = max(abs(got[r][c] - want[r][c]) for r in range(4) for c in range(4))
        check(f"frame of projector {index} is container @ S2C @ T @ R @ S", error < 1e-5, error)
    check("null box refused", json.loads(ordered[4][PROP_PROJECTOR_REFUSALS]) == ["projector_box_unproved"], ordered[4][PROP_PROJECTOR_REFUSALS])
    check("null box shows axes only", ordered[4].empty_display_type == "PLAIN_AXES")
    for index in range(4):
        assumptions = json.loads(ordered[index][PROP_PROJECTOR_ASSUMPTIONS])
        check(f"projector {index} draw order assumed", pdu.DRAW_ORDER_ASSUMED in assumptions, assumptions)
        check(f"projector {index} instance opacity assumed", pdu.INSTANCE_OPACITY_ASSUMED in assumptions, assumptions)
    notes = json.loads(ordered[0][PROP_PROJECTOR_RECEIVER_NOTES])
    check("hand-port receiver noted", {"reason": "projector_receiver_hand_port", "material": "Hand Port"} in notes, notes)
    check("a fog volume and a hologram card are no receivers",
          not {PROP_FOG_VOLUME_ID, PROP_HOLO_VOLUME_ID} & {note.get("material") for note in notes}, notes)
    check("hand-port material unchanged", node_count(hand) == hand_nodes)
    check("unrelated material has no projector nodes", not any(n.get("starbreaker_projector") for n in unrelated_material.node_tree.nodes))
    # WOR-1630: the decal is drawn on decal meshes; the shared receiver material stays as it is.
    check("shared receiver material unchanged", node_count(shared) == base_nodes, (node_count(shared), base_nodes))
    decals = decal_objects(package_root)
    check("one decal mesh per projector on the sphere", sorted(o[PROP_DECAL_PROJECTOR] for o in decals)
          == sorted(ordered[i][PROP_PROJECTOR_ID] for i in range(4)), [(o.name, o.parent.name) for o in decals])
    check("no decal mesh on the hand-port cube, far plane or unrelated cube", all(o.parent == sphere for o in decals))
    check("no decal mesh on a hidden receiver", not any(o.parent in hidden for o in decals),
          [(o.name, o.parent.name) for o in decals if o.parent in hidden])
    for obj in decals:
        projector_key = obj[PROP_DECAL_PROJECTOR]
        empty = next(e for e in ordered if e[PROP_PROJECTOR_ID] == projector_key)
        local = empty.matrix_world.inverted() @ obj.matrix_world
        # Lifted off the receiver by its layer: at most a few lifts, in box units.
        reach = max(max(abs(c) for c in local @ v.co) for v in obj.data.vertices)
        slack = 8 * PROJECTOR_DECAL_LIFT / min(empty.matrix_world.to_scale())
        check(f"{obj.name}: cut to its box", reach <= 1.0 + slack and len(obj.data.polygons) > 0, (reach, len(obj.data.polygons)))
        check(f"{obj.name}: keeps the receiver's attributes", "UVMap" in obj.data.uv_layers, list(obj.data.attributes.keys()))
        check(f"{obj.name}: carries the receiver's instance glow", obj.get(PROP_INSTANCE_GLOW_JSON) == sphere[PROP_INSTANCE_GLOW_JSON]
              and list(obj.get(PROP_INSTANCE_GLOW_RGB, [])) == [0.25, 0.5, 0.75], obj.get(PROP_INSTANCE_GLOW_RGB))
        keys = chain_keys(obj.data.materials[0])
        check(f"{obj.name}: its material composes its projector last", keys and keys[-1] == projector_key, keys)
    # WOR-4034: the decals on one material share its nodes, as in the exporter's file.
    def receiver_groups() -> list:
        return [tree for tree in bpy.data.node_groups if tree.get(PROP_DECAL_RECEIVER)]

    groups = receiver_groups()
    check("one receiver group for the four decals", [(t.name, t[PROP_DECAL_RECEIVER], t.users) for t in groups]
          == [("SB Receiver Receiver Translated", "Receiver Translated", 4)], [(t.name, t.users) for t in groups])
    check("the receiver group is a node group of the file", groups and not groups[0].is_embedded_data)
    check("the receiver group has the nodes that make the values, and one output for each", groups
          and sorted(n.bl_idname for n in groups[0].nodes) == ["NodeGroupOutput", "ShaderNodeCombineXYZ", "ShaderNodeCombineXYZ", "ShaderNodeNewGeometry"]
          and [item.name for item in groups[0].interface.items_tree] == ["Albedo", "Normal", "Reflectance"],
          groups and ([n.bl_idname for n in groups[0].nodes], [item.name for item in groups[0].interface.items_tree]))
    for obj in decals:
        labels = sorted(n.label or n.bl_idname for n in obj.data.materials[0].node_tree.nodes)
        check(f"{obj.name}: only the lighting, the output and two groups",
              labels == ["Projected decals", "Receiver", "ShaderNodeGroup", "ShaderNodeOutputMaterial"], labels)
    composed = (len(decals), len(bpy.data.materials), len(bpy.data.meshes), len(bpy.data.node_groups))

    # The reference: compose in scene.json order with the frames of the Empties.
    materials = [pdu.decal_material(package.load_material_sidecar(r.material_sidecar).submaterials[0].raw)[0] for r in records[:4]]
    linear = lambda byte: pdu.srgb_to_linear(byte / 255.0)  # noqa: E731 (colour PNG with no mark: sRGB)

    def decal_values(index: int, frame) -> dict:
        material = materials[index]
        diff = TEXELS[Path(material.base_color).stem]
        ddna = TEXELS[Path(material.normal_gloss).stem]
        axes = [pdu.normalized(pdu.transform_vector(frame, a)) for a in ((1, 0, 0), (0, 1, 0), (0, 0, 1))]
        return pdu.decal_layer(material, (*map(linear, diff[:3]), diff[3] / 255.0), normal_texel=(ddna[0] / 255.0, ddna[1] / 255.0),
                               smoothness_texel=ddna[3] / 255.0, axes=tuple(axes))

    depsgraph = bpy.context.evaluated_depsgraph_get()
    points = {"sphere top (two boxes)": (sphere, Vector((0.12, -0.08, 1.0))), "sphere top edge": (sphere, Vector((-0.3, 0.25, 1.0))),
              "sphere side (tilted boxes)": (sphere, CONTAINER.to_3x3() @ Vector((math.cos(math.radians(40)), 0.05, math.sin(math.radians(40))))),
              "sphere outside": (sphere, Vector((-1.0, -0.4, 0.1))), "far plane": (plane, Vector((0.0, 0.0, 1.0)))}
    for label, (obj, direction) in points.items():
        direction.normalize()
        target = obj.matrix_world.translation + (direction if obj is sphere else Vector())
        origin = target + direction * 3.0
        hit, location, face_normal, face, hit_obj, _ = scene.ray_cast(depsgraph, origin, -direction)
        if hit:  # aim at the centre of the face: the pixel must not straddle two flat faces
            location = hit_obj.matrix_world @ hit_obj.data.polygons[face].center
            hit, location, face_normal, face, hit_obj, _ = scene.ray_cast(depsgraph, location + face_normal * 3.0, -face_normal)
        drawn = hit_obj if hit else None
        if hit and hit_obj.get(PROP_DECAL_PROJECTOR):  # the top decal layer over the receiver
            hit_obj = hit_obj.parent
        if not hit or hit_obj.name != obj.name:
            check(f"{label}: ray hits", False, hit_obj.name if hit_obj else None)
            continue
        value = {**RECEIVER, "normal": tuple(face_normal)}
        inside_any = False
        for index in range(4):
            frame = tuple(map(tuple, ordered[index].matrix_world))
            local = pdu.transform_point(pdu.invert_affine(frame), tuple(location))
            inside_any |= pdu.inside_box(local)
            z_axis = pdu.normalized(pdu.transform_vector(frame, (0, 0, 1)))
            value = pdu.compose(value, decal_values(index, frame), materials[index], local=local, z_axis=z_axis)
        check(f"{label}: inside a box as planned", inside_any == (label.startswith("sphere") and "outside" not in label), inside_any)
        for name, key in (("Albedo", "albedo"), ("Normal", "normal"), ("Smoothness", "smoothness"), ("Reflectance", "reflectance")):
            got = render_value(scene, drawn.data.materials[drawn.data.polygons[face].material_index] if drawn.get(PROP_DECAL_PROJECTOR)
                               else shared, name, location, face_normal)
            want = list(value[key]) if isinstance(value[key], tuple) else [value[key]] * 3
            rows_out.append({"case": label, "output": name, "got": got, "want": want, "tolerance": TOLERANCE})
        if not inside_any:
            changed = max(abs(a - b) for a, b in zip(value["albedo"], RECEIVER["albedo"]))
            check(f"{label}: reference albedo unchanged", changed < 1e-9, changed)

    def counts() -> tuple:
        return (len(decal_objects(package_root)), len(bpy.data.materials), len(bpy.data.meshes), len(bpy.data.node_groups))

    for run in range(2):
        importer.apply_projected_decals(package_root)
        check(f"repeat run {run + 1} builds the same decals and leaks nothing", counts() == composed, (counts(), composed))
    # The control shows and hides the decals and builds nothing (WOR-3918).
    drawn = lambda: {(o.hide_viewport, o.hide_render) for o in decal_objects(package_root)}  # noqa: E731
    report_on = package_root[PROP_PROJECTOR_REPORT]
    setattr(scene, SCENE_PROJECTED_DECALS_PROP, False)
    check("setting off hides every decal at once", (drawn(), counts()) == ({(True, True)}, composed), (drawn(), counts()))
    importer.apply_projected_decals(package_root)
    check("a run with the setting off builds the decals hidden", (drawn(), counts()) == ({(True, True)}, composed), (drawn(), counts()))
    check("a run with the setting off reports the same", package_root[PROP_PROJECTOR_REPORT] == report_on, package_root[PROP_PROJECTOR_REPORT])
    setattr(scene, SCENE_PROJECTED_DECALS_PROP, True)
    check("setting on shows the same decals at once", (drawn(), counts()) == ({(False, False)}, composed), (drawn(), counts()))
    check("the receiver stays as it was", node_count(shared) == base_nodes, node_count(shared))
    Path(result_path).write_text(json.dumps({"blender": bpy.app.version_string, "rows": rows_out, "checks": checks,
                                             "report": report}, default=str), encoding="utf-8")
    directory.cleanup()


if __name__ == "__main__":
    main(sys.argv[sys.argv.index("--") + 1])
