"""Records what the foreign host pass of the old add-on gets and what it does, for `tests/relief_hosts.rs`.

It needs the add-on of the git tag `last-material-builder`: the later add-on does not have this
code. Make a worktree of the tag and give its folder as <repo>:

    git worktree add <repo> last-material-builder

The pass is `relief_pom_host_foreign.bind_relief_pom_foreign_hosts`. Two uses, both with
`blender -b --factory-startup --python relief_hosts_fixture.py -- <repo> ...`:

    probes <out>                 the synthetic scenes of the add-on's own Blender probes -> <out>.txt, <out>.bin
    scenes <out folder> <scene.blend>...    the load refresh of exports -> <folder>/<export>.txt, .bin
                                 (--paint <id> before the scenes: with that paint, -> <export>--<id>.txt)
                                 A paint needs an export with a paint table.

The text has one record on each line; the reader in `tests/relief_hosts/dump.rs` says what they
are. Arrays are in the .bin file (little endian), as `offset:bytes`. Floats in the text are hex
bits. The input of a pass comes first, then its result.
"""

import json
import os
import runpy
import struct
import sys
import time

import bpy
import numpy as np

repo, use, *rest = sys.argv[sys.argv.index("--") + 1:]
sys.path.insert(0, f"{repo}/blender_addon")
from starbreaker_addon.runtime import constants as K  # noqa: E402
from starbreaker_addon.runtime.importer import builders as B  # noqa: E402
from starbreaker_addon.runtime.importer import relief_pom_host_binding as binding  # noqa: E402
from starbreaker_addon.runtime.importer import relief_pom_host_foreign as F  # noqa: E402
from starbreaker_addon.runtime.importer import relief_pom_host_foreign_cover as C  # noqa: E402
from starbreaker_addon.runtime.importer import relief_pom_over_light as L  # noqa: E402

DOMAINS = {"POINT": "v", "EDGE": "e", "FACE": "f", "CORNER": "c"}
#: data type -> (letter, property, width, numpy type to read, to store)
TYPES = {
    "FLOAT": ("f1", "value", 1, np.float32, "<f4"), "FLOAT2": ("f2", "vector", 2, np.float32, "<f4"),
    "FLOAT_VECTOR": ("f3", "vector", 3, np.float32, "<f4"), "FLOAT_COLOR": ("f4", "color", 4, np.float32, "<f4"),
    "BYTE_COLOR": ("b4", "color_srgb", 4, np.float32, "u1"), "INT16_2D": ("s2", "value", 2, np.int32, "<i2"),
    "INT": ("i1", "value", 1, np.int32, "<i4"), "BOOLEAN": ("t1", "value", 1, bool, "u1"),
    "INT32_2D": ("i2", "value", 2, np.int32, "<i4"),
}
real = {name: getattr(F, name) for name in (
    "bind_relief_pom_foreign_hosts", "_faces_across_others", "cut_at_foreign_borders", "_faces_over_others", "_clear_over_lights",
)}
real_clone, real_hidden, real_map = binding.ensure_relief_pom_host_clone, C.Covers.hidden_faces, C._read_map
made = {}  # name of a clone -> names of its decal and host


def hex32(value):
    return struct.pack(">f", value).hex()


def hex64(value):
    return struct.pack(">d", value).hex()


