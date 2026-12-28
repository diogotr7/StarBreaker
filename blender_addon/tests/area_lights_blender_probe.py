"""Validate lamp containment and receiver lifetimes in Blender and Cycles."""

import copy
import json
import sys
from pathlib import Path
from types import SimpleNamespace

import bpy
from mathutils import Matrix, Vector

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from starbreaker_addon.manifest import InteriorPlacementRecord, SceneManifest
from starbreaker_addon.runtime.constants import (
    LIGHTING_MODE_GAME_MATCH, LIGHTING_MODE_ITEMS, LIGHTING_MODE_REALISTIC, PROP_AREA_EMPTY_RECEIVER,
    PROP_AREA_RECEIVERS, PROP_ENV_PROBE_ID, PROP_ENV_PROBE_SOURCE, PROP_SOURCE_NODE_NAME, SCENE_AXIS_CONVERSION,
    SCENE_LIGHTING_MODE_DEFAULT, SCENE_LIGHTING_MODE_PROP,
)
from starbreaker_addon.runtime.container_scope import writer_anchor_name
from starbreaker_addon.runtime.importer.area_lights import AreaLightsMixin, remove_area_lights


def anchor_name(index, interior="Interior"):
    return writer_anchor_name(SimpleNamespace(name=interior, parent_entity_name=None), index)


