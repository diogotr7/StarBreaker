"""Checks the paint table test file in Blender: open, purge, save, open, append.

    cargo run -p starbreaker-blend --example paint_registry_fixture -- <dir>/fixture.blend
    blender -b --factory-startup --disable-autoexec --python-exit-code 1 \
        --python crates/starbreaker-blend/tests/data/paint_registry_roundtrip.py -- <dir>/fixture.blend

Run it in each supported Blender version. The expected values are written by hand, not
taken from the Rust code. `SB Mat C` has no user but the registry, so it is gone from
the file as soon as Blender does not count the pointer in the custom property of the text.
The render gets the materials that an object shows and no other: `SB Mat C` is not one of them.
"""
import json
import os
import sys

import bpy

REGISTRY = {"0": "SB Mat A", "1": "SB Mat B", "2": "SB Mat C"}
SLOTS = {"SB Hull": ["SB Mat A", "SB Mat B"], "SB Wing": ["SB Mat A"]}
PARTS = {
    "SB Hull": {"starbreaker_paint_slots_0": [0, 1], "starbreaker_paint_slots_1": [2, 1]},
    "SB Wing": {"starbreaker_paint_slots_0": [0], "starbreaker_paint_slots_1": [2], "starbreaker_paint_hidden": [0, 1]},
}
USERS = {"SB Mat A": 3, "SB Mat B": 2, "SB Mat C": 1}
problems = []


def same(what, got, want):
    if got != want:
        problems.append(f"{what}: got {got!r}, want {want!r}")


def check_root(label):
    root = bpy.data.objects["SB Ship"]
    same(f"{label} root keys", sorted(root.keys()), ["starbreaker_active_paint", "starbreaker_paint_registry", "starbreaker_paints"])
    paints = json.loads(root["starbreaker_paints"])
    same(f"{label} paints", [p["id"] for p in paints["paints"]], ["sb_a", "sb_c"])
    same(f"{label} active", root["starbreaker_active_paint"], "sb_a")
    text = root["starbreaker_paint_registry"]
    same(f"{label} text", (type(text), text.name, text.as_string(), text.filepath), (bpy.types.Text, "SB Paint Materials", "Keep this text.", ""))
    registry = dict(text.items())
    same(f"{label} registry", {k: getattr(m, "name", m) for k, m in registry.items()}, REGISTRY)
    for number, material in registry.items():
        same(f"{label} registry {number} type", type(material), bpy.types.Material)
        same(f"{label} registry {number} is the material", material, bpy.data.materials.get(REGISTRY[number]))
    same(f"{label} materials", sorted(m.name for m in bpy.data.materials), sorted(REGISTRY.values()))


def check(label):
    check_root(label)
    for name, want in PARTS.items():
        part = bpy.data.objects[name]
        same(f"{label} {name} properties", {k: list(v) for k, v in part.items()}, want)
        same(f"{label} {name} parent", part.parent, bpy.data.objects["SB Ship"])
        same(f"{label} {name} slots", [s.material and s.material.name for s in part.material_slots], SLOTS[name])
    same(f"{label} users", {m.name: m.users for m in bpy.data.materials}, USERS)
    same(f"{label} fake users", [m.name for m in bpy.data.materials if m.use_fake_user], [])
    rendered = {i.name for i in bpy.context.evaluated_depsgraph_get().ids if isinstance(i, bpy.types.Material)}
    same(f"{label} materials of the render", sorted(rendered), ["SB Mat A", "SB Mat B"])


def append(*names):
    bpy.ops.wm.read_factory_settings(use_empty=True)
    same("empty file", len(bpy.data.objects) + len(bpy.data.materials), 0)
    folder = os.path.join(COPY, "Object", "")
    bpy.ops.wm.append(filepath=folder + names[0], directory=folder, files=[{"name": n} for n in names], link=False)


SOURCE = os.path.abspath(sys.argv[sys.argv.index("--") + 1])
COPY = os.path.join(os.path.dirname(SOURCE), "paints_{}_{}.blend".format(*bpy.app.version))
bpy.ops.wm.open_mainfile(filepath=SOURCE)
check("opened")
bpy.ops.wm.save_as_mainfile(filepath=COPY)
bpy.data.orphans_purge(do_local_ids=True, do_linked_ids=True, do_recursive=True)
check("purged")
bpy.ops.wm.save_mainfile()
bpy.ops.wm.open_mainfile(filepath=COPY)
check("reopened")
append("SB Ship")
check_root("root appended")
append("SB Ship", *PARTS)
check("ship appended")
bpy.data.batch_remove(list(bpy.data.objects))
bpy.data.orphans_purge(do_local_ids=True, do_linked_ids=True, do_recursive=True)
same("ship removed", [m.name for m in bpy.data.materials], [])
for problem in problems:
    print("PROBLEM", problem)
print(f"paint table round trip in Blender {bpy.app.version_string}: {len(problems)} problems")
sys.exit(1 if problems else 0)
