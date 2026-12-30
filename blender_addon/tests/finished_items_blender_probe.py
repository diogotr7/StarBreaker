"""Change the outfit and the hair of a small character from finished materials (WOR-3920). A unittest that runs
inside Blender:

``blender -b --factory-startup --python-exit-code 1 --python finished_items_blender_probe.py -- <folder>``

No game data: made-up meshes, and item files as the exporter writes them ("Finished materials of an outfit" in
``docs/decomposed-export-contract.md``). The passes after a change are a recorder. An outfit that the exporter did not
finish is an error, and nothing changes.
"""
from __future__ import annotations

import json
import sys
import unittest
from pathlib import Path
from unittest import mock

import bpy

TESTS = Path(__file__).resolve().parent
sys.path[:0] = [str(TESTS.parent), str(TESTS)]
FOLDER = Path(sys.argv[sys.argv.index("--") + 1]).resolve()
NAME = "Syn_LOD0_TEX0"
PACKAGE = f"Packages/{NAME}"
PORT = "body_itemport"

import probe_package  # noqa: E402
import starbreaker_addon  # noqa: E402
from starbreaker_addon.character import armour_scene, choice_table  # noqa: E402
from starbreaker_addon.runtime import package_passes, source_mesh  # noqa: E402
from starbreaker_addon.runtime.constants import (  # noqa: E402
    PROP_DECAL_FOREIGN_HOST_SLOTS, PROP_SOURCE_MESH, PROP_SOURCE_MESH_SHAPE)

REPORT = "starbreaker_translation_report"


def material(name: str, picture: Path | None = None):
    made = bpy.data.materials.new(name)
    made.use_nodes = True
    made[probe_package.WRITER] = probe_package.FINISHED
    made["starbreaker_material_identity"] = f"identity {name}"
    made["starbreaker_material_source"] = "translated"
    made["starbreaker_submaterial_json"] = json.dumps({"submaterial_name": name})
    made["starbreaker_translated_wear"] = 0.0
    tree = bpy.data.node_groups.get("Probe Settings")
    if tree is None:
        tree = bpy.data.node_groups.new("Probe Settings", "ShaderNodeTree")
        tree.interface.new_socket(name="Instance Wear", in_out="INPUT", socket_type="NodeSocketFloat")
    node = made.node_tree.nodes.new("ShaderNodeGroup")
    node.node_tree, node.name = tree, "probe settings"
    if picture is not None:
        made.node_tree.nodes.new("ShaderNodeTexImage").image = bpy.data.images.load(str(picture), check_existing=True)
    return made


def clear() -> None:
    bpy.ops.wm.read_homefile(app_template="")
    bpy.data.batch_remove([*bpy.data.objects, *bpy.data.materials, *bpy.data.meshes, *bpy.data.images, *bpy.data.node_groups])


def write_asset(name: str, slots: int) -> None:
    """``Data/<name>.blend``: one mesh with a face for each slot, and placeholder materials."""
    mesh = bpy.data.meshes.new(name)
    mesh.from_pydata([(0, 0, z) for z in range(slots)] + [(1, 0, z) for z in range(slots)] + [(0, 1, 0)], [],
                     [(i, slots + i, 2 * slots) for i in range(slots)])
    for index in range(slots):
        mesh.materials.append(bpy.data.materials.new(f"{name}:{index}"))
        mesh.polygons[index].material_index = index
    obj = bpy.data.objects.new(name, mesh)
    (FOLDER / "Data").mkdir(parents=True, exist_ok=True)
    bpy.data.libraries.write(str(FOLDER / f"Data/{name}.blend"), {obj}, fake_user=True)
    (FOLDER / f"Data/{name}.json").write_text("{}")
    clear()


def write_items(file: str, *names: str) -> None:
    picture = FOLDER / "Data/cloth.png"
    path = FOLDER / PACKAGE / file
    path.parent.mkdir(parents=True, exist_ok=True)
    bpy.data.libraries.write(str(path), {material(name, picture) for name in names}, fake_user=True)
    clear()