class Dump:
    """One pair of files."""

    def __init__(self, path):
        self.text, self.bin = open(path + ".txt", "w"), open(path + ".bin", "wb")

    def line(self, *words):
        print(*words, file=self.text)

    def array(self, values):
        data = values.tobytes()
        at = self.bin.tell()
        self.bin.write(data)
        return f"{at}:{len(data)}"

    def close(self):
        self.text.close()
        self.bin.close()

    def mesh(self, number, mesh):
        starts = np.empty(len(mesh.polygons), np.int32)
        mesh.polygons.foreach_get("loop_start", starts)
        offsets = np.append(starts, len(mesh.loops)).astype("<i4")
        self.line("mesh", number, self.array(offsets), "#", mesh.name)
        for a in mesh.attributes:
            if a.name.startswith((".uv_select", ".select", ".hide", ".pn.", ".vs.", ".es.")):
                continue
            letter, prop, width, read, store = TYPES[a.data_type]
            count = {"POINT": len(mesh.vertices), "EDGE": len(mesh.edges), "FACE": len(mesh.polygons), "CORNER": len(mesh.loops)}[a.domain]
            values = np.empty(width * count, read)
            a.data.foreach_get(prop, values)
            if a.data_type == "BYTE_COLOR":
                values = np.rint(values * 255.0)
            self.line("a", DOMAINS[a.domain], letter, self.array(values.astype(store)), a.name)
        groups = [[(g.group, g.weight) for g in v.groups] for v in mesh.vertices]
        if any(groups):
            counts = np.array([len(g) for g in groups], "<i4")
            flat = [g for of_vertex in groups for g in of_vertex]
            self.line("groups", self.array(counts), self.array(np.array([g for g, _w in flat], "<i4")), self.array(np.array([w for _g, w in flat], "<f4")))


class Materials:
    """The number of each material, in the order in which they first appear."""

    def __init__(self, importer):
        self.importer, self.numbers, self.all = importer, {}, []

    def number(self, material):
        if material.name not in self.numbers:
            self.numbers[material.name] = len(self.all)
            self.all.append(material)
        return self.numbers[material.name]

    def slot(self, material):
        if material is None:
            return "-"
        if not self.importer._material_is_decal_host_variant(material):
            return str(self.number(material))
        base, mode = self.importer._decal_host_variant_base_material(material), material.get(binding.PROP_DECAL_VARIANT_MODE)
        if mode == F.RELIEF_POM_HOST_MODE:
            if material.name in made:
                base, host = (bpy.data.materials[name] for name in made[material.name])
            else:
                host = bpy.data.materials[material.get(K.PROP_DECAL_HOST_MATERIAL_NAME) or material.name.rpartition("__host_relief_")[2]]
            return f"{self.number(base)}h{self.number(host)}"
        return f"{self.number(base)}{'c' if mode == binding.RELIEF_POM_CLEAR_MODE else 'v'}"


