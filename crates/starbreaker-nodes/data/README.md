# Node data of Blender 5.1

`src/data.rs` reads these files. **Never edit them by hand** (one field excepted, below).

- `fixed_groups.json`: each node group that does not depend on a material (`SB To Principled <type>`,
  `SB Projected Decal`, `SB_MissingData` and so on), with its nodes, settings, sockets and links.
- `node_catalogue.json`: a new node of each type that a material or a modifier uses, as Blender makes it.
- `mesh_objects.json`: the meshes of the fog volumes and of the radar hologram card, and the fields of a new
  object and a new mesh.
- `view_objects.json`: the fields of a new camera, a new sun lamp and their objects, for the scene of a planet.
  `blender_addon/scripts/view_object_data.py` records it; it needs no tag.
- `compositor_nodes.json`: a new node of each type of the compositor that the display of a planet scene uses (`src/display.rs`), in the form of
  `node_catalogue.json`. `blender_addon/scripts/compositor_node_data.py` records it; it needs no tag. Recorded with Blender 5.3: the file is the only one here that is not from 5.1.

`blender_addon/scripts/dump_node_data.py` recorded the first three with Blender 5.1, from the material code that the add-on had
at the git tag `last-material-builder`. The header of that script has the format; `mesh_object_data.py` beside it makes
the third file. The later add-on has neither. To read them:

    git show last-material-builder:blender_addon/scripts/dump_node_data.py

To record the files again, use a worktree of the tag. The script writes into the worktree, or into the folder after `--`:

    git worktree add <folder> last-material-builder
    cd <folder>
    git apply <this folder>/last-material-builder.patch
    <blender 5.1> -b --factory-startup --python-exit-code 1 --python blender_addon/scripts/dump_node_data.py -- <out folder>

`last-material-builder.patch` holds each change to that code since the tag. To change a group, apply it, change the code
in that worktree, record again and write the patch again (`git diff > <this folder>/last-material-builder.patch`).

The code at the tag does not name `GeometryNodeGeometryToInstance`, `GeometryNodeMeshIcoSphere` and `ShaderNodeObjectInfo` (WOR-5019). The same script recorded them with
Blender 5.1.2: give these names to its `build_catalogue_trees`, and add them again after a new recording.

One field is edited by hand: `emitter_version` in `node_catalogue.json`. Give it a new number when the Rust code makes
other nodes for the same graph, and keep that number when you record again. It is 6 since WOR-4109.

## Where the numbers come from

The constants of that code (`runtime/constants.py` at the tag) and the source of each value. The numbers of the first
table are in `fixed_groups.json`; `F0` is the reflectance at normal incidence.

| Name | Value | What it is | Source |
| --- | --- | --- | --- |
| `TO_PRINCIPLED_F0_MIN`, `_MAX` | 1e-4, 0.99 | limits of F0, so that the index of refraction is finite | own choice, not game data |
| `HAIR_FRESNEL_F0` | 0.045 | F0 of the hair reflection lobe | engine shader, `Hair_F` (WOR-2101) |
| `HAIR_REFLECTANCE_DECODE` | 2 | `ZPassPS` stores half the reflectance, `DeferredShadingHairCS` doubles it; F0 of the lobe is 0.045 * 2 * reflectance | engine shader (WOR-2101) |
| `TO_PRINCIPLED_GLASS_IOR` | 1.0 | no bend: the pane is a slab, and the view leaves it in the direction it came. Left out: the shift by `Thickness`, the bend by `Curvature` and the normal map | engine shader, `CalculateRefraction` (WOR-3473) |
| `TO_PRINCIPLED_COAT_ROUGHNESS` | 0 | the coat is a mirror reflection of the probe at level 0 | engine shader, `MergedTiledShading` |
| `TO_PRINCIPLED_COAT_IOR` | about 1.33 | the index of refraction for F0 0.02: (1 + sqrt(0.02)) / (1 - sqrt(0.02)) | engine shader, `MergedTiledShading` |
| `ENV_FRESNEL_DIELECTRIC_F0` | 0.02 | F0 of the coat, and the divisor of mean(F0) in the environment Fresnel | engine shader, `EnvProbeGGXApprox` (WOR-2441) |
| `ENV_FRESNEL_ROUGH_DIVISOR`, `ENV_FRESNEL_GLOSS_DIVISOR_SLOPE` | 40, 39 | the mix factor F / (40 - 39 * gloss), with F = saturate(1 - NdotV)^5 | engine shader, `EnvProbeGGXApprox` (WOR-2441) |
| `PRINCIPLED_NEUTRAL_SPECULAR_LEVEL` | 0.5 | "Specular IOR Level" that leaves the specular as it is; 0 in Game match | Blender (WOR-2092) |
| `SKIN_SUBSURFACE_METHOD` | `RANDOM_WALK_SKIN` | plain Random Walk makes thin eyelids cyan-green, with a red halo beside them | render check (WOR-2363) |
| `SKIN_SUBSURFACE_WEIGHT`, `_RADIUS`, `_SCALE` | 1; 1, 0.35, 0.2; 0.004 m | the subsurface of skin and eyes; red goes furthest | own choice: Blender has no equal of the engine's screen-space skin |
| `SKIN_TRANSMITTANCE_SCALE_GAIN` | 4 | widens the subsurface in thin regions; the transmittance is `TexSlot12.r * TranslucencyMultiplier * 0.25` | `HumanSkin_V2` shader for the 0.25 |
| `DECAL_CARD_RAY_LENGTH` | 10000 m | reach of the ray behind a decal card: longer than any ship | own choice, not game data |

These numbers are in the Rust code:

| Name | Value | What it is | Source |
| --- | --- | --- | --- |
| `PROJECTOR_COMPOSE_LIMIT` | 16 | most projectors in one decal material. More fill the Cycles SVM stack (255 slots), and the material is black. 22 compiled and 30 did not on the New Babbage hangar walls, which need 13 | measured in Blender 5.3.1 (WOR-1623, WOR-1630) |
| `PROJECTOR_DECAL_LIFT` | 0.001 m | lift of a decal mesh for each draw layer: far above float precision, small next to relief | own choice, not game data (WOR-1630) |
| `RAISED_SHEET_GAP_M` | 0.0005 to 0.012 m | height of a raised sheet above the surface below | measured on 80 ships (WOR-3312, WOR-3324) |
| `RAISED_SHEET_MIN_COVER` | 0.9 | share of the sheet that must lie over that surface | the same count (WOR-3324) |
| `RAISED_SHEET_MIN_AREA_M2`, `_MAX_TRIANGLES` | 0.005, 600 | a smaller piece shows no line, a more detailed one is a part | the same count (WOR-3324) |
| `SEGMENTS`, `RINGS` | 256, 128 | faces of the sphere of a planet: its outline is less than 0.05 pixels off in a picture of 1080 lines | own choice, not game data (WOR-4650) |
| `ENV_PROBE_EQUIRECT_SIZE` | 64 x 32 | image of a probe for diffuse rays: they need only its integral, and a small image has less noise | own choice |