def staged(name: str, detail: str):
    """A material that reads two stamped groups: `SB Stage` is the same in each file, and its inner group
    `SB Detail` is too when `detail` is. The value and the link of the node are of the material."""
    inner = bpy.data.node_groups.get("SB Detail") or bpy.data.node_groups.new("SB Detail", "ShaderNodeTree")
    inner["starbreaker_variant_key"] = detail
    if not inner.nodes:
        inner.nodes.new("ShaderNodeTexImage").image = bpy.data.images.load(str(FOLDER / "Data/cloth.png"), check_existing=True)
    stage = bpy.data.node_groups.get("SB Stage")
    if stage is None:
        stage = bpy.data.node_groups.new("SB Stage", "ShaderNodeTree")
        stage["starbreaker_variant_key"] = "stage"
        stage.interface.new_socket("Amount", in_out="INPUT", socket_type="NodeSocketFloat")
        stage.interface.new_socket("Shader", in_out="OUTPUT", socket_type="NodeSocketShader")
        stage.nodes.new("ShaderNodeGroup").node_tree = inner
    made = material(name, FOLDER / "Data/cloth.png")
    node = made.node_tree.nodes.new("ShaderNodeGroup")
    node.name, node.node_tree = "stage", stage
    node.inputs["Amount"].default_value = 0.25
    output = next(n for n in made.node_tree.nodes if n.bl_idname == "ShaderNodeOutputMaterial")
    made.node_tree.links.new(node.outputs["Shader"], output.inputs["Surface"])
    return made


def write_staged(file: str, detail: str, *names: str) -> None:
    bpy.data.libraries.write(str(FOLDER / PACKAGE / file), {staged(name, detail) for name in names}, fake_user=True)
    clear()
    bpy.data.batch_remove(list(bpy.data.node_groups))


def write_relief(file: str, name: str, slots: int, *names: str) -> None:
    """An item file that also has the mesh `name` of `write_asset` after the exporter's pass for decals over
    another object: its first face is in an added slot. The slots of the mesh are empty."""
    with bpy.data.libraries.load(str(FOLDER / f"Data/{name}.blend"), link=False) as (_source, target):
        target.meshes = [name]
    mesh = target.meshes[0]
    mesh.materials.clear()
    for _ in range(slots + 1):
        mesh.materials.append(None)
    for index, polygon in enumerate(mesh.polygons):
        polygon.material_index = index or slots
    mesh[PROP_DECAL_FOREIGN_HOST_SLOTS] = [slots]
    mesh[PROP_SOURCE_MESH_SHAPE] = source_mesh._shape(mesh)
    blocks = {mesh, *(material(n, FOLDER / "Data/cloth.png") for n in names)}
    bpy.data.libraries.write(str(FOLDER / PACKAGE / file), blocks, fake_user=True)
    clear()


def block(file: str | None, mesh: str, row: list, left: tuple = (), relief: dict | None = None) -> dict:
    return {"materials_file": file and f"{PACKAGE}/{file}", "material_slots": {mesh: row}, "left": list(left), "skin": False,
            "relief_meshes": relief or {}}


def piece(name: str, finished: dict | None) -> dict:
    item = {"object": f"syn_{name}", "class": name, "mesh_asset": f"Data/{name}.blend", "material_sidecar": f"Data/{name}.json",
            "port_path": [PORT, name], "covered_zones": []}
    return {**item, "finished": finished} if finished else item


BODY = {"object": "body", "mesh_asset": "Data/body.blend", "material_sidecar": "Data/body.json", "covered_zones": []}
FINISHED = {"schema": 1, "passes": {"pom_foreign_hosts": 1, "raised_sheets": 1}}
SUIT = piece("suit", block("item_suit_1.blend", "suit", ["cloth", "metal"]))
HELMET = piece("helmet", block("item_helmet_1.blend", "helmet", ["metal"]))  # the same material as the suit
JACKET = piece("jacket", block("item_jacket_1.blend", "jacket", ["cloth", "lining"]))


