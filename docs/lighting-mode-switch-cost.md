# Why the lighting mode switch is slow on a big ship

**Result (WOR-4084, 29 Dec 2026), measured on the Polaris:** the slowest step to Realistic is the shadow rays of the
lamps, the slowest step to Game match is the camera fade of the lamps. Both are true for the old and the new code.
Paths under `runtime/` are in `blender_addon/starbreaker_addon/`, at `3cea03307`. Blender paths are in the 5.1 source.

## Measured before (WOR-4074, busy machine, one run each)

| | Valkyrie | Polaris | Ratio |
|---|---|---|---|
| Realistic to Game match | 29.2 s | 267.7 s | 9.2 |
| Game match to Realistic | 36.8 s | 884.9 s | 24 |
| of that, the full glow calculation (timed apart) | 18.9 s | 69.5 s | 3.7 |
| Game match to Realistic, without the glow | about 18 s | about 815 s | about 45 |
| Objects in `scene.blend` | 3,802 | 17,935 | 4.7 |
| Lamps | 345 | 2,044 | 5.9 |
| Shader nodes | 128,759 | 235,000 | 1.8 |
| Lamps with `shadow_casting` false (Game match report) | 289 | 1,764 | 6.1 |

## Measured step by step, Polaris, old and new code

Seconds on the clock, with the CPU seconds of Blender's main thread in brackets.

| Step | To Game match, old | To Game match, new | To Realistic, old | To Realistic, new |
|---|---|---|---|---|
| **Whole switch** | **282 (263)** | **161 (158)** | **814 (743)** | **677 (640)** |
| Shadow rays of the lamps (51,192 rays) | - | - | **600 (569)** | **533 (515)** |
| Children of the anchors | - | - | 32 (30) | 29 (28) |
| Camera fade of the lamps (2,044 calls) | **144 (134)** | **146 (145)** | - | - |
| Environment probes | 66 (58) | 3 (3) | 39 (29) | 18 (16) |
| Fog volumes | 65 (63) | 2 (2) | 24 (16) | 7 (3) |
| Glow calculation | 0.1 (0.1) | 0.2 (0.2) | 103 (85) | 72 (61) |

- **To Realistic**, the rays take 74% of the time in the old code and 79% in the new code.
- **To Game match**, the camera fade takes 51% in the old code and 91% in the new code. The fade itself did not change:
  the new code, on the new export, saves its two minutes in the probes and the fog.

How it was measured, and what limits it:

- Old: `feature/shaders` (`a182987eb`) on an export of the old kind, 135,211 shader nodes. New: `b05f7d9ef` on a finished
  export, 235,045 shader nodes. Both have 17,935 objects and 2,044 lamps.
- One run each, and the machine was not quiet (load 11 to 25). The CPU column shows that waiting explains only a small
  part. The ray loop is the same code and sends the same number in both, so its 10% difference is most likely noise.
- `cProfile` was on and adds some time.
- The new export was made before the package got its `material_version`. The script set it in memory, after a check
  that every material with a version number has the right one. Without it the add-on treats the package as an old export.
- WOR-4174 changed `lamp_blockers.py` after `b05f7d9ef`. It sends the same rays and adds a second search where a ray meets
  a mesh that throws no shadow. That extra work is not in these times.

## To Realistic: the shadow rays of the lamps

`runtime/importer/lamp_blockers.py:53-55` sends 27 rays from each lamp that casts no shadow in the game.

- Blender keeps no index of the scene. `Scene.ray_cast` goes through every object for every ray
  (`transform_snap_object.cc:504`).
- The first box test ignores the 2 cm limit of the ray (`transform_snap_object_mesh.cc:113`), so each mesh along the
  endless line gets a search tree and a search.
- Polaris: 1,896 lamps x 27 = 51,192 rays (counted in the run) x 17,935 objects = 918 million object tests, so about
  0.6 us for each test.
- From the Game match report (1,764 and 289 lamps), lamps x objects predicts 29 times the time of the Valkyrie.
  WOR-4074 saw about 45 times, on a noisy machine. The steps of the Valkyrie are not timed.

Smaller costs in the same direction:

- `lamp_blockers.py:25`: `anchor.children` reads every object of the file, once for each lamp with a brush link.
  It grows in the same way as the rays, but the profile shows only about 30 s.
- `runtime/importer/environment_probes.py:159-161` removes 104 boxes and their meshes one at a time. Each removal looks
  for users in the whole file (`lib_id_delete.cc:335`).
- `runtime/lighting_mode.py:86`: the glow calculation, about 70 s.

## To Game match: the camera fade of the lamps

**Fixed in WOR-4444 (29 Dec 2026).** Polaris, 2,044 lamps, 1,661 with a fade, add-on at `ec78708f6` plus the fix:

| `apply_camera_fade`, all lamps | Clock (CPU), seconds |
|---|---|
| Old code, a rebuild of every fade | 159 (153) |
| New code, first switch after the file is opened: the export has no fade, so it is built | 25 (25) and 35 (33), two runs |
| New code, a later switch: the fade is kept | 0.15 (0.15) |

The cause below is now measured, on the M50 (33,429 nodes): an edit away from the output takes 0.03 to 0.05 ms, the link
to the output 0.4 ms, and any edit after the driver is there 0.35 ms. A new node name takes 0.16 ms. So the build now
sets the output link and then the driver last. The rest of this section describes the code before the fix.

`runtime/importer/area_lights.py:213` calls `apply_camera_fade` for each lamp. It removes the fade nodes and builds them
again at every switch (`runtime/lamp_camera_fade.py:136-166`).

- After each edit of a node tree Blender checks if the output changed. For a tree with a driver such as ours the answer
  is always yes (`node_tree_update.cc:1554-1566`).
- Then it reads all nodes of all trees in the file to find the users of that tree (`node_tree_update.cc:240-264`, called
  at `:442`).
- The driver is added first (`lamp_camera_fade.py:147`), so nearly every later edit costs such a scan: roughly 15 to 25
  for each lamp. The scene file has 1,726 lights with a fade on the Polaris.
- Lamps x nodes predicts a ratio of 11 (all lamps) or 7.5 (lights with a fade). WOR-4074 saw 9.2 for the whole switch.
- **The step is certain, this explanation is not.** The old run had 135,211 nodes and the new run 235,045 (1.7 times),
  but the fade took nearly the same time (CPU 134 s and 145 s). So the time does not grow with the number of nodes
  alone. The number of materials (6,171 and 7,130) fits better. Check this before a fix that depends on it.

## Ideas for the fix, which is a task of its own

- **Rays:** test only meshes whose world box is within 2 cm of the lamp, and read the children of each anchor once.
  WOR-4174 already has such a box search (`_shadow_meshes`, `_near`), but only for rays that meet a mesh without a shadow.
- **Rays, other way:** the exporter already writes these blocker sets (`blend_assembly/lamp_blockers.rs`). Check if the
  add-on can use them again instead of a new search. A user can move meshes after the import, so this needs care.
- **Fade:** done in WOR-4444, see above.
