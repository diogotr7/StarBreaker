"""Character zone hiding: one Geometry Nodes modifier vs one object per zone.

Measurement of plan C.2 point 2 (step C1, WOR-1441). Loads one shared piece
`.blend` of a character package, reads the piece's `covered_zones` from the
package `scene.json` (`root_entity.character.outfit`), and checks both ways
against the face count from the `starbreaker_zone` attribute, with timings.

    /snap/bin/blender -b --factory-startup --python character_zone_modifier_probe.py -- \
        <export root>/Data/Characters/Pieces/<folder>/<piece>_LOD0.blend <scene.json> <object name>
"""
import bpy, bmesh, json, sys, time
import numpy as np
argv = sys.argv[sys.argv.index("--")+1:]
blend, scene_json = argv[0], argv[1]
o_ = json.load(open(scene_json))["root_entity"]["character"]["outfit"]
covered = next(p for p in [o_["body"]]+o_["pieces"] if p["object"]==argv[2])["covered_zones"]
covered_i32 = set(np.array(covered, dtype=np.uint32).view(np.int32).tolist())
with bpy.data.libraries.load(blend, link=False) as (src, dst):
    dst.objects = [n for n in src.objects]
mesh_obj = None
for o in dst.objects:
    bpy.context.scene.collection.objects.link(o)
    if o.type == 'MESH': mesh_obj = o
me = mesh_obj.data
attr = me.attributes.get("starbreaker_zone")
print("attr", attr and (attr.domain, attr.data_type), "faces", len(me.polygons))
zones = np.zeros(len(me.polygons), dtype=np.int32); attr.data.foreach_get("value", zones)
print("distinct zones", len(set(zones.tolist())), "no-zone faces", int((zones==0).sum()))
expect_visible = int((~np.isin(zones, list(covered_i32))).sum())
print("expected visible faces", expect_visible)
dg = bpy.context.evaluated_depsgraph_get()
def visible_faces_A(o):
    dg.update(); ev = o.evaluated_get(dg); return len(ev.data.polygons)
# --- A: one GN modifier, add-on writes a bool face attribute
ng = bpy.data.node_groups.new("SB_HideZones", "GeometryNodeTree")
ng.interface.new_socket("Geometry", in_out="INPUT", socket_type="NodeSocketGeometry")
ng.interface.new_socket("Geometry", in_out="OUTPUT", socket_type="NodeSocketGeometry")
n_in = ng.nodes.new("NodeGroupInput"); n_out = ng.nodes.new("NodeGroupOutput")
na = ng.nodes.new("GeometryNodeInputNamedAttribute"); na.data_type = 'BOOLEAN'; na.inputs["Name"].default_value = "starbreaker_hidden"
dl = ng.nodes.new("GeometryNodeDeleteGeometry"); dl.domain = 'FACE'
ng.links.new(n_in.outputs[0], dl.inputs["Geometry"]); ng.links.new(na.outputs["Attribute"], dl.inputs["Selection"]); ng.links.new(dl.outputs[0], n_out.inputs[0])
if "starbreaker_hidden" not in me.attributes: me.attributes.new("starbreaker_hidden", 'BOOLEAN', 'FACE')
mod = mesh_obj.modifiers.new("SB zones", "NODES"); mod.node_group = ng
def swap_A(hidden_set):
    h = np.isin(zones, list(hidden_set)); me.attributes["starbreaker_hidden"].data.foreach_set("value", h); me.update()
    return visible_faces_A(mesh_obj)
t=time.perf_counter(); n = swap_A(covered_i32); tA_first=time.perf_counter()-t
ts=[]
for k in range(10):
    t=time.perf_counter(); swap_A(set() if k%2 else covered_i32); ts.append(time.perf_counter()-t)
print("A visible", n, "correct", n==expect_visible, "first %.4fs swap median %.4fs" % (tA_first, sorted(ts)[5]))
mesh_obj.modifiers.remove(mod)
# --- B: one object per zone (split once), swap = visibility
t=time.perf_counter()
objs = {}
for z in sorted(set(zones.tolist())):
    o = mesh_obj.copy(); o.data = me.copy(); bpy.context.scene.collection.objects.link(o)
    bm = bmesh.new(); bm.from_mesh(o.data)
    lay = bm.faces.layers.int.get("starbreaker_zone")
    bmesh.ops.delete(bm, geom=[f for f in bm.faces if f[lay] != z], context='FACES')
    bm.to_mesh(o.data); bm.free(); objs[z] = o
tB_split = time.perf_counter()-t
mesh_obj.hide_viewport = True; mesh_obj.hide_render = True
def swap_B(hidden_set):
    for z,o in objs.items():
        h = z in hidden_set; o.hide_viewport = h; o.hide_render = h
    dg.update()
    return sum(len(o.evaluated_get(dg).data.polygons) for z,o in objs.items() if z not in hidden_set)
n = swap_B(covered_i32); ts=[]
for k in range(10):
    t=time.perf_counter(); swap_B(set() if k%2 else covered_i32); ts.append(time.perf_counter()-t)
print("B objects", len(objs), "visible", n, "correct", n==expect_visible, "split %.3fs swap median %.4fs" % (tB_split, sorted(ts)[5]))