def relief_suit(relief: dict) -> dict:
    return piece("suit", block("item_suit_3.blend", "suit", ["cloth", "metal"], relief={"suit": relief}))


#: The suit under the helmet: its first face shows the clone of the helmet (WOR-4058).
RELIEF_SUIT = relief_suit({"mesh": "suit", "added_slots": ["clone"]})


def outfit(*pieces: dict, finished: dict | None = FINISHED) -> dict:
    found = {"body": BODY, "pieces": list(pieces), "rigid": [], "bones": [], "covered_objects": []}
    return {**found, "finished": finished} if finished else found


def setUpModule() -> None:
    clear()
    (FOLDER / "Data").mkdir(parents=True, exist_ok=True)
    picture = bpy.data.images.new("cloth", 2, 2)
    picture.filepath_raw, picture.file_format = str(FOLDER / "Data/cloth.png"), "PNG"
    picture.save()
    for name, slots in (("body", 1), ("suit", 2), ("helmet", 1), ("jacket", 2)):
        write_asset(name, slots)
    write_items("item_suit_1.blend", "cloth", "metal")
    write_items("item_helmet_1.blend", "metal")
    write_items("item_jacket_1.blend", "cloth", "lining")
    write_staged("item_suit_2.blend", "a", "silk", "wool")
    write_staged("item_helmet_2.blend", "a", "steel")
    write_staged("item_jacket_2.blend", "b", "felt", "lace")  # another `SB Detail`, so also another `SB Stage`
    write_relief("item_suit_3.blend", "suit", 2, "cloth", "metal", "clone")
    (FOLDER / PACKAGE / "scene.json").write_text(json.dumps({
        "version": 1, "children": [], "root_entity": {
            "entity_name": "syn", "mesh_asset": "Data/head.blend", "character": {"outfit": outfit()}}}))


