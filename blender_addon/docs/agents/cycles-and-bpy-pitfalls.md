# Cycles and bpy pitfalls

Blender API and Cycles behaviour that cost real time. Moved from `blender_addon/AGENTS.md` (WOR-2068); paths are relative to `blender_addon/` unless they start with `../`.

- Cycles treats an empty light-link receiver collection as unrestricted. Add an Empty to
  a receiver set that has no geometry to suppress its lamps (WOR-1863).
- Cycles allows 64 receiver collections and 64 light sets per scene (all packages together; a
  set = one distinct membership of an object, the default set included, so 63 one-mesh rooms fit).
  Past it Cycles prints `Maximum number of light linking ... exceeded` and drops links: those
  lamps light everything. The Empty of an empty room counts too. `runtime/light_link_budget.py`
  keeps the area pass within it (WOR-1892). Shadow links have the same limits. The exporter
  counts its own file only: an append and a paint change count the scene (`runtime/paint_lamps.py`, WOR-4057).
- Cycles Light Path (5.3, WOR-1828): `Transparent Depth` counts every transparent pass of the whole
  path (not reset at a diffuse/glossy bounce), so it is no "first hit" test for a later ray; a
  transparent pass keeps the ray origin, so `Ray Length` at the next hit is from the last scatter.
- `Material.use_transparent_shadow` is on for a new material (4.2 and 5.3) and the Rust `.blend`
  writer sets it, so shadow rays run the shader. EEVEE draws shadows from the light, so
  `Backfacing` on a shadow ray is the reverse of Cycles (point to light); EEVEE culls the
  light's back faces with `use_backface_culling_shadow` (Cycles ignores it) (WOR-2445).
  To tell the engines apart in a node tree on a shadow ray: `Ray Depth` is 0 in EEVEE's shadow
  pass and 1 or more in Cycles (Blender 5.3.1). `Ray Length` and `Incoming . True Normal` do not
  tell them apart (WOR-2450).
- Blender keeps 63 characters of a node label and cuts the rest silently; put long text in a custom property.
- `Object.matrix_local` reads back from `matrix_world`: on a new object (no depsgraph update yet)
  the value just set is not returned. Keep the matrix you set; do not read it back.
- Cycles refuses a shader past its SVM stack (255 slots): the log says `out of SVM stack space,
  shader "<name>" too big` and the material renders black. Values shared by several chains into
  one closure stay on the stack, so a chain of N projectors costs O(N) (WOR-1623; why
  projected decals draw on decal meshes, WOR-1630). Grep a render log for it before you trust a black surface.
  Two causes (WOR-4053): a Separate XYZ with a free output never gives its place back, so read one
  component with a dot product (`../crates/starbreaker-nodes/src/emit/axes.rs`); and a node runs as soon as it can, so
  each projector waits for the normal below it (the "wait" node in `../crates/starbreaker-nodes/src/projector.rs`).
- Cycles ends a ray black after `transparent_max_bounces` transparent passes (default 8). Hair
  cards stack up to ~80 deep, so a beard showed hard black strand shapes (WOR-2059). The exporter
  and an append set Cycles' maximum, 1024 (`runtime/transparent_depth.py`); a probe that
  builds its own scene must set it too.
- If Cycles drops images or the linker fails with a very large file-descriptor limit,
  lower `ulimit -n` in the probe shell (WOR-683); check image-load errors before trusting a render.
- Hair and skin packed-alpha images need a separate datablock from shared decal images:
  never change the alpha mode of a shared image.

- Node tree build cost (Blender 5.3, measured in WOR-828): each `interface.new_socket`, `node_groups.new`
  and `ID.copy` updates the whole file (about 1 ms in a ship). Each `links.new`, `nodes.new` and node
  property set updates the whole tree (cost grows with its node count). `verify_limits=False` does not
  help, and a link to the empty socket of a Group Input does not make an interface socket from Python.
  A node group
  with 0 users is not saved. A node or link change also costs time in proportion to the node trees in
  the file (0.07 ms at 2,000 materials, 1.2 ms at 7,000; `ID.copy` stays ~0.7 ms): when a run makes
  thousands of materials, do the node edits first and copy last (WOR-1630).