def bind(importer, root, path=None, dump=None):
    """The pass, recorded to the new files ``path``, or to ``dump``."""
    own = dump is None
    dump = dump or Dump(path)
    objects = [o for o in [root, *root.children_recursive] if getattr(o, "type", None) == "MESH" and not o.hide_render]
    materials, maps, log, refused, current = Materials(importer), {}, [], [], [None]
    number_of = {o: n for n, o in enumerate(objects)}
    dump.line("pass", len(objects))
    meshes, items = {}, {}
    for obj in objects:
        if obj.data not in meshes:
            meshes[obj.data] = len(meshes)
            dump.mesh(meshes[obj.data], obj.data)
    before = {o: o.data for o in objects}
    for obj in objects:
        modifier = obj.modifiers.get(K.DECAL_OFFSET_MODIFIER_NAME)
        group = obj.vertex_groups.get(modifier.vertex_group) if modifier is not None else None
        chain = ",".join(str(items.setdefault(item, len(items))) for item in C._items(obj)) or "-"
        dump.line(
            "object", meshes[obj.data], "".join(hex32(v) for row in obj.matrix_world for v in row), hex32(F._decal_lift(obj)),
            -1 if group is None else group.index, int(not obj.get(K.PROP_HOLO_VOLUME_ID)), chain,
            ",".join(str(int(i)) for i in obj.data.get(K.PROP_DECAL_FOREIGN_HOST_SLOTS, [])) or "-",
            " ".join(materials.slot(s.material) for s in obj.material_slots), "#", obj.name,
        )

    def across(tree, owners, obj, number, faces, light=None):
        out = real["_faces_across_others"](tree, owners, obj, number, faces, light)
        if out:
            log.append(["round", number, 0, *(f"{f}:{','.join(map(str, sorted(others)))}:{hex64(band)}" for f, (others, band) in out.items())])
        return out

    def cut(*args):
        cuts = real["cut_at_foreign_borders"](*args)
        log[-1][2] = cuts
        return cuts

    def over(tree, owners, obj, number, *args):
        out = real["_faces_over_others"](tree, owners, obj, number, *args)
        if out:
            log.append(["over", number, *(f"{face}:{other}:{triangle}" for face, (other, triangle) in out.items())])
        return out

    def hidden(self, number, *args):
        out = real_hidden(self, number, *args)
        if out:
            log.append(["hidden", number, *sorted(out)])
        return out

    def clear(imp, obj, *args):
        old = [p.material_index for p in obj.data.polygons]
        real["_clear_over_lights"](imp, obj, *args)
        moved = [f"{p.index}:{p.material_index}" for p in obj.data.polygons if p.material_index != old[p.index]]
        if moved:
            log.append(["clear", number_of[obj], *moved])

    def clone(imp, decal, host):
        out = real_clone(imp, decal, host)
        decal = imp._decal_host_variant_base_material(decal)
        if out is None:
            refused.append(f"{materials.number(decal)}:{materials.number(host)}")
        else:
            made[out.name] = (decal.name, host.name)
        return out

    def read_map(path):
        image = bpy.data.images.load(path, check_existing=False)
        image.alpha_mode = "CHANNEL_PACKED"
        width, height = image.size
        pixels = np.empty(width * height * image.channels, np.float32)
        image.pixels.foreach_get(pixels)
        alpha = pixels.reshape(height, width, -1)[..., 3] if image.channels == 4 else None
        bpy.data.images.remove(image)
        maps[path] = (width, height, None if alpha is None else alpha)
        return real_map(path)

    F._faces_across_others, F.cut_at_foreign_borders, F._faces_over_others, F._clear_over_lights = across, cut, over, clear
    binding.ensure_relief_pom_host_clone, C.Covers.hidden_faces, C._read_map = clone, hidden, read_map
    start = time.time()
    try:
        bound = real["bind_relief_pom_foreign_hosts"](importer, root)
    finally:
        for name, value in real.items():
            if name != "bind_relief_pom_foreign_hosts":
                setattr(F, name, value)
        binding.ensure_relief_pom_host_clone, C.Covers.hidden_faces, C._read_map = real_clone, real_hidden, real_map
    seconds = time.time() - start

    for words in log:
        dump.line(*words)
    dump.line("refused", *sorted(set(refused)))
    changed = 0
    touched = {int(words[1]) for words in log}
    for n, obj in enumerate(objects):
        if n in touched or obj.data is not before[obj]:
            changed += 1
            dump.mesh(f"after{n}", obj.data)
            dump.line("after", n, " ".join(materials.slot(s.material) for s in obj.material_slots))
    map_numbers = {path: number for number, path in enumerate(maps)}
    for path, (width, height, alpha) in maps.items():
        dump.line("map", width, height, "-" if alpha is None else dump.array(alpha.astype("<f4")), "#", os.path.basename(path))
    for material in materials.all:  # complete only now: a refused pair can name a new one
        raw = material.get(K.PROP_SUBMATERIAL_JSON)
        payload = json.loads(raw) if isinstance(raw, str) and raw.strip() else {}
        kind = C.cover_kind(payload)
        glows = kind == "decal" and str(payload.get("shader_family", "")).strip() == "Illum" and C._glows(payload)
        path = C.alpha_map_path(payload)
        path = None if path is None else importer.package.resolve_path(path)
        dump.line(
            "material", int(bool(importer._material_is_mesh_decal_host_candidate(material))),
            {None: "-", "opaque": "o", "blended": "b"}[L._light(raw or "{}")], int(bool(importer._relief_pom_multiplies_host(material))),
            "g" if glows else {None: "-", "light": "l", "marking": "m", "decal": "d"}[kind],
            "-" if path is None else map_numbers.get(str(path), "?"), "#", material.name,
        )
    dump.line("bound", bound)
    print("NP", "pass", len(objects), "objects, cuts", sum(w[2] for w in log if w[0] == "round"), "over", sum(len(w) - 2 for w in log if w[0] == "over"),
          "hidden", sum(len(w) - 2 for w in log if w[0] == "hidden"), "clear", sum(len(w) - 2 for w in log if w[0] == "clear"),
          "bound", bound, "changed", changed, "slots", sum(len(o.material_slots) for o in objects), "seconds", round(seconds, 1))
    if own:
        dump.close()
    return bound


