"""Blender probe of the decal offset on a fresh CharacterBuilder build (WOR-2317).

Run: blender -b --factory-startup --python-exit-code 1 --python <this> -- <export root>
Writes `Packages/syn/scene.blend` with one package root and a small mesh (34 x 12 x
20 mm, a pistol magazine's size) whose `StarBreaker Decal Offset` Displace modifier
is at the exporter's 0.001 m (`blend_assembly.rs`, non-hull items), puts it into
the scene with `scene_import.import_character` and prints `RESULT <json>` with the
imported mesh's modifier strength.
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
mag = bpy.data.objects.new("mag", mesh)
mag.modifiers.new("StarBreaker Decal Offset", "DISPLACE").strength = 0.001
root = bpy.data.objects.new("StarBreaker Syn", None)
root["starbreaker_package_root"] = 1
mag.parent = root
collection = bpy.data.collections.new("StarBreaker Syn")
for obj in (root, mag):
    collection.objects.link(obj)
path = export_root / "Packages/syn/scene.blend"
path.parent.mkdir(parents=True, exist_ok=True)
bpy.data.libraries.write(str(path), {collection}, fake_user=True)
bpy.data.collections.remove(collection)
for obj in (mag, root):
    bpy.data.objects.remove(obj)
bpy.data.meshes.remove(mesh)

bpy.ops.preferences.addon_enable(module="starbreaker_addon")
from starbreaker_addon.character import scene_import  # noqa: E402
from starbreaker_addon.runtime import package_ops  # noqa: E402

# The synthetic package has no scene.json; its materials are not under test.
package_ops.refresh_materials_for_package_root = lambda context, root: None

imported = scene_import.import_character(
    bpy.context, bpy.context.scene, str(export_root), "Packages/syn/scene.json"
)
meshes = [o for o in imported.children_recursive if o.type == "MESH"]
print("RESULT " + json.dumps({"strength": [m.modifiers["StarBreaker Decal Offset"].strength for m in meshes]}))