- Never key a cache by `id(record)` unless the cache keeps the record: a freed record gives its
  id to a new one (a translated material was built from another material's graph).
- `Mesh.materials.clear()` also deletes the face attribute `material_index` (all faces fall to
  slot 0). To strip materials, remove them from `bpy.data.materials` and keep the slots.
- With a .blend open, `bpy.data.images.load(abs_path)` stays absolute when saved. Files for
  another user (the owner cannot read the agent's home folder, `~`) need relative image paths and a relative
  `starbreaker_scene_path`: see `make_paths_relative` in `tests/shader_graph_bench.py`.
- `save_pre` handlers get the target path as first argument; `bpy.data.filepath` is still the
  old path. A package `.blend` saved out of its package folder records `starbreaker_export_root`
  there; an unanchored relative scene path outside its package folder is refused (WOR-1338).
- An append (menu, drag, `libraries.load`) runs `blend_import_post` with the source file of each item,
  also of an object that came in as part of a collection. The add-on records `starbreaker_export_root` there
  (WOR-4080). A script that appends before the add-on is registered gets no record.
- VIEW_3D `Region.active_panel_category` is read-only (`AttributeError`) while the sidebar has
  not drawn yet: it reads `UNSUPPORTED` (Blender 5.3.1, WOR-1480). Set it only after the first
  draw; the load-post path retries from a short deferred timer.
- A package `scene.blend` links its meshes by `//../../Data/...` paths. Save a copy elsewhere with
  `save_as_mainfile(relative_remap=True)`, or the copy opens with no ship meshes (WOR-1320).
- Python can edit a mesh linked from a library (face `material_index`, `data.materials`), but the
  edit is not saved: the file reads the mesh from its library again (WOR-1367). Change the
  object-level slot material instead (`slot.link = "OBJECT"`); a local mesh copy makes the saved
  file several times larger (WOR-2511: 99.5 MB vs 16.7 MB for the Aurora Mk2). A headless check
  must reopen the saved file.
- A saved package `.blend` is large: the translated node groups (Aurora Mk2: 2,813 groups,
  ~280 MB). Blender saves an opened file compressed only when `FileGlobal.fileflags` has
  `G_FILE_COMPRESS`; the exporter sets it (629 -> 88 MB). `save_as_mainfile()` with no
  `compress` keeps the file's flag; no image is packed (WOR-2491).
- Blender 5.3 `FunctionNodeCompare` has only the inputs of its data type: INT `A`/`B` are `inputs[0]`/`[1]`.
  So has 5.2. Up to 5.1, `inputs[0]`/`[1]` are the disabled float pair: a link there does nothing and INT compares 0 == 0.
  Use `inputs["A"]`/`["B"]`, which give the enabled pair in all of them (WOR-3859).
- An append (`libraries.load(link=False)`), `ID.make_local()` and `ID.user_remap()` go through all blocks of the
  scene for each block: 5 to 15 ms each with about 500 node groups. For many blocks, link the file, `ID.copy()`
  what you need (about 1 ms), set the pointers in the copies and remove the links with one `batch_remove`. A copy
  gets a `.001` name: rename it after the remove (`importer/shared_groups.py`, `load_shared`, WOR-4002).
  For a whole ship none of this is fast (WOR-4575, Blender 5.3.1, ARGO MPUV with 2,829 blocks, texture step 4): append 56 s,
  `object.make_local(type="ALL")` 54 s, link 2.8 s, copy of all blocks 1 s, but then 22,500 image pointers at 2.3 ms and
  12,900 `node_tree` pointers at 1.5 ms. The Avenger Titan takes 200 s to append. `user_remap` does not change linked users.
  Opening the file takes seconds: `character/ship_reopen.py` opens the new file and appends the few things of the user
  (MPUV 4.8 s, Titan 8.2 s). Blender replaces the names in the lists of `libraries.load` by the blocks: give it a copy
  of your list. An append takes the fake user of a block away. After `wm.open_mainfile` in a timer, Blender marks the file
  as not changed when the timer ends: push an undo step from a later timer, or it closes with no question.
- `tree.interface.clear()` on a group in use removes its sockets and every link of every group node
  that uses it (WOR-2168: a version bump left a saved ship black).
- Cycles random-walk subsurface scatters only inside the object a walk starts in: where two
  objects meet (head and body), walks end at the cut and a dark line shows (Burley only fades it).
  `importer/skin_medium.py` joins the skin meshes of one armature at render time (WOR-2292).
- Skin uses `RANDOM_WALK_SKIN`, not `RANDOM_WALK`: with a red-heavy radius the plain walk loses
  red through thin parts (eyelids), which turn cyan-green with a red halo next to them (WOR-2363).
- Geometry Nodes Object Info takes the materials of the source's mesh data, not the object-linked
  slot overrides; Set Material per slot restores them. Each Set Material changes `material_index`,
  so store the original index in an attribute first and select on that (WOR-2292).
- Join Geometry's multi-input lists links newest first: link the host's Group Input last to keep
  its faces (and slot indices 0..N-1) first in the joined mesh (WOR-2292).
- Blender 4.2+ (Cycles and EEVEE) runs the material shader on shadow rays only when
  `Material.use_transparent_shadow` is on; `shadow_method` is gone. A new material has it on
  (checked in 5.3.1), so do not set it: turning it off makes the Shadowless Wrapper, glass and
  alpha cut-outs shadow as opaque (WOR-2442).
- A mesh decal floats a little above its host. At a grazing view the host's reflection rays hit
  the decal's underside and draw a dark band beside the letters. That is not a shadow: the
  Shadowless Wrapper also passes bounce rays on the decal's back face (WOR-2487).
- A Rendered viewport keeps its own copy of the scene on the GPU; `bpy.ops.render.render()`
  from an operator loads a second one (Aurora Mk2: +2.2 GB each, a 12 GB card ran out). Setting
  the view's `shading.type` away from `RENDERED` frees its copy at once; set it back afterwards
  (`runtime/view_exposure.meter_render`, WOR-2602). Each F12 render without
  `render.use_persistent_data` syncs the whole scene again (~3 s on Aurora); with it a repeat
  render is ~0.02 s and still reads a changed scene property through a `VIEW_LAYER` Attribute node.
- A list of numbers in a custom property reads back as an `IDPropertyArray`: it has `__len__` and `to_list`,
  but `hasattr(value, "__iter__")` is False. Test for `to_list` (WOR-3618: the ready-file check missed them all).
- `libraries.load` refuses the path of the open file ("Cannot load from the current blend file"), also when another program wrote
  a new file there. `scene_import.loadable` gives a second name for it (WOR-4574).
- An appended armature has `pose` `None` until `view_layer.update()`.
- `temp_override(window=w, scene=s, view_layer=s.view_layers[0])` ignores `scene` when `w` shows another one: the context has the
  scene of `w` with the view layer of `s`, and the next `view_layer.update()` or `evaluated_depsgraph_get()` ends Blender
  (signal 11, 5.3.1). Use two overrides, the window outside and the scene inside: `with work_in(context, scene)` in
  `character/panel.py` (WOR-4575).