if use == "probes":
    dump = Dump(rest[0])
    F.bind_relief_pom_foreign_hosts = lambda importer, root: bind(importer, root, dump=dump)
    tests = f"{repo}/blender_addon/tests"
    scratch = rest[0] + ".probe.json"
    for name, *mode in (("foreign",), ("foreign_cut",), ("foreign_cut", "two_hosts"), ("foreign_cut", "dive"), ("foreign_cut", "strip_end")):
        bpy.ops.wm.read_factory_settings(use_empty=True)
        made.clear()
        binding.ensure_relief_pom_host_clone = real_clone
        sys.argv = ["blender", "--", scratch, *mode]
        source = f"{tests}/relief_pom_host_{name}_blender_probe.py"

        # A probe puts its own clone builder into the binding module: record around that one.
        def record(importer, root):
            global real_clone
            if binding.ensure_relief_pom_host_clone.__name__ != "clone":
                real_clone = binding.ensure_relief_pom_host_clone
            return bind(importer, root, dump=dump)

        F.bind_relief_pom_foreign_hosts = record
        runpy.run_path(source)
    os.remove(scratch)
    dump.close()
else:
    import starbreaker_addon
    from starbreaker_addon.runtime import package_ops

    def wear(root, paint_id):
        """Give the objects the look of a paint and empty slots, so that the load builds that paint on the
        meshes of the export. (A swap from the paint table does not run the pass on every version.)"""
        from starbreaker_addon.runtime import paint_table
        from starbreaker_addon.runtime.paint_build import object_look

        paint = next(p for p in paint_table.paint_list(root) if p.id == paint_id)
        package = package_ops._load_package_from_root(root)
        for i, old in enumerate([m for m in bpy.data.materials if m.get(K.PROP_MATERIAL_WRITER)]):
            name, submaterial = old.name, json.loads(old[K.PROP_SUBMATERIAL_JSON])["submaterial_name"]
            old.name = "old"
            empty = bpy.data.materials.new(f"{name.partition(':')[0]}_mtl_{submaterial}_0{i}")
            if empty.node_tree:
                empty.node_tree.nodes.clear()
            old.user_remap(empty)
        table = (K.PROP_PACKAGE_READY, K.PROP_PAINTS, K.PROP_ACTIVE_PAINT, K.PROP_PAINT_REGISTRY, K.PROP_PALETTE_SCOPE_MAP)
        for obj in bpy.data.objects:
            for key in [k for k in obj.keys() if k in table or k.startswith(K.PROP_PAINT_SLOTS_PREFIX)]:
                del obj[key]
        for obj in bpy.data.objects:
            if obj.type == "MESH" and obj.get(K.PROP_MATERIAL_SIDECAR):
                look = object_look(package, paint, obj)
                obj[K.PROP_MATERIAL_SIDECAR] = look.sidecar
                if look.palette_id:
                    obj[K.PROP_PALETTE_ID] = look.palette_id
                elif K.PROP_PALETTE_ID in obj:
                    del obj[K.PROP_PALETTE_ID]
        if paint_id in package.palettes:
            root[K.PROP_PALETTE_ID] = paint_id

    folder, *scenes = rest
    paints = []
    while scenes[0] == "--paint":
        paints.append(scenes[1])
        scenes = scenes[2:]
    for scene, paint in [(scene, paint) for scene in scenes for paint in paints or [None]]:
        name = scene.split("/export/")[1].split("/")[0] + (f"--{paint.rpartition('/')[2]}" if paint else "")
        print("NP", name)
        bpy.ops.wm.open_mainfile(filepath=scene)
        made.clear()
        starbreaker_addon.register()
        record = lambda importer, root: bind(importer, root, path=f"{folder}/{name}")
        B.bind_relief_pom_foreign_hosts = record
        for root in [o for o in bpy.data.objects if o.get(K.PROP_PACKAGE_ROOT)]:
            if paint:
                wear(root, paint)
            package_ops.refresh_materials_for_package_root(bpy.context, root, only_unloaded=True)
        B.bind_relief_pom_foreign_hosts = real["bind_relief_pom_foreign_hosts"]
        starbreaker_addon.unregister()