def main(directory, scenario):
    bpy.ops.object.select_all(action="SELECT")
    bpy.ops.object.delete(use_global=False)
    scene = bpy.context.scene
    # The add-on is not registered here: the lighting mode setting is (WOR-1897). Area linking is Game match.
    setattr(bpy.types.Scene, SCENE_LIGHTING_MODE_PROP,
            bpy.props.EnumProperty(items=LIGHTING_MODE_ITEMS, default=SCENE_LIGHTING_MODE_DEFAULT))
    setattr(scene, SCENE_LIGHTING_MODE_PROP, LIGHTING_MODE_GAME_MATCH)
    scene.render.engine = "CYCLES"
    scene.cycles.device = "CPU"
    scene.cycles.samples = 16
    scene.cycles.use_adaptive_sampling = False
    scene.cycles.use_denoising = False  # measured pixel values, not a picture: the render rule's data exception
    scene.cycles.max_bounces = 0
    scene.render.resolution_x = scene.render.resolution_y = 16
    scene.render.resolution_percentage = 100
    scene.render.image_settings.file_format = "OPEN_EXR"
    scene.world.use_nodes = True
    scene.world.node_tree.nodes["Background"].inputs["Strength"].default_value = 0

    def new_object(name, data=None, parent=None):
        obj = bpy.data.objects.new(name, data)
        scene.collection.objects.link(obj)
        obj.parent = parent
        return obj

    root = new_object("Package")
    anchor = new_object(anchor_name(0), parent=root)
    anchor.matrix_basis = SCENE_AXIS_CONVERSION.inverted()
    bpy.ops.mesh.primitive_plane_add(size=4)
    plane = bpy.context.object
    plane.parent = root
    lamp_data = bpy.data.lights.new("Lamp", "POINT")
    lamp_data.energy = 100  # Synthetic light intensity.
    lamp = new_object("Lamp", lamp_data, anchor)
    lamp.location = SCENE_AXIS_CONVERSION @ Vector((0, 0, 2))
    camera_data = bpy.data.cameras.new("Camera")
    camera_data.type = "ORTHO"
    camera_data.ortho_scale = 2
    camera = new_object("Camera", camera_data)
    camera.location.z = 7
    scene.camera = camera

    manifest = SceneManifest.from_value({
        "interiors": [{
            "name": "Interior",
            "lights": [{"name": lamp.name, "shadow_casting": False, "affects_this_area_only": True}],
            "room_volumes": [{
                "kind": "box",
                "room": "synthetic-room-guid",
                "room_name": "Synthetic",
                "transform": [list(row) for row in Matrix.Identity(4)],
                "box_min": [-1, -1, 1],
                "box_max": [1, 1, 3],
            }],
        }],
    })

    importer = AreaLightsMixin()
    importer.context = bpy.context
    importer.package_root = root
    importer.package = SimpleNamespace(scene=manifest)

    def render(name):
        path = directory / f"{name}.exr"
        scene.render.filepath = str(path)
        bpy.ops.render.render(write_still=True)
        image = bpy.data.images.load(str(path))
        value = image.pixels[4 * (8 * 16 + 8)]
        bpy.data.images.remove(image)
        return value

    if scenario == "buried":
        setattr(scene, SCENE_LIGHTING_MODE_PROP, LIGHTING_MODE_REALISTIC)
        asset = "Data/synthetic-brush.blend"
        brush = new_object("Brush Placement", parent=anchor)
        brush["starbreaker_mesh_asset"] = asset
        brush.location = (3, 0, 0)
        bpy.ops.mesh.primitive_plane_add(size=1)
        brush_mesh = bpy.context.object
        brush_mesh.parent = brush
        manifest.interiors[0].placements.append(InteriorPlacementRecord.from_value({
            "brush_key": "synthetic#1", "mesh_asset": asset,
            "transform": [list(row) for row in Matrix.Translation((3, 0, 0)).transposed()],
        }))
        record = manifest.interiors[0].lights[0].raw
        record["geom_link_brush_key"] = "synthetic#1"
        record["source_container_index"] = 0
        record["affects_this_area_only"] = False
        bpy.ops.mesh.primitive_plane_add(size=4, location=(0, 0, 1.99))
        panel = bpy.context.object
        panel.parent = root
        panel.visible_camera = False
        lamp_data.shadow_soft_size = 0
        assert render("buried_before") < 1e-5
        importer.apply_area_lights()
        assert lamp_data.use_shadow
        blockers = lamp.light_linking.blocker_collection
        assert blockers is not None
        assert set(blockers.objects) == {panel, brush_mesh}
        assert all(entry.light_linking.link_state == "EXCLUDE" for entry in blockers.collection_objects)
        assert render("buried_after") > 0.1

        # WOR-4174: a decal mesh throws no shadow. In front of the panel, or at the same place, it hides the panel
        # from no ray. The mesh behind the panel is no blocker: the panel throws a shadow and stops the rays.
        bpy.ops.mesh.primitive_plane_add(size=4, location=(0, 0, 1.985))
        behind = bpy.context.object
        behind.visible_camera = False
        bpy.ops.mesh.primitive_plane_add(size=4)
        decal = bpy.context.object
        decal.visible_camera = decal.visible_shadow = False
        # The ray and its length are in the space of the panel.
        panel.rotation_euler.z, panel.scale = 0.5, (3, 3, 0.25)
        for height in (1.995, 1.99):
            decal.location.z = height
            importer.apply_area_lights()
            assert set(lamp.light_linking.blocker_collection.objects) == {panel, brush_mesh}, height
        bpy.data.objects.remove(behind)
        importer.apply_area_lights()
        assert render("behind_decal") > 0.1

        panel.location.z = 1
        del record["geom_link_brush_key"]
        importer.apply_area_lights()
        assert lamp.light_linking.blocker_collection is None
        assert render("distant_blocker") < 1e-5
        panel.location.z = 1.99
        record["shadow_casting"] = True
        importer.apply_area_lights()
        assert lamp.light_linking.blocker_collection is None
        assert render("authored_shadow") < 1e-5

        record["shadow_casting"] = False
        importer.apply_area_lights()
        generated = lamp.light_linking.blocker_collection.name
        setattr(scene, SCENE_LIGHTING_MODE_PROP, LIGHTING_MODE_GAME_MATCH)
        importer.apply_area_lights()
        assert lamp.light_linking.blocker_collection is None
        assert generated not in bpy.data.collections
        assert not lamp_data.use_shadow
        return

    baseline = render("baseline")
    assert baseline > 0.1, baseline
    volume = manifest.interiors[0].raw["room_volumes"][0]
    if scenario == "missing":
        plane.parent = None
        manifest.interiors[0].raw["room_volumes"].clear()
        importer.apply_area_lights()
        assert lamp.data.use_shadow, "Area lamp lost its shadow with no containment data"
        assert render("missing") < 1e-5, "Area lamp lit geometry outside its package"

        volume["box_min"][0], volume["box_max"][0] = 9, 11
        volume["box_min"][2] = -1
        second_anchor = new_object(anchor_name(1, "Other interior"), parent=root)
        second_anchor.matrix_basis = anchor.matrix_basis
        known_room_mesh = new_object("Known room mesh", plane.data, root)
        known_room_mesh.location.x = 10
        importer.package.scene = SceneManifest.from_value({"interiors": [
            manifest.interiors[0].raw, {"name": "Other interior", "room_volumes": [volume]},
        ]})
        report = importer.apply_area_lights()
        assert report["lamps_per_room"] == {"unresolved": 1}, report
        assert report["receivers_per_room"] == {"unresolved": 0}, report

        # A root-entity lamp can sit under a volume-less interior anchor.
        # Its record and the other placed volume establish that it is outside.
        importer.package.scene = SceneManifest.from_value({
            "root_entity": {"lights": manifest.interiors[0].raw["lights"]},
            "interiors": [{"name": "Interior"}, {"name": "Other interior", "room_volumes": [volume]}],
        })
        plane.parent = root
        report = importer.apply_area_lights()
        assert report["lamps_per_room"] == {"outside": 1}, report
        assert not lamp.data.use_shadow
        assert abs(render("outside") - baseline) < 1e-5
        return

    if scenario == "placements":
        volume["box_min"][2] = -1
        first_interior = manifest.interiors[0].raw
        second_segment = copy.deepcopy(volume)
        second_segment["box_min"][0], second_segment["box_max"][0] = 2, 4
        first_interior["room_volumes"].append(second_segment)
        second_interior = copy.deepcopy(first_interior)
        importer.package.scene = SceneManifest.from_value({"interiors": [first_interior, second_interior]})
        second_anchor = new_object(anchor_name(1), parent=root)
        second_anchor.matrix_basis = Matrix.Translation((30, 0, 0)) @ anchor.matrix_basis
        second_lamp = new_object("Lamp", lamp_data.copy(), second_anchor)
        second_lamp.location = lamp.location
        second_lamp[PROP_SOURCE_NODE_NAME] = lamp.name
        second_plane = new_object("Second room mesh", plane.data, second_anchor)
        second_plane.matrix_basis = SCENE_AXIS_CONVERSION
        segment_plane = new_object("Other segment mesh", plane.data, anchor)
        segment_plane.matrix_basis = SCENE_AXIS_CONVERSION @ Matrix.Translation((3, 0, 0))
        report = importer.apply_area_lights()
        assert report["rooms"] == 2, report
        assert set(lamp.light_linking.receiver_collection.objects) == {plane, segment_plane}
        assert set(second_lamp.light_linking.receiver_collection.objects) == {second_plane}
        return

    if scenario == "limit":
        # Other packages' receiver sets, one far plane each: 62 + the default set leave room for
        # one more set; 63 leave none (Cycles: at most 64 sets and 64 receiver collections).
        def add_foreign_sets(count):
            for index in range(count):
                far = new_object(f"Foreign mesh {index}", plane.data)
                far.location.x = 100 + 10 * index
                collection = bpy.data.collections.new(f"Foreign set {index}")
                collection.objects.link(far)
                foreign = new_object(f"Foreign lamp {index}", bpy.data.lights.new("Foreign", "POINT"))
                foreign.location = far.location + Vector((0, 0, 2))
                foreign.light_linking.receiver_collection = collection

        # The test harness fails the run on Cycles' "Maximum number of light linking" line.
        add_foreign_sets(62)
        volume["box_min"][2] = -1  # the room holds the plane: its receivers make a 64th set
        report = importer.apply_area_lights()
        assert lamp.light_linking.receiver_collection is not None, report
        assert report["lamps_over_link_limit"] == 0, report
        assert abs(render("at_limit") - baseline) < 1e-5
        add_foreign_sets(1)
        report = importer.apply_area_lights()
        assert lamp.light_linking.receiver_collection is None, "A 65th set would unlink some lamp"
        assert report["lamps_over_link_limit"] == 1, report
        assert report["rooms_over_link_limit"] == ["0/synthetic-room-guid"], report
        assert lamp.data.use_shadow, "An unlinked area lamp must keep its shadow"
        render("over_limit")
        # The Empty of an empty room is a set member too, although it is not in the scene.
        volume["box_min"][2] = 1
        report = importer.apply_area_lights()
        assert report["lamps_over_link_limit"] == 1, report
        render("empty_over_limit")
        return

    if scenario == "mode":
        # Realistic (WOR-1897): no receiver set, every lamp casts a shadow and lights the plane outside
        # its room; Game match links the lamp to its empty room again and takes the shadow back off.
        for mode in (LIGHTING_MODE_GAME_MATCH, LIGHTING_MODE_REALISTIC, LIGHTING_MODE_GAME_MATCH):
            setattr(scene, SCENE_LIGHTING_MODE_PROP, mode)
            report = importer.apply_area_lights()
            assert report["lighting_mode"] == mode, report
            linked = lamp.light_linking.receiver_collection
            owned = [c for c in bpy.data.collections if c.get(PROP_AREA_RECEIVERS) is not None]
            value = render(f"mode_{mode}")
            if mode == LIGHTING_MODE_REALISTIC:
                assert linked is None and not owned, (linked, owned)
                assert lamp.data.use_shadow, "Realistic: every lamp casts a shadow"
                assert abs(value - baseline) < 1e-5, (value, baseline)
            else:
                assert linked is not None and len(owned) == 1, (linked, owned)
                assert not lamp.data.use_shadow, "Game match: shadow from shadow_casting"
                assert value < 1e-5, f"Game match: the empty room leaked {value:.5f}"
        return

    if scenario == "probe_box":
        # WOR-1956: an affects_this_area_only probe lights only its own area's pixels (the engine's
        # clip-volume weight); a probe that affects everything lights every surface in reach.
        lamp_data.energy = 0
        scene.cycles.max_bounces = 1
        scene.cycles.samples = 256
        bpy.ops.mesh.primitive_cube_add(size=1.6)  # inside the room
        box = bpy.context.object
        box.parent = anchor
        box.location = SCENE_AXIS_CONVERSION @ Vector((0, 0, 2))
        emission = bpy.data.materials.new("Synthetic probe fill")
        emission.use_nodes = True
        nodes = emission.node_tree.nodes
        nodes.clear()
        emit = nodes.new("ShaderNodeEmission")
        emit.inputs["Strength"].default_value = 5  # synthetic
        emission.node_tree.links.new(emit.outputs[0], nodes.new("ShaderNodeOutputMaterial").inputs[0])
        emission.cycles.emission_sampling = "NONE"
        box.data.materials.append(emission)
        box.visible_camera = box.visible_shadow = False
        box[PROP_ENV_PROBE_ID] = "0:synthetic-probe"
        lit = render("probe_unlinked")
        assert lit > 0.1, lit
        for area_only, room_holds_plane, expect_lit in ((True, False, False), (False, False, True), (True, True, True)):
            box[PROP_ENV_PROBE_SOURCE] = json.dumps({"affects_this_area_only": area_only})
            volume["box_min"][2] = -1 if room_holds_plane else 1
            report = importer.apply_area_lights()
            linked = box.light_linking.receiver_collection
            value = render(f"probe_{area_only}_{room_holds_plane}")
            assert (linked is not None) == area_only, (area_only, linked)
            assert report["probes_linked"] == int(area_only), report
            if expect_lit:
                assert abs(value - lit) < 1e-5, (area_only, room_holds_plane, value, lit)
            else:
                assert value < 1e-5, f"An area-only probe lit a surface outside its room: {value:.5f}"
        remove_area_lights(root)
        assert box.light_linking.receiver_collection is None
        return

    if scenario == "remove":
        for _ in range(2):
            importer.apply_area_lights()
            collection = lamp.light_linking.receiver_collection
            marker = collection.get(PROP_AREA_EMPTY_RECEIVER)
            assert marker is not None
            collection_name, marker_name = collection.name, marker.name
            remove_area_lights(root)
            assert lamp.light_linking.receiver_collection is None
            assert collection_name not in bpy.data.collections, "The removal left a receiver collection"
            assert marker_name not in bpy.data.objects, "The removal left an Empty marker"
            assert not any(c.get(PROP_AREA_RECEIVERS) for c in bpy.data.collections)
        return

    report = importer.apply_area_lights()
    assert list(report["receivers_per_room"].values()) == [0], report
    empty = render("empty")
    assert empty < 1e-5, f"Empty room leaked {empty:.5f} (baseline {baseline:.5f})"
    marker_name = lamp.light_linking.receiver_collection.objects[0].name
    saved = directory / "empty_room.blend"
    bpy.ops.wm.save_as_mainfile(filepath=str(saved))
    bpy.ops.wm.open_mainfile(filepath=str(saved))
    scene = bpy.context.scene
    root, lamp = (bpy.data.objects[name] for name in ("Package", "Lamp"))
    importer.context = bpy.context
    importer.package_root = root
    assert render("reopened") < 1e-5, "The empty room leaked after reopening"

    root.name = "Renamed Package"
    manifest.interiors[0].raw["room_volumes"][0]["box_min"][2] = -1
    report = importer.apply_area_lights()
    assert list(report["receivers_per_room"].values()) == [1], report
    assert marker_name not in bpy.data.objects, "Refresh left the old receiver marker behind"
    populated = render("populated")
    assert abs(populated - baseline) < 1e-5, (populated, baseline)
    remove_area_lights(root)
    assert lamp.light_linking.receiver_collection is None


if __name__ == "__main__":
    path, scenario = sys.argv[sys.argv.index("--") + 1:]
    main(Path(path), scenario)
