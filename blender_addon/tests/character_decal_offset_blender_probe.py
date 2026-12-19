"""Blender probe of the decal offset on a linked CharacterBuilder item (WOR-2310).

Run: blender -b --factory-startup --python-exit-code 1 --python <this> -- <export root>
Writes a small mesh asset (34 x 12 x 20 mm, a pistol magazine's size) whose
object carries the exporter's `StarBreaker Decal Offset` Displace modifier at
the hull value 0.005 m, links it with `armour_scene.link_item` and prints
`RESULT <json>` with the linked mesh's modifier strength and dimensions.
"""

import json
import sys
from pathlib import Path

import bpy

ADDON_ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ADDON_ROOT))
export_root = Path(sys.argv[sys.argv.index("--") + 1:][0])

for obj in list(bpy.data.objects):
    bpy.data.objects.remove(obj)

X, Y, Z = 0.034, 0.012, 0.020
verts = [(x, y, z) for x in (0, X) for y in (0, Y) for z in (0, Z)]
faces = [(0, 1, 3, 2), (4, 6, 7, 5), (0, 4, 5, 1), (2, 3, 7, 6), (0, 2, 6, 4), (1, 5, 7, 3)]
mesh = bpy.data.meshes.new("mag")
mesh.from_pydata(verts, [], faces)
asset = bpy.data.objects.new("mag", mesh)
asset.modifiers.new("StarBreaker Decal Offset", "DISPLACE").strength = 0.005
path = export_root / "Data/mag.blend"
path.parent.mkdir(parents=True, exist_ok=True)
bpy.data.libraries.write(str(path), {asset}, fake_user=True)
bpy.data.objects.remove(asset)
bpy.data.meshes.remove(mesh)

collection = bpy.data.collections.new("StarBreaker Syn")
bpy.context.scene.collection.children.link(collection)
root = bpy.data.objects.new("StarBreaker Syn", None)
root["starbreaker_package_root"] = 1
root["starbreaker_export_root"] = str(export_root)
entity = bpy.data.objects.new("syn", None)
entity.parent = root
for obj in (root, entity):
    collection.objects.link(obj)

bpy.ops.preferences.addon_enable(module="starbreaker_addon")
from starbreaker_addon.character import armour_scene  # noqa: E402

_, meshes = armour_scene.link_item(root, entity, {"object": "mag", "mesh_asset": "Data/mag.blend"})
modifier = meshes[0].modifiers["StarBreaker Decal Offset"]
print("RESULT " + json.dumps({"strength": modifier.strength, "dimensions": list(meshes[0].dimensions)}))