class FinishedItemsTests(unittest.TestCase):
    def setUp(self) -> None:
        clear()
        self.calls: list[list[str]] = []  # the objects of each run of the passes
        patch = mock.patch.object(package_passes, "after_a_change_of_parts",
                                  lambda _context, _root, objects: self.calls.append(sorted(o.name for o in objects)))
        patch.start()
        self.addCleanup(patch.stop)
        self.root = self.empty(f"StarBreaker {NAME}", None, {
            "package_root": 1, "scene_path": f"{PACKAGE}/scene.json", "export_root": str(FOLDER), "package_name": NAME,
            "ready": probe_package.ready_mark()})
        entity = self.empty("syn", self.root, {"entity_name": "syn"})
        self.empty("body_anchor", entity, {"entity_name": "body", "mesh_asset": "Data/body.blend",
                                           "material_sidecar": "Data/body.json"})
        armature = bpy.data.objects.new("syn_armature", bpy.data.armatures.new("syn_armature"))
        bpy.context.scene.collection.objects.link(armature)
        armature.parent = entity

    @staticmethod
    def empty(name: str, parent, properties: dict):
        obj = bpy.data.objects.new(name, None)
        bpy.context.scene.collection.objects.link(obj)
        obj.parent = parent
        for key, value in properties.items():
            obj[f"starbreaker_{key}"] = value
        return obj

    def wear(self, *pieces: dict, **options) -> None:
        armour_scene.apply_outfit(bpy.context, self.root, outfit(*pieces, **options))

    def mesh(self, name: str):
        return next((o for o in self.root.children_recursive if o.type == "MESH" and o.get("starbreaker_entity_name") == f"syn_{name}"), None)

    def slots(self, name: str) -> list[str]:
        return [slot.material.name for slot in self.mesh(name).material_slots]

    def test_a_piece_takes_the_materials_of_its_item_file(self) -> None:
        self.wear(SUIT)
        self.assertEqual(self.slots("suit"), ["cloth", "metal"])
        self.assertTrue(all(slot.link == "OBJECT" and slot.material.library is None for slot in self.mesh("suit").material_slots))
        self.assertEqual(self.calls, [["suit"]])
        self.assertEqual(json.loads(self.root[REPORT])["translated"], 2)

    def body(self, name: str, source: str, record: dict, **properties):
        """An object of the character that is no part of the outfit, with a material that the exporter made from ``record``."""
        obj = bpy.data.objects.new(name, bpy.data.meshes.new(name))
        bpy.context.scene.collection.objects.link(obj)
        obj.parent = self.root
        made = material(name)
        made["starbreaker_material_source"] = source
        made["starbreaker_submaterial_json"] = json.dumps({"submaterial_name": name, **record})
        for key, value in properties.items():
            made[f"starbreaker_{key}"] = value
        obj.data.materials.append(made)
        return obj

    def report(self) -> dict:
        return json.loads(self.root[REPORT])

    def test_the_report_counts_the_whole_character_after_each_change(self) -> None:
        """WOR-2576: a change of the outfit hid the missing data of the other parts."""
        self.body("eye", "missing_data", {"missing_data": {"cause": "texture_file", "reason": "no file"}})
        self.body("lash", "missing_data", {})  # the exporter has no graph for it
        self.body("lens", "translated", {"missing_data": {"cause": "runtime_value", "reason": "no glow"}})
        self.body("mist", "hand_port", {"shader_family": "Fog"}, template_key="effects")
        # The game does not draw these two: the exporter keeps the cause in the record, and does not count it.
        lost = {"missing_data": {"cause": "retired", "reason": "no shader"}}
        self.body("hidden", "hand_port", {"shader_family": "NoDraw", **lost}, template_key="nodraw")
        self.body("off", "hand_port", {"activation_state": {"state": "inactive"}, **lost}, template_key="decal_stencil")
        missing = {"refused": 1, "runtime_value": 1, "texture_file": 1}
        for pieces, translated in (((SUIT,), 2), ((SUIT, HELMET), 2), ((HELMET,), 1), ((), 0)):
            with self.subTest(pieces=len(pieces), translated=translated):
                self.wear(*pieces)
                report = self.report()
                self.assertEqual((report["translated"], report["missing_data"]), (translated, missing))
                self.assertEqual([entry["material"] for entry in report["fallbacks"]], ["mist"])
        self.assertEqual(report["missing_data_examples"], {
            "refused": "lash: the package has no graph for this material", "runtime_value": "lens: no glow", "texture_file": "eye: no file"})

    def test_the_report_counts_a_material_and_its_copies_once(self) -> None:
        eye = self.body("eye", "missing_data", {"missing_data": {"cause": "texture_file", "reason": "no file"}})
        copy = eye.material_slots[0].material.copy()
        del copy["starbreaker_material_identity"]  # as the copy for a raised sheet
        eye.data.materials.append(copy)
        eye.data.materials.append(bpy.data.materials.new("mine"))  # of the user
        eye.data.materials.append(None)
        self.wear(SUIT)
        self.assertEqual((self.report()["translated"], self.report()["missing_data"]), (2, {"texture_file": 1}))

    def test_two_parts_with_one_material_share_it_and_its_picture(self) -> None:
        self.wear(SUIT)
        self.wear(SUIT, HELMET)
        self.assertEqual(self.mesh("helmet").material_slots[0].material, self.mesh("suit").material_slots[1].material)
        self.assertEqual(len([i for i in bpy.data.images if i.filepath]), 1)
        self.assertEqual(self.calls[-1], ["helmet"])  # the suit stays

    def test_the_items_share_the_groups_and_pictures_that_are_the_same(self) -> None:
        suit = piece("suit", block("item_suit_2.blend", "suit", ["silk", "wool"]))
        helmet = piece("helmet", block("item_helmet_2.blend", "helmet", ["steel"]))
        jacket = piece("jacket", block("item_jacket_2.blend", "jacket", ["felt", "lace"]))
        for pieces, names in (((suit, helmet), ["SB Detail", "SB Stage"]),
                              ((suit, helmet, jacket), ["SB Detail", "SB Detail.001", "SB Stage", "SB Stage.001"])):
            self.wear(*pieces)
            # A group with no stamp (`Probe Settings`) is not shared.
            self.assertEqual(sorted(t.name for t in bpy.data.node_groups if t.name.startswith("SB ")), names)
            self.assertEqual([(i.name, i.library) for i in bpy.data.images if i.filepath], [("cloth.png", None)])
            self.assertFalse([lib.filepath for lib in bpy.data.libraries if "item_" in lib.filepath])
        for name in ("suit", "helmet", "jacket"):
            for slot in self.mesh(name).material_slots:
                node = slot.material.node_tree.nodes["stage"]
                self.assertEqual(node.node_tree.name, "SB Stage.001" if name == "jacket" else "SB Stage")
                self.assertEqual(node.inputs["Amount"].default_value, 0.25)
                self.assertTrue(node.outputs["Shader"].is_linked)
        self.assertEqual(self.slots("suit"), ["silk", "wool"])

    def test_a_part_that_stays_keeps_what_the_user_set(self) -> None:
        self.wear(SUIT)
        cloth = self.mesh("suit").material_slots[0].material
        cloth["mine"] = 1
        self.wear(SUIT, HELMET)
        self.assertEqual(self.mesh("suit").material_slots[0].material.get("mine"), 1)

    def test_new_clothes_have_the_wear_of_the_character(self) -> None:
        self.root["starbreaker_wear_strength"] = 0.5
        self.wear(JACKET)
        self.wear(JACKET, HELMET)
        for name in ("jacket", "helmet"):
            worn = self.mesh(name).material_slots[0].material
            self.assertEqual(worn.node_tree.nodes["probe settings"].inputs["Instance Wear"].default_value, 0.5)
            self.assertEqual(worn["starbreaker_translated_wear"], 0.5)

    def add_slot(self, name: str) -> None:
        """The user makes the mesh local and adds a slot."""
        obj = self.mesh(name)
        obj.data = obj.data.copy()
        obj.data.materials.append(bpy.data.materials.new("mine"))

    def test_a_part_that_stays_can_have_a_slot_of_the_user(self) -> None:
        self.wear(SUIT)
        self.add_slot("suit")
        self.wear(SUIT, HELMET)
        self.assertEqual((self.slots("suit"), self.slots("helmet")[0].split(".")[0]), (["cloth", "metal", "mine"], "metal"))
        self.wear(HELMET)
        self.assertIsNone(self.mesh("suit"))

    def test_a_part_that_must_change_and_has_a_slot_of_the_user_stops_before_the_change(self) -> None:
        self.wear(SUIT, HELMET)
        self.add_slot("suit")
        worn, calls = self.root["starbreaker_character_outfit"], len(self.calls)
        other = block("item_suit_1.blend", "suit", ["metal", "cloth"])
        cases = {
            "other materials": piece("suit", other),
            "another name": {**piece("suit", other), "object": "syn_suit_2"},
            "another material file": {**SUIT, "material_sidecar": "Data/jacket.json"},
        }
        for name, suit in cases.items():
            with self.subTest(name), self.assertRaisesRegex(armour_scene.OutfitError, "Nothing was changed"):
                self.wear(suit, JACKET)
            self.assertEqual(self.slots("suit"), ["cloth", "metal", "mine"])
            self.assertIsNotNone(self.mesh("helmet"))
            self.assertIsNone(self.mesh("jacket"))
            self.assertEqual((self.root["starbreaker_character_outfit"], len(self.calls)), (worn, calls))

    def test_a_part_that_is_put_in_again_does_not_need_the_old_slots(self) -> None:
        """The same object with another mesh: the old one goes, so its slots do not matter."""
        self.wear(SUIT)
        self.add_slot("suit")
        self.wear({**JACKET, "object": "syn_suit"})
        self.assertEqual(self.slots("suit"), ["cloth", "lining"])

    def test_there_and_back_leaves_no_double(self) -> None:
        for pieces in ((SUIT,), (JACKET,), (SUIT,)):
            self.wear(*pieces)
        self.assertEqual(self.slots("suit"), ["cloth", "metal"])
        self.assertEqual(sorted(m.name for m in bpy.data.materials if m.library is None), ["cloth", "metal"])

    def refused(self, why: str, *pieces: dict, **options) -> None:
        """An error before the first change."""
        worn = self.root.get("starbreaker_character_outfit")
        look = {o.name: (o.data, [slot.material for slot in o.material_slots]) for o in self.root.children_recursive if o.type == "MESH"}
        materials, calls = set(bpy.data.materials), len(self.calls)
        with self.assertRaisesRegex(armour_scene.OutfitError, why):
            self.wear(*pieces, **options)
        self.assertEqual({o.name: (o.data, [slot.material for slot in o.material_slots])
                          for o in self.root.children_recursive if o.type == "MESH"}, look)
        self.assertEqual((self.root.get("starbreaker_character_outfit"), set(bpy.data.materials), len(self.calls)), (worn, materials, calls))

    def test_a_slot_that_the_exporter_left_changes_nothing(self) -> None:
        self.wear(SUIT)
        reason = {"object": "jacket", "slot": 1, "reason": "not_written"}
        for name, finished in {
            "left": block("item_jacket_1.blend", "jacket", ["cloth", None], (reason,)),
            "empty": block("item_jacket_1.blend", "jacket", ["cloth", None]),
        }.items():
            with self.subTest(name):
                self.refused("did not finish the materials of this outfit .*syn_jacket.*Nothing was changed", piece("jacket", finished))

    def test_a_part_that_stays_with_another_plan_gets_its_new_materials(self) -> None:
        self.wear(SUIT)
        self.wear(piece("suit", block("item_suit_1.blend", "suit", ["metal", "cloth"])))
        self.assertEqual(self.slots("suit"), ["metal", "cloth"])

    def test_a_take_off_runs_the_passes_that_read_the_outfit(self) -> None:
        self.wear(SUIT, HELMET)
        self.wear(SUIT)
        self.assertEqual(self.calls[-1], [])

    def test_the_same_outfit_again_does_nothing(self) -> None:
        self.wear(SUIT)
        self.wear(SUIT)
        self.assertEqual(len(self.calls), 1)

    # -- the relief meshes of the item files (WOR-4064) --------------------------------

    def faces(self, name: str) -> list[int]:
        return [p.material_index for p in self.mesh(name).data.polygons]

    def test_a_decal_over_another_item_takes_the_mesh_of_its_item_file(self) -> None:
        self.root["starbreaker_wear_strength"] = 0.5
        self.wear(RELIEF_SUIT, HELMET)
        mesh = self.mesh("suit").data
        self.assertEqual((self.slots("suit"), self.faces("suit")), (["cloth", "metal", "clone"], [2, 1]))
        self.assertEqual([m.name for m in mesh.materials], ["suit:0", "suit:1", "clone"])
        self.assertEqual(mesh.materials[2]["starbreaker_translated_wear"], 0.5)
        source = mesh[PROP_SOURCE_MESH]
        self.assertTrue(source.library.filepath.endswith("suit.blend"))
        self.assertEqual([m.name for m in source.materials], ["suit:0", "suit:1"])
        self.assertIsNone(mesh.library)
        self.assertFalse(source_mesh.is_edited(mesh))
        self.assertFalse([lib.filepath for lib in bpy.data.libraries if "item_" in lib.filepath])

    def test_the_relief_goes_with_its_host_and_comes_back(self) -> None:
        for _ in range(2):
            self.wear(RELIEF_SUIT, HELMET)
            self.assertEqual((self.slots("suit"), self.faces("suit")), (["cloth", "metal", "clone"], [2, 1]))
            self.wear(SUIT)
            self.assertEqual((self.slots("suit"), self.faces("suit")), (["cloth", "metal"], [0, 1]))
        self.assertEqual(sorted(m.name for m in bpy.data.materials if m.library is None), ["cloth", "metal"])
        self.assertEqual([m.name for m in bpy.data.meshes if m.library is None and not m.users], [])
        self.assertEqual(len([m for m in bpy.data.meshes if m.library is None]), 1)

    def test_a_relief_that_stays_keeps_what_the_user_set(self) -> None:
        self.wear(RELIEF_SUIT)
        mesh = self.mesh("suit").data
        mesh.materials[2]["mine"] = 1
        self.wear(RELIEF_SUIT, HELMET)
        self.assertEqual(self.mesh("suit").data, mesh)
        self.assertEqual(mesh.materials[2].get("mine"), 1)

    def add_relief(self, name: str, source) -> None:
        """A changed mesh of ``source`` with an added slot, as a file of an older add-on can have."""
        mesh = source.copy()
        mesh[PROP_SOURCE_MESH] = source
        mesh.materials.append(material("clone of an older file"))
        mesh[PROP_DECAL_FOREIGN_HOST_SLOTS] = [2]
        mesh[PROP_SOURCE_MESH_SHAPE] = source_mesh._shape(mesh)
        self.mesh(name).data = mesh

    def test_a_relief_that_no_item_file_names_goes(self) -> None:
        self.wear(SUIT)
        self.add_relief("suit", self.mesh("suit").data)
        self.assertEqual(len(self.slots("suit")), 3)
        self.wear(SUIT, HELMET)
        self.assertEqual((self.slots("suit"), self.calls[-1]), (["cloth", "metal"], ["helmet", "suit"]))

    def test_an_edit_of_the_user_stays_with_the_decals_of_before(self) -> None:
        self.wear(RELIEF_SUIT)
        mesh = self.mesh("suit").data
        mesh.vertices[0].co.x = 5.0
        self.wear(SUIT)
        self.assertEqual((self.mesh("suit").data, mesh.vertices[0].co.x), (mesh, 5.0))
        self.assertEqual(self.slots("suit"), ["cloth", "metal", "clone"])

    def test_an_edit_of_the_mesh_that_the_decals_come_from_stays_too(self) -> None:
        for has_relief in (False, True):
            with self.subTest(has_relief=has_relief):
                self.wear(SUIT)
                obj = self.mesh("suit")
                obj.data = obj.data.copy()
                obj.data.vertices[0].co.x = 5.0
                if has_relief:
                    self.add_relief("suit", obj.data)
                self.wear(RELIEF_SUIT)
                self.assertEqual(self.mesh("suit").data.vertices[0].co.x, 5.0)
                self.wear()

    def test_an_export_without_the_pass_for_decals_over_another_item_changes_nothing(self) -> None:
        self.wear(SUIT)
        self.refused("did not finish .*the decals over another item.*Nothing was changed", SUIT, HELMET, finished={"schema": 1})

    def test_an_item_file_without_the_relief_mesh_changes_nothing(self) -> None:
        self.wear(HELMET)
        for name, relief in {"mesh": {"mesh": "gone", "added_slots": ["clone"]}, "material": {"mesh": "suit", "added_slots": ["gone"]}}.items():
            with self.subTest(name), self.assertRaisesRegex(armour_scene.OutfitError, "gone.*Nothing was changed"):
                self.wear(relief_suit(relief))
            self.assertIsNone(self.mesh("suit"))

    def test_a_bad_item_file_changes_nothing(self) -> None:
        self.wear(SUIT)
        (FOLDER / PACKAGE / "item_broken.blend").write_bytes(b"no blend file")
        cases = {
            "missing": block("item_gone.blend", "jacket", ["cloth", "lining"]),
            "damaged": block("item_broken.blend", "jacket", ["cloth", "lining"]),
            "no such material": block("item_jacket_1.blend", "jacket", ["silk", "lining"]),
        }
        cases["another character"] = {**cases["missing"], "materials_file": "Packages/Other/item_jacket_1.blend"}
        for name, finished in cases.items():
            with self.subTest(name):
                self.refused("", piece("jacket", finished))

    def test_an_outfit_or_a_package_of_an_older_exporter_changes_nothing(self) -> None:
        self.wear(SUIT)
        for finished in (None, {**FINISHED, "schema": 2}):
            with self.subTest(finished=finished):
                self.refused("did not write the materials of this outfit.*Nothing was changed", piece("jacket", None), finished=finished)
        self.root[probe_package.READY] = probe_package.ready_mark(material_version=0)
        self.refused("old export", JACKET)

    def test_an_object_of_an_older_add_on_is_found_by_its_name(self) -> None:
        self.wear(SUIT)
        obj = self.mesh("suit")
        record = json.loads(obj["starbreaker_instance_json"])
        self.assertEqual(record.pop("source_object_name"), "suit")
        obj["starbreaker_instance_json"] = json.dumps(record)
        obj.name = "suit.001"
        self.wear(piece("suit", block("item_suit_1.blend", "suit", ["metal", "cloth"])))
        self.assertEqual(self.slots("suit"), ["metal", "cloth"])

    # -- the hair table ---------------------------------------------------------------

    def hair(self) -> dict:
        """A scalp with the table of two styles; the slots show `short`."""
        scalp = bpy.data.objects.new("scalp", bpy.data.meshes.new("scalp"))
        bpy.context.scene.collection.objects.link(scalp)
        scalp.parent = self.root.children[0]
        materials = {name: material(name) for name in ("short scalp", "long scalp")}
        scalp.data.materials.append(None)
        scalp.material_slots[0].link, scalp.material_slots[0].material = "OBJECT", materials["short scalp"]
        for key, value in {"entity_name": "scalp", "material_sidecar": "Data/short.json",
                           "choice_slots_0": [0], "choice_slots_1": [1]}.items():
            scalp[f"starbreaker_{key}"] = value
        self.root["starbreaker_choice_registry"] = probe_package.registry_text("SB Hair Materials", {str(n): m for n, m in enumerate(materials.values())})
        self.root["starbreaker_choice_materials"] = json.dumps({"schema": 1, "rows": [
            {"slot": "HairSelect", "option": option, "object": "scalp", "row": row} for row, option in enumerate(("short", "long"))]})
        return {"scalp": scalp, **materials}

    def test_a_style_takes_the_materials_of_the_table(self) -> None:
        found = self.hair()
        for option in ("long", "short"):
            row = choice_table.read(self.root, "HairSelect", option)
            self.assertEqual(row, {found["scalp"]: [found[f"{option} scalp"]]})
            choice_table.apply(bpy.context, self.root, row)
            self.assertEqual(found["scalp"].material_slots[0].material, found[f"{option} scalp"])
            self.assertEqual(self.calls[-1], ["scalp"])
            self.assertEqual(json.loads(self.root[REPORT])["translated"], 1)

    def test_a_style_with_no_row_has_no_materials(self) -> None:
        self.assertEqual(choice_table.read(self.root, "HairSelect", "long"), {})  # no table
        self.hair()
        self.assertEqual(choice_table.read(self.root, "HairSelect", "none"), {})

    def test_a_damaged_table_is_an_error(self) -> None:
        def damage(name: str, scalp) -> None:
            if name == "row":
                scalp["starbreaker_choice_slots_1"] = [1, 1]
            elif name == "number":
                scalp["starbreaker_choice_slots_1"] = [7]
            elif name == "list":
                self.root["starbreaker_choice_materials"] = "{"
            elif name == "version":
                self.root["starbreaker_choice_materials"] = json.dumps({"schema": 2, "rows": []})
            else:
                del self.root["starbreaker_choice_registry"]
        for name in ("row", "number", "list", "version", "registry"):
            with self.subTest(name):
                scalp = self.hair()["scalp"]
                damage(name, scalp)
                with self.assertRaises(choice_table.ChoiceTableError):
                    choice_table.read(self.root, "HairSelect", "long")
                bpy.data.objects.remove(scalp)


if __name__ == "__main__":
    starbreaker_addon.register()
    unittest.main(argv=[sys.argv[0]], exit=True)
