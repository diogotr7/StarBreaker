# Decomposed Export Contract

The decomposed export (`--kind decomposed`) writes a reusable shared-root
package at a caller-selected export directory. The writer is
`crates/starbreaker-3d/src/decomposed.rs`; the Blender addon reads it through
`blender_addon/starbreaker_addon/manifest.py`.

Within that export root:

- `Packages/<package name>/scene.json` describes the root entity, child attachments, interior placements, light definitions, and shared asset references. The package name is the cleaned entity label plus `_LOD<n>_TEX<m>` (e.g. `RSI Aurora Mk2_LOD0_TEX0`).
- `Packages/<package name>/palettes.json` contains shared palette identities that scene instances reference by `palette_id`.
- `Packages/<package name>/liveries.json` groups scene and material usage by shared palette identity.
- `Packages/<package name>/paints.json` (only when the entity has paint variants) lists the paints of the entity (see [Paint List](#paint-list)). The addon treats it as optional.
- `Packages/<package name>/animations/<clip>.json` holds per-clip animation bodies (see [Animation Records](#animation-records)).
- `Packages/<package name>/weapon_assembly_diagnostics.json` is written only for FPS weapon assemblies that produced diagnostics.
- `Packages/<package name>/shader_graphs.json` and `Data/ShaderGraphs/...` are written only with the shader graph option (see [Shader Graphs](#shader-graphs)).
- `Data/...` contains reusable mesh assets, material sidecars, and exported textures using canonical P4k-style paths rooted at `Data/`. An engine asset that a material names (`engineassets/...`) is in the game data at `Engine/EngineAssets/...`; it is exported, and named in `source_path`, at `Data/Engine/EngineAssets/...`. Mesh assets are `.glb` with the Glb format and `.blend` with the Blend format (`mesh_asset_extension`); the Blend format also writes `Packages/<package name>/scene.blend`, which links the mesh `.blend` files. The scene of each `.blend` has the render views `left` and `right` of a new Blender file: without them Blender 5.3.1 crashes when the compositor of a 3D view reads an image (WOR-5033).
- exporting another ship to the same root reuses matching `Data/...` assets instead of duplicating category-specific copies.

## Scene Manifest

### Glb format

Callers requesting `ExportKind::Decomposed` with `ExportFormat::Glb` now receive
a GLB package with `scene.json`, rather than passing through native Blend
assembly and receiving `scene.blend`. The `__child` mesh rewrite step belongs
to Blend assembly and is Blend-only. The decomposed mesh writer explicitly
sets `GlbOptions.preserve_material_slots`; the behavior does not depend on the
free-form export-kind metadata label. Bundled callers leave that option false.

### GLB mesh assets

The entity CLI accepts `--kind decomposed --format glb|blend`. Socpak packages (`socpak export --kind decomposed`) accept the same formats (GLB through the shared decomposed
exporter, as for entities); `--dds` writes the game's DDS blocks (`TextureContainer::Dds`) instead of PNG. Decomposed
exports default to `blend`; bundled exports continue to use GLB. GLB packages
contain actual per-mesh GLBs and a JSON scene manifest, without `scene.blend`.
The validator accepts both formats and parses GLB mesh payloads structurally.

Decomposed GLB materials are named `<mtl stem>_<submaterial name>_<NN>`, with
`NN` a minimum two-digit decimal index. A primitive's material index `i` is the
array position `submaterials[i]` in its material sidecar, not that entry's
`index` field (which retains the original source slot before hide filtering).
Each mesh retains all sidecar slots through its highest referenced slot;
unused slots within that range are material entries without primitives.
Trailing unused slots are omitted. Meshes sharing a sidecar therefore use the
same material index space. Bundled GLB material naming/deduplication is unchanged.

For the LIVE 4.10.2 Gladius fixture at LOD 1 / mip 2, the root has 274 nodes,
89 meshes and 27 GLB materials: its shared sidecar has 28 slots, and the highest
referenced slot is 26. The package has 45 non-empty mesh GLBs, 23 material
sidecars, 366 PNGs and 63 animation sidecars.

### Missing loadout classes

Every export applies the built-in repairs in
`crates/starbreaker-datacore/data/loadout_repairs.json`: a surviving class for a
class that the game data no longer has, and an item for a hull port that the
loadout does not name. An entry that the archive does not need, or whose
replacement is absent, is skipped and logged.

`--loadout-aliases` overrides the built-in entries for the same class or port.
`entity export --loadout-aliases <file.json>` accepts an object with
`archive_build_id`, `entity` (the full DataCore record name), and an
`aliases` array. Use the selected P4K directory ID (`directory-sha256:…`)
for `archive_build_id`. A scope mismatch reports the expected ID.
Each entry supplies `missing_class` and `surviving_class`
as short DataCore class names. An optional `geometry_path` gives the full
archive path of a `.cga`, `.cgf` or `.skin` mesh present in the selected P4K.
The alias keeps the parent loadout's port and nested entries.

An optional `additions` array attaches an item to a hull port that the entity's
loadout does not name. Each entry supplies `port` (the hull node name), `class`
(a short DataCore class name, not the entity itself) and `evidence` (why the item belongs there). An
addition is inferred, not game data: a port that the loadout fills keeps the
loadout's item. With `"replace": true` the entry takes that port instead: the
loadout's item goes, with everything on it, and the new item brings its own default
loadout. No built-in entry does this. A built-in addition that would close a loop with these entries is
left out with a warning. Keep the JSON with the export command to reproduce the package.

### Skybox world

Packages can carry a `world` object in `scene.json`. A decomposed
`socpak export` of a Skybox OC produces a package with this world and no
geometry. A decomposed `entity export --world <skybox socpak>` attaches the
world to an entity package. Both commands use the selected Skybox OC's
placement in its system container. `scripts/export_ship.sh` accepts the same
`--world` argument.

| Key | Value |
| --- | --- |
| `kind` | `"skybox"` |
| `environment` | Export-root-relative path under `Data/`, with the source container's path and the suffix `.world.exr` in place of `.socpak`. |
| `projection` | `"equirectangular"` |
| `strength` | Multiplier that converts the stored linear RGB values back to scene radiance. The RGB float32 writer uses `1.0`. |
| `source` | Object with `container`, `meshes` (array of the brush geometry paths, one per distinct mesh), and `material` paths from the game archive. |
| `excludes` | Array of omitted effects. The defined value is `"starfield"`, for procedural stars. |

The ZIP-compressed RGB EXR has 4096 columns and 2048 rows. Pixel centres are
`u = (column + 0.5) / width` and `v = (row + 0.5) / height`, with the
first EXR row at the +Z pole. In the scene's Z-up frame, the azimuth is
`a = (0.5 - u) * 2π`, the elevation is `e = (0.5 - v) * π`, and the
direction is `(cos(e)*cos(a), cos(e)*sin(a), sin(e))`. The direction matches
Blender's Environment Texture and the add-on's
`env_probe_utils.equirect_directions` after reversing its bottom-to-top row order.

The bake samples the placed mesh's triangle UVs. It stores the game's
DistanceNebula terms `400 * Glow² * Opacity * MatDifColor * texel_linear * texel.a`
in scene radiance. `strength` is that of an Environment Texture in
the world background: the exporter writes this world into `scene.blend`, and the add-on makes it after an append
into a scene with no world. A shot can rotate that world from
system space into its own scene frame. A missing world, or an unsupported kind
or projection, leaves the world of the scene as it is.

The bake composites every brush of the container the way the DistanceNebula
shader draws them: alpha blending (`SrcAlpha`, `InvSrcAlpha`) over black,
with colour `texture.rgb * gain` and alpha `texture.a * Opacity`. Only front
faces (counter-clockwise as the camera sees them) draw. Brushes draw back to
front by the distance from the camera to their world bounds. A closed box
(Nyx, Pyro) gives one layer; Stanton's layered nebula cards give many.
Records with no geometry (`cgf_index` 0xFFFF) are skipped; a mirrored
placement is an error. Face textures are DDS decoded by StarBreaker (8-bit
block formats, and half-float RGBA, which is always linear).

#### System skybox index (`Data/skyboxes.json`)

`starbreaker skybox export <export root>` bakes the sky of every star system
in the P4k into the shared `Data/` tree and writes `Data/skyboxes.json`. The
system list comes from the archive, not from a name list. A system sky is a
Skybox OC that places at least one brush and that a container in the same
P4k directory places (the system container). Star containers place no brush.
Local backdrops (for example a ring or belt `_bg` container) are in a
sub-directory, so they are not system skies.

```json
{ "skyboxes": [
  { "system": "nyx", "world": { "kind": "skybox", "environment": "Data/…/nyxskybox.world.exr", … } },
  { "system": "stanton", "world": { "kind": "skybox", "environment": "Data/…/stanton_skybox.world.exr", … } },
  { "system": "example", "container": "Data/…/example_skybox.socpak", "error": "…" }
] }
```

- `system` is the name of the directory of the sky container. Entries are
  sorted by it.
- `world` has the same keys as a package `world` above.
- A sky that does not bake has `container` and `error` and no `world`.
  The command fails only when no sky bakes. When the add-on reads the index,
  it reports the system name and error in Blender's console. The System Sky
  list contains only baked skies.
- Every entry has `star`, the light of the system star. The star is the one
  entity with a `SunLightComponentParams` component in the ALE of a container
  in the sky's directory. The rule is the component, not the container name
  or type (Pyro's star container has an empty type, not "Skybox OC").
  The command fails when a system has no star or more than one.

```json
"star": {
  "entity": "pyroStar", "class": "EntityClassDefinition.SunLight",
  "container": "Data/…/pyrostar.socpak",
  "position": [0.0, 0.0, 0.0],
  "color": [1.0, 0.708, 0.546],
  "params": { "radius": 5.7072e8, "surfaceIntensity": 30.0,
              "dist1": 1.06e10, "intensity1": 2.0, …, "distCull": 3.23e11, … }
}
```

- `position` is the star entity position in system space, in metres: the
  system container's placement of the star container times the entity `Pos`.
  This is the same frame as the sky `world`.
- The star is a point light. The direction toward the star from a viewer at
  `p` (system space) is `normalize(position - p)`. The stars of Pyro and Nyx
  are at the system origin, that of Stanton is 3.2e9 m away from it
  (WOR-4670). There is no fixed direction to the star; the consumer computes
  it from the viewer position.
- `color` is the linear RGB of `lightColor` (sRGB8 / 255, then sRGB to linear).
- `params` is the full `SunLightComponentParams`: the entity's delta on top of
  the DataCore class record, so fields the entity omits keep the record value.
  `radius` is the bulb radius. `dist1`…`dist4` and `intensity1`…`intensity4`
  are the authored intensity curve over the viewer distance, `distCull` the
  cull distance, `surfaceIntensity` and `surfaceColor` the star surface.
- Capture check (`reference/in-game/*/space/star_light.txt`, Pyro, viewer at
  (-2e10, -2.5e10, -1.2e10) m): `SunDir` equals `normalize(position - p)` to
  1e-6, `SunBulbSize` equals `radius`, and the `SunColor` channel ratios equal
  `color` to 1e-4.
- The brightness at a viewer is the authored curve with straight lines between
  its points. Its distance starts at the surface of the star, so it is
  `length(position - p) - radius`. Two captures agree with this to 1e-3
  (WOR-4650); one is Pyro above, 1.1853 at 3.419e10 m from the centre. The index
  gives the authored curve, not an evaluated intensity.
- Progress (WOR-2494): the command writes `skybox: finding the system skies`,
  then `skybox: <done>/<count> baking the <system> sky` before each sky, to
  stderr. The index goes to stdout. The Blender add-on's Export System Skies
  button reads these lines for its progress bar.

### Game physics (`include_physics`)

`ExportOptions.include_physics` (default `false`; upstream output unchanged) adds the source's CryPhysics
collision geometry (`.cga` / `.cgf` IVO chunk `0x58DE1772`, decoded by `ivo/physics.rs`) to decomposed GLB mesh
assets (`decomposed_physics.rs`):

- A glTF node of an NMC node carries `extras.sc_physics`: an array of records in that node's own frame (the frame
  of its render vertices). Every record has `part` (the source key's high half: a per-node index, **not** a
  collision filter) and `kind`: `box` (`center`, `half_size`, `axes` = 3 row vectors), `sphere` (`center`,
  `radius`), `cylinder` / `capsule` (`center`, `axis`, `radius`, `half_height`), `trimesh` (`mesh` = index of an
  unreferenced one-primitive glTF mesh, `vertices`, `triangles` counts), or `damage_mesh` / `sdf` (`bytes` only:
  Star Engine damage physics, not collision).
- `class` is present when the node name gives one (`physics_class.rs`, the engine's naming convention; the chunk
  itself carries no filter): `interaction` (`$IP_*` interaction volumes), `tires_only`
  (`TIRES_ONLY_COLLISION(S)`), `player_only` (`PLAYER_ONLY_COLLISIONS`), `no_terrain` (`IGNORE_TERRAIN_COLLIDE` /
  `_COLLISION`, `NO_TERRAIN_COLLISION`), `grid_volume` (`physicsgrid_` / `localgrid_allow_no_collide*`). Absent:
  an ordinary collider.
- Nodes the export drops (`filter_nmc_hierarchy`, e.g. `$proxy_*`) that carry colliders are recreated as
  transform-only nodes. Whole-object physics (`0xFFFF`) sits on the object's single geometry node, else on a
  `$physics_object` node whose frame is the object's.
- A character definition (`.cdf`, CryXmlB) carries no physics chunk: its mesh asset gets the physics of each
  attachment's `Binding` file (in 4.10.2 all 148 distinct `CA_BONE` `.cgf` / `.cga` parts of the 1 703 `.cdf`
  carry `StatObjPhysics`). Physics-enabled GLB exports use the CDF path to name the asset, so CDFs that
  share a primary mesh can carry distinct attachments. The asset sits in a folder named as the CDF file
  (`<dir>/<stem>.cdf/<stem>_LOD<n>.glb`); the archive holds that name as a file, so no source folder has it and
  a `.cga` / `.cgf` of any name (LIVE: a same-stem `argo_atls_ikti.cga` beside the `.cdf`) keeps its own asset,
  while the file name keeps the usual `<stem>_LOD<n>` form. When the CDF's model is a `.cga` / `.cgf`, the GLB's nodes are that model's kept NMC nodes and
  its records land on them as for a plain mesh asset (a movable node's colliders follow it). When the GLB's
  hierarchy is bone-derived (bone-table order, with bones the model lacks), each bone's `object_node_index`
  names its NMC node; its records carry
  the model file as `source`. A merged `CA_BONE` part's records sit under the glTF node of its `BoneName`.
  When the CDF authors a placement, a `$physics_attachment` child holds the same offset as the rigid render
  part. Recreated NMC nodes keep their local matrices and whole-object records sit on a matrix-less
  `$physics_object` child. A part without a matching bone sits in the object's frame as above. Each record
  carries `source`, the attachment's `Binding` path.
- `root_entity.physics_grid` (vehicles; `physics_grid.rs`): the vehicle's physics-grid volume from DataCore
  `VehicleComponentParams.physicsGrid.physicsProxy` — `{ "source_path", "shapes": [...] }`, shapes as above but in
  the root entity's frame (CryEngine Z-up metres) with trimesh `vertices` / `triangles` inline: each node's NMC
  matrix composed down its parent hierarchy, as the GLB writer places render vertices (`nmc_world_matrices`; an
  identity-or-zero matrix is identity). Each shape is its own closed volume. Inside it an actor belongs to the
  vehicle's grid, where the root entity's own colliders (its exterior hull) do not block it.
- Asset reuse (`existing_asset_paths`, the CLI's `--skip-existing-assets`) matches paths only: an existing GLB is
  reused whether or not it was written with `include_physics`. Do not mix exports with and without physics in one
  output root (the CLI and app always export without; the asset path carries no physics flag).

### Version of scene.json

`version` is an integer. The exporter raises it by one for each change of `scene.json` that is not a pure
addition: a key that is removed or renamed, or a value that gets another type, unit or meaning. A new key that
a reader can ignore is a pure addition and keeps the number.

The Blender add-on reads the versions in `SCENE_VERSIONS` (`blender_addon/starbreaker_addon/manifest.py`),
now `1` and `2`. It reads a file with no version as version 1, because old exports load that way. It refuses
each other value: it runs no pass on the package and tells the user to update the add-on or to export again.
The change that raises the number also adds it to `SCENE_VERSIONS` and to `validate_schema_version`
(`crates/starbreaker-3d/src/validation.rs`).

### Manifest fields

`scene.json` (`build_scene_manifest_value`) carries these top-level keys:

- `version` (`2`, see [Version of scene.json](#version-of-scenejson)) and `export_kind` (`"Decomposed"`)
- Optional `world`, described in [Skybox world](#skybox-world).
- `package_rule`: `root`, `package_dir` (`Packages/<package name>`),
  `paths_are_relative_to_export_root` (always `true`), `shared_asset_root`
  (`Data`), `normalized_p4k_relative_paths`. All asset paths in the package are
  relative to the selected export root.
- `root_entity`: `entity_name`, `geometry_path`, `material_path`,
  `mesh_asset`, `material_sidecar`, `palette_id`, and optionally `animations`
  (only the root entity carries animations) and, in character packages,
  `character` (the resolved CHF material customization and HumanSkin_V2
  wrinkle-slot layout; written by `character/package.rs`; a package made by
  `character build` adds `character.build`, see Character build; a Blender
  character package adds `character.outfit`, see Character pieces), and with
  `include_physics` `physics_grid` (vehicles; see Game physics), and `landing`
  (vehicles; see below). `mesh_asset` is
  `null` when the root has no geometry (no vertices, no NMC nodes — e.g. a
  socpak scene root, or a character GLB whose head a full helmet hides); the
  `.blend` then has no root mesh object and the root entity's armature sits
  at its anchor (see [scene.blend armatures](#sceneblend-armatures)).
  In a character package the head material is the `.mtl` that the CHF
  selects with the CHF overrides merged in (textures, parameters, colours
  and the customizer's generation flags), as the game draws it. It is this
  character's own material, so its sidecar and `material_path` are at
  `Characters/<name>/<file>.mtl`, not at the game path. The head's entry in
  `character.customization[]` names the same path in `mtl_path`. A consumer
  finds the CHF overrides of a material by this path, so the two are
  always equal. Each other part is the same: a part is bound to the CHF
  port whose item record lists the part's geometry, and gets the overrides
  of that port's CHF slot (body skin tone, hair, brow and beard dye, the
  universal scalp's tint, the iris colour) and the customizer's flags, at
  `Characters/<name>/<file>.mtl`. Parts that share a `.mtl` (a hair and the
  universal scalp) share one merged copy, also when the CHF has no values
  for one of them. A `.mtl` that a `linked` port takes with an option of
  `character.choices` gets the overrides of that port too, as in an export
  with that option. The entry's
  `applies_to.mtl_path` names this path and `applies_to.submaterials` the
  submaterial indices that got the entry's overrides, in the order of its
  `submaterials` (the customizer's `submaterialsToEdit`); an entry that
  selects the `.mtl` (the head, the body) names it in `mtl_path` too. A CHF
  value whose shader parameter no serialization preset of the slot (or of
  the slot that links it) exports is not applied.
- `root_entity.character.controls` (`character/face_controls.rs`, WOR-1670):
  the face colours and amounts that a consumer edits after import with no
  rebuild. Each parameter that a serialization preset exports for a CHF slot
  stays an input of the graph of each merged submaterial, also when its value
  is 0, and each exported texture slot keeps its image read (see Shader
  Graphs, `slot_defaults`). One entry for each control that reaches a
  material of the package, in the customizer's order:
  ```json
  {"id": "Complexion/FrecklesAmount", "group": "Complexion",
   "group_name": "Complexion", "input": "FrecklesAmount", "type": "float",
   "value": 0.51, "range": [0.0, 1.0],
   "targets": [{"material": "Characters/<name>/<file>.mtl", "submaterials": [0]}]}
  ```
  - A `float` or `colour` control is one `SCharacterCustomizerShaderParam*`
    of the character customizer (`EntityComponentCharacterCustomizerParams`,
    `flowSteps[].features[]` and their `subFeatures`; a `devModeOnly`
    feature gives none). `id` is `<feature idString>/<parameter>`; `group`
    is the feature's `idString`, `group_name` its localized name (its own
    key, else its parent's unless the parent is a DNA feature, else its
    `debugName`). `input` is the graph input (the shader parameter) in each
    target. `value` is the merged value of the first target: a number, or a
    linear RGB colour (the material value; the CHF stores sRGB). `range` is
    the `min`, `max` of a float. A control with
    `applyToCurrentFeatureMaterial` is one control for each sub-feature's
    item, with `item` (the sub-feature's `debugName`).
  - `targets`: the materials (`applies_to.mtl_path` of
    `character.customization`) and submaterial indices that the control
    edits: the submaterials of the control's slot, of each slot that the
    slot's item links (`linkedMaterials`: the hair dye reaches the scalp),
    and of a slot that stores the same CHF colour key and has no control of
    its own for the parameter (the body follows the head's skin tone,
    `BodyColor`).
  - A `pattern` control is an exported texture slot that the CHF fills
    (`input` `TexSlotN`; `label` the preset's `debugName`, `Tattoo`;
    `group_name` the CHF slot's name, `Head Material`):
    `value` `true` shows the CHF image, `false` the engine default of the
    slot (`slot_defaults`). `id` is `<CHF slot name>/<input>`
    (`Head Material/TexSlot9`); `group` is `pattern/<CHF slot name>`.
  - `order` (WOR-1703): the place of the `group` feature in the customizer
    (`flowSteps[].features[]` and their `subFeatures`, depth first, no
    `devModeOnly`). A panel shows its fold-outs by the lowest `order` of their
    controls and choice slots. A `pattern` control's group is no feature: it
    has no `order` (after the others). An older export has none.
  A package from an older export has no `controls`.
- `root_entity.character.choices` (`character/choices.rs`,
  `character/choices_package.rs`, WOR-1671): the face choices of the
  character customizer, one option at a time after import. `set` (and
  `styles`) is the choice set of the export (see Character build,
  `--choices`): which options besides the file's the package holds. A GLB
  holds the file's only. `slots`, in the customizer's order:
  ```json
  {"id": "HairSelect", "kind": "item", "label": "Hair", "group": "HairSelect", "port": "hair_itemport", "current": "hair_18",
   "options": [{"id": "hair_10", "label": "hair_10", "exported": true,
                "objects": ["m_hair_10", "m_rsi_snoopy_cap_01", "m_hair_10_casual", "m_hair_10_mask"],
                "linked": [{"port": "Universal_Scalp_ItemPort", "objects": ["m_universal_scalp"], "material_from": "m_hair_10"}]},
               {"id": "hair_44", "label": "hair_44", "exported": false}]}
  {"id": "MakeupSelect_Cheeks", "kind": "pattern", "label": "Makeup - Cheeks", "group": "Makeup_Cheeks_shaderEdit", "input": "TexSlot14",
   "targets": [{"material": "Characters/<name>/<file>.mtl", "submaterials": [0]}], "current": "",
   "options": [{"id": "", "label": "", "exported": true, "image": null, "values": {"Makeup2NumTilesV": 8}},
               {"id": "makeup_blush_4x8_02", "label": "makeup_blush_4x8_02", "exported": true,
                "image": "Data/Objects/.../makeup_blush_4x8_02_TEX0.png", "values": {"Makeup2NumTilesV": 4}}]}
  ```
  - `id` is the feature's `idString`; `label` its localized name, else its
    `debugName`. `current` is the file's option (`""`: none). `exported`
    false: an option of DataCore that the package does not hold (a consumer
    lists it and needs another export for it). An option's `id` is the item's
    class name, or the image's file stem in lower case (`""`: none).
    `group` is the panel group of the slot: the first `character.controls`
    `group` that is the feature or one of its sub-features (a makeup
    select's colour controls are on its `..._shaderEdit` sub-feature), else
    the slot's own `id` (a group of its own).
    `order` is the customizer place of `group`, as in `character.controls`.
  - `item`: an `itemType` feature with a `materialParams` (hair, beard,
    stubble, brows). Its options are the records whose `AttachDef.Type` is
    the `itemType`, whose `AttachDef.Tags` hold its `requiredTags` and the
    customizer's `featureItemTags`, and that the sex wears wrap-deformed; the
    file's item is one also when it does not qualify. `addEmptyEntry` adds
    the option `""`. `port` is the attachment of `materialParams` less
    `_SkinItemPort`. Each held option is fitted to the file's face as the
    file's items are, with the tag context of the file with this option in
    place of the file's item. `objects` are package entity names (`children`):
    the option's mesh and its head wear meshes (shared meshes, the cap, are in
    each option that has them). An object of an option is shown when it is in
    the chosen option of its slot and not in `outfit.covered_objects` (the
    head wear rule covers each option's meshes as it covers the file's). The
    file's hair dye reaches each held style (its material gets the slot's
    overrides; `character.controls` targets it). `linked`: for each port of
    `linkedItemPortNames` whose material follows the option (the scalp takes
    the style's `.mtl` through its `materialVariants`), the objects on that
    port and the object whose material sidecar they take.
  - `pattern`: a feature with a `textures` list (the 3 makeup layers, the
    tattoo, the blemishes). `input` is its texture slot: `textureSlot`
    (`SLOTn` = `TexSlotn`), else the serialization presets' texture of the
    material slot whose `debugName`, with no `_`, is the `slot` enum less
    `Slot` (`MakeupSlot2` = `Makeup_2`, `TattooSlot1` = `Tattoo`). `targets`
    are the merged submaterials (of `subMaterialsToEdit`) whose exported
    texture slot that is. A choice swaps the image of `input`; `image` `null`
    is the slot's engine default (`slot_defaults`). `values` are the image
    record's integer fields as the shader parameters `<layer><Field>` that the
    presets export (`<layer>` the texture's `debugName` with no `_`). They are
    integers that the graph folds, so a choice cannot change them: a slot with
    no image in the file takes the values its images share (it draws nothing
    with any), and an image whose values are not the material's is not held
    (`exported` false, `reason`).
  A package from an older export has no `choices`.
- `root_entity.character.face_shape` (`character/face_shape.rs`,
  `character/face_regions.rs`, WOR-1672): the data of the live face shape
  (the add-on's "Shape" sliders). Package exports only (a GLB has none). The
  neutral face is linear in the DNA matrix (one weight for each (head, face
  part), the engine's weight rule: clamp 0..1, divide each part by its sum,
  keep the 4 largest heads, divide again); a control is
  `head × len(regions) + region`, head 0 the base head (no moves). The
  arrays are in one binary file beside `scene.json` (`data`, normally
  `face_shape.bin`, a `PackageManifest` file), little endian, each starting
  on a 4-byte boundary. `arrays` names each: `{"offset", "dtype", "shape"}`,
  `dtype` `<f4`, `<u4`, `<u2`, or `<u2/65535` (a `<u2` fraction: divide by
  65535). A table by control is `{"ptr", "index", "delta"}`: entries
  `ptr[c]..ptr[c+1]` of control `c`, each an index (a vertex, a joint) and an
  xyz delta. Positions are package metres (CryEngine, Z up), LOD 0.
  ```json
  {"version": 1, "data": "face_shape.bin", "arrays": {"mesh0_base": {"offset": 0, "dtype": "<f4", "shape": [5584, 3]}},
   "heads": ["protos_human_male_face_t1_pu", "male_archetype_v001_t1"],
   "regions": [{"name": "LeftBrow", "label": "BROWS", "visible": true, "symmetry": 1}],
   "selectable": [1, 2, 5], "file": [[[17, 34078], [25, 12000]]],
   "meshes": [{"entity": "me", "kind": "shaped", "vertices": 5584, "base": "mesh0_base", "normals": "mesh0_normals",
               "weld": "mesh0_weld", "moves": {"ptr": "mesh0_moves_ptr", "index": "mesh0_moves_index", "delta": "mesh0_moves_delta"}},
              {"entity": "m_hair_18", "kind": "fitted", "vertices": 63846, "base": "mesh3_base",
               "fit": {"ptr": "mesh3_fit_ptr", "index": "mesh3_fit_index", "weight": "mesh3_fit_weight"},
               "skin": {"ptr": "mesh3_skin_ptr", "index": "mesh3_skin_index", "weight": "mesh3_skin_weight"}}],
   "joints": {"names": ["Head", "FACIAL_jaw"], "moves": {"ptr": "joints_ptr", "index": "joints_index", "delta": "joints_delta"}},
   "region_weights": "head_region_weights", "not_live": []}
  ```
  - `heads`: the head file's head names (`.dna` slot 2), by head index.
    `regions`: the head file's face parts in order, with the customizer's
    `customizerDNARegions` entry of the same index: `name` (the
    `ECharacterCustomizerDNARegion` value), `label` (localized), `visible`
    (the game shows its row), `symmetry` (the index of its mirror part, or
    `null`). `selectable`: the heads of the customizer's blending pools for
    the character's sex. `file`: per face part, the character file's
    `[head, value]` pairs (value: a u16 fraction of 65535, zero values left out).
  - `meshes[0]` is the head (`entity` the package's root entity), then the
    other `shaped` meshes (eyes, teeth: their own `.dna` moves, same matrix),
    then the `fitted` ones (hair, brows, lashes, beard, scalp, eye details,
    head wear variants, the face choices of `character.choices`). `entity` is
    the package object's `starbreaker_entity_name`; its vertex order is the
    exported mesh's. `shaped`: `base` positions and authored `normals` (`null`
    if none) of the base head, `weld` (a group id per vertex: vertices on one
    position) and `moves` by control. Positions = `base + Σ coef · delta`;
    the normals are the authored ones turned by the shortest arc between the
    welded, area-weighted geometric normal of `base` and of the new
    positions (as the export does). `fitted`: `base` positions and, for each
    vertex, head vertex weights (`fit`: `ptr` per vertex, `index` head
    vertices, `weight` `<u2/65535`) and its skin weights to the moving
    joints (`skin`: `ptr` per vertex, `index` into `joints.names`, `weight`
    `<u2/65535`; `null` for a part with no skin, absent in an export before
    WOR-2671). Positions = `base + Σ weight · (head move of index) + Σ skin
    weight · (joint move of index)`: a fitted part is skinned against its own
    bind, so the joints' offsets carry it (the head is re-bound and does not
    take them). The fit weights are a modified Shepard interpolation over
    the 16 nearest head vertices (`character/wrap.rs`).
  - `joints`: the world offset of each moving bone's rest position from the
    base head's, by control (translations only: the face shape does not turn
    a bone). `region_weights`: the head's face part weight per vertex
    (`[vertices, regions]`): the anchor of a part is the weighted centre of
    the head vertices. `not_live`: package objects skinned to the face's
    joints that only follow a rig update (none today).
  A package from an older export has no `face_shape`.
- `root_entity.character.body` (`character/body_mapping.rs`, Blender packages
  only): the player actor's body mapping, for the add-on's body sliders
  (WOR-1673; the game has no body shape data, so the sliders are the
  add-on's own). Read from DataCore: the player actor's
  `Components[BodyHealthComponentParams].bodyHealthParamsRecord` →
  `bodyMapping` → `joints[]`. One mapping serves both sexes.
  ```json
  {"mapping_record": "<BodyMapping record id>",
   "joints": [{"name": "<bone>", "body_part": "<partHealthStat>", "region": "<hitReactionRegion>", "part": "<hitReactionPart>"}]}
  ```
  `name` is the rig's spelling of the joint; the export fails when a mapped
  joint is not a bone of the rig. The add-on's rule for the slider groups
  (`character/body_shape.py`) reads the body parts, the regions `Head`,
  `UpperBody`, `LowerBody` and the skeleton tree; it names no bone. A
  package from an older export has no `body` (the panel says so).
- `root_entity.landing` (`landing.rs`): written whenever the root record has
  `VehicleComponentParams`, so it is absent for non-vehicles. The values are
  copied from DataCore without conversion:
  - `rotation_offset_deg`: `[x, y, z]` from `landingRotationOffset`, a
    CryEngine Ang3 in degrees (x = pitch, y = roll, z = yaw). This is the
    ship's attitude when it stands on its gear. It is 0 for most ships;
    the GAMA Hyun's is `[73.2, 0, 0]`.
  - `offset`: `[x, y, z]` from `landingOffset`, in metres in the entity
    frame. It is the ground contact below the origin (Hyun z -18.37,
    Aurora Mk2 z -2.82). Not every ship authors it: the Clipper's is
    `[0, 0, 0]`.
  - `fragment`, `deploy_tag`, `retract_tag` and `compress_tag` name the
    authored Mannequin controls. `hull_skeleton_path` identifies the hull's
    animation source. Unset values are null.
  - `gears[]`: one entry per `landingSystem.gears[]`, in DataCore order.
    `index` is the zero-based position in that array. `scope_context` and
    `vehicle_scope_context` are ControllerDef context names from DataCore.
    `always_visible` copies the authored flag when present.
    `authored_geometry_path` preserves the DataCore path even if export fails.
    `attachment_kind` is `unused` for an empty slot, `none` for a row with no
    geometry, `hull` for a collision-only controller, or `external` for a
    separate gear asset. A hull row has no separate mesh target. It is posed
    by the hull scope and requires at least one bound hull animation channel.
    For an exported external assembly, `geometry_path` and `skeleton_path`
    identify the child payload and animation source. The child carries
    `landing_gear_index`, and its Blender anchor carries
    `starbreaker_landing_gear_index`. Resolve identity by that index and
    `starbreaker_attachment_owner`. Group hierarchy anchors with the same
    `starbreaker_attachment_instance`. Several assemblies can share a bone
    or rig asset.
    `bone` is the gear's hardpoint. `spring` is `null` when the gear has
    none, otherwise `{ bone, follow_bone_animation, length_target,
    length_min, length_max, offset, rotational_offset_deg }`.
    `spring.bone` is `springBone` (`null` when unset). `length_*` are in
    metres along the spring. `rotational_offset_deg` is a Vec3 in degrees
    and usually cancels `rotation_offset_deg` (Hyun -73.2), so the spring
    points straight down when the ship has its landing rotation.
    `gears` is `[]` when the vehicle has no landing system.
  - `state_sequences[]` (`landing_states.rs`): the interaction states that
    follow the landing gear, and the sequencer clips they play. In DataCore
    a `LandingGearStateModifier` maps the gear phases onto the states of one
    `SInteractionStateType`; an `AggregateStateModifier` of a state type
    sends that machine to `state` when every state of `aggregateStates`
    holds. One entry per `AggregateStateParams` whose `aggregateStates`
    name at least one landing-gear state, in DataCore order (state type,
    modifier, entry); `[]` when there is none:
    - `state_type`, `state`: the state type that owns the modifier and the
      state it goes to.
    - `when[]`: the `aggregateStates`, in DataCore order, each
      `{ state_type, state }`; a landing-gear state adds `landing_gear`, one
      of `deploying`, `deployed`, `retracting`, `retracted`.
    - `sequence`: the name of `state`'s `EnterStatePlaySequence`
      (`SEntityComponentSequencerParams`), `null` when it plays none.
    - `animations[]`: the sequence's `SSequencerSkeletonAnimationTaskParams`
      tasks in task order: `{ task, clip, layer, normalized_start_time,
      looping, playback_speed, blend_in }` (`taskName`, `animationName`,
      `layerId`, `normalizedStartTime`, `looping`, `playbackSpeed`,
      `blendIn`). `clip` names a clip of the entity's own skeleton and joins
      `root_entity.animations[].name` when that clip was exported. `layer` is
      the skeleton animation layer; a higher layer wins the bones it shares
      with a lower one (the Mannequin scope layers of `fragments`). Other task
      kinds (interaction tasks) are not carried, so `animations` can be `[]`.
    Example, GAMA Hyun: with the gear `deployed` and `Cargobay_Closed` the
    bay goes to `Cargobay_LandingOverride_Opening`, which plays
    `SEQ_CargoDeploy`: `cargo_deploy` on layer 17 from
    `normalized_start_time` 0; with `Cargobay_Open` it goes to
    `Cargobay_LandingOverride_Open`, `SEQ_CargoDeploy_Snap`, the same clip
    from 1.0. Either way a landed Hyun holds the end of `cargo_deploy`, which
    wins the 8 bones it shares with `landing_deploy`. `retracting` sends the
    bay to `Cargobay_Closing` (`cargo_retract`). Other ships carry rules
    with no clips (Fury and Stingray wing locks, Polaris landing lights,
    L-21 Wolf fins). Not carried: `elseState` (null in every vehicle record of the 4.x build checked), the
    states' `ExitStatePlaySequence`, and the task entries' `postDelay` /
    `dependentTasks`. Only the root entity's own states are read.
  `null` stands for an absent struct or field.
- `export_options`: `kind`, `format`, `material_mode`, `lod_level`,
  `texture_mip`, `include_attachments`, `include_interior`, `include_lights`.
  With `include_interior = false`, `interiors[]` still lists the exterior
  containers (hull glows and lamps): those with a light group the crew can
  switch and with no area shape or environment probe
- `children[]`: one scene instance per attached child entity (below)
- `interiors[]`: interior containers (below)
- `assembly_kind` and `weapon_assembly`, only for FPS weapon packages
  (`assembly_kind = "fps_weapon"`). Character packages have
  `assembly_kind = "character"`, planet packages `"planet"`, star packages `"star"`
- `planet`, only in planet packages, see [Planet packages](#planet-packages)
- `star`, only in star packages, see [Star packages](#star-packages)
- `controls.engine_glow`, only when at least one engine-glow target exists
  (below)

### Child scene instances

Each `children[]` entry (`scene_instance_json`) carries:

- `entity_name`, `geometry_path`, `material_path`, `mesh_asset`,
  `material_sidecar`, `palette_id`
- `item_type`: authored `SAttachableComponentParams.AttachDef.Type`, or null when absent. Consumers of older manifests must also accept an absent field; do not infer categories from entity names.
- `thruster_anim_driver`: authored `SCItemThrusterParams.thrusterAnimDriver`, what drives the engine's nozzle animation (`ThrustWithAfterburner`, `Thrust`, `Velocity`, `ForwardOnlyVelocity`, `Nutcracker`), or null when the item has no such component. Older packages do not have the field; do not infer it from a name.
- the attachment relationship: `parent_node_name`, `parent_entity_name`,
  `offset_position`, `offset_rotation`, `no_rotation`, `detach_direction`
  (the port's detach direction in port-local source axes), and `port_flags`.
  `parent_node_name` can name a port that has no node: the port attaches to the
  part itself. An importer then looks for the node on the parts further up,
  closest first. With no such node the child hangs on its parent part (the last
  earlier entry named `parent_entity_name`), or on the package root for a child
  of the ship. `scene.blend` does this (WOR-3512, WOR-3543).
  A child of `item_type` `Missile` that would hang on its parent part with zero
  `offset_position` and `offset_rotation` has no known place: `scene.blend` keeps it, hidden, and the exporter logs the rack and the port (WOR-3680). The entry stays here.
- the exporter-resolved transform: `source_transform_basis`,
  `local_transform_sc`, `resolved_no_rotation` (see
  [Transform Fields](#transform-fields))
- `ui_bindings[]` (see [UI Bindings](#ui-bindings))

`port_flags` is the raw source `SItemPortDef.Flags` string for the item port that attached a child. The exporter adds one flag: a child anywhere below an `invisible` port also carries `invisible`, because its own port does not repeat it. Importers can use this to preserve source visibility semantics; for example, Blender hides attachments by default when the source port includes `invisible` while keeping the objects present for inspection.

### Fold-away guns stand out

The hull nodes that carry a fold-away gun are written at the end of its deploy
clip, not in the hull file's stored pose. It applies to each vehicle XML port
that takes a `Turret` item, names a `deployAnim` and has `deployAnimState`
`Deploy`. Missile bays, bomb bays and crewed (`Enter`) turrets keep the stored
pose. The clips are unchanged: the first frame of the deploy clip still gives
the folded pose (WOR-3201).

### Backward decal normals

Some game meshes store the normals of a mirrored decal against its winding
(WOR-3557). The loader turns the three normals, and the sign of the tangents,
of such a decal face (`SubMaterial::is_decal`) when all three point against the
face and none of its vertices belongs to a face that stays. Vertices are never
split. This rule changes no other material. (`decal_normals.rs`)

### Parts whose normals look in

Some game meshes hold a mirrored part whose stored normals all point into the
part, so it renders black (WOR-4498). The loader turns such normals and the sign
of the tangents. Positions and the corner order stay. This applies to every
material. It is the first of the steps that change faces or normals: before
[Reversed solid faces](#reversed-solid-faces), the drop of coincident faces and
[Backward decal normals](#backward-decal-normals), which all take the result.

- **Closed part** (the faces of one node that hang together by position, each
  edge used as often in one direction as in the other): it looks in when its
  corner order gives it a positive volume, larger than its area times one step
  of the file's positions, and all its faces go against their normals.
- **Open part:** it proves nothing alone, because a room wall seen from inside
  looks the same. It may turn only when its node has a closed part that looks in
  and more than half of the area of the node's closed parts is backward.

Faces that share vertices turn together, and only when more than half of their
area is backward faces that may turn. Vertices are never split.
(`inward_normals.rs`)

### Reversed solid faces

Some game meshes hold a stray face whose corner order goes against its three
normals (WOR-4377). On a two-sided material that fills each pixel
(`SubMaterial::covers_every_pixel`) the loader turns the corner order of such a
face when it lies on a good face: same submesh, same plane (within one step of
the file's positions), some shared area,
and a corner order that agrees with its normals. Its vertices and normals stay.
A reversed face with no good face under it stays: there the normals can be the
wrong part (see [Parts whose normals look in](#parts-whose-normals-look-in)).
This happens before the coincident faces are dropped. Faces of one-sided,
alpha-tested and blended materials stay as they are. (`reversed_faces.rs`)

### Decal offset in the mesh `.blend`

**Lamps that blend** (WOR-3725): the game draws a glow card (an `Illum` that glows, is no
decal, and is additive or has an opacity below 1) after the decals. Where relief of the
same object lies under it within 5 mm, and no other surface lies within 5 mm over a quarter
or more of it (WOR-3768; before, over any of it), the
whole connected card is in the decal group below with weight 1, and a decal in its plane
goes one step down. The relief then stays under it, as authored.

**Opaque lights over a mark** (WOR-3831): a `MeshDecal` with `DISABLE_ALPHA_BLEND` draws its
own opaque surface. Where an opaque `Illum` that glows lies less than 5 mm over such a mark, of
any object of the asset, the whole connected light is in the decal group with weight 1 too, so
the lifted mark does not hide it. It keeps its place where another surface of any object lies
within 5 mm over a quarter or more of it. A light that blends goes up with such a mark as well.

**Lamps under relief** (WOR-3768): the game draws such a card also over relief that crosses
it or lies above it. The exported card is therefore moved along its normals, as a whole, to
0.1 mm over the highest relief of the same object above it. Its position then differs from the
game file by up to 15 mm. A card that needs more keeps its place, as does one with a surface of
any object over a quarter or more of it, up to 5 mm over its new place.

Decal vertices are in the `starbreaker_decal_offset` vertex group. The
`StarBreaker Decal Offset` Displace modifier lifts them off the surface (5 mm
at weight 1). A `MeshDecal` with no projection flag (`VERTDATA`, `DECAL`,
`STENCIL_MAP`, or a parallax flag) and no `USE_DAMAGE_MAP` has weight 0.5: it
clears a paint face at the same depth and stays below the other decals
(WOR-3004, the Starfarer `dirt_decals`). A `MeshDecal` with `USE_DAMAGE_MAP`
and no projection flag is not in the group.

Two decal sheets of different materials that touch or cross in one plane of the
same mesh (no gap over 0.08 mm) get different weights: the sheet of the later
submaterial keeps its weight, the other goes down by 0.1 (WOR-3556, the two name
sheets of the Zeus). A sheet is a connected set of faces of one material and
goes down as a whole. No sheet is raised.

`scene.blend` sets its own strength on each object (also in
`starbreaker_decal_offset_strength`). The hull gets 5 mm, or 2 mm when the
longest side of the vehicle's `maxBoundingBoxSize` is under 16 m (WOR-3419,
WOR-3691).
A vehicle with no box keeps 5 mm. Interior and loadout objects get 1 mm.
A bundled `.glb` has no modifier: its decal vertices are written at their lifted place, by the same rule
(WOR-4819, `glb_decal_lift.rs`). So has the `.glb` of a character, with the smaller lift below (WOR-4888).

An object of a character (body, clothes, items) gets at most 0.5 % of the thinnest side of its mesh, times the
scale of the object, and at most 0.5 mm (WOR-4073). The add-on puts the same limit on each item that it links, so
an outfit change gives the lift of a fresh export. The mesh file itself keeps 5 mm. (`decal_lift.rs`)

**Other paints** (WOR-4027, additive): the group has the decals of the ship's own paint. Where another paint has other
decals on the mesh, or gives them another weight, the mesh has one more group for each different set,
`starbreaker_decal_offset_<n>`, `n` from 1. An object that is the same in the paint does not have the group.
`starbreaker_paint_lifts` in the [paint table](#paint-table) says which group each paint uses. An object with a decal only in
another paint has the modifier too, off in the viewport and in the render. A paint with no decal on the object turns the
modifier off, as in an export with that paint. (`paint_lifts.rs`)

A face goes up when its own slot is a decal. The slot counts, not its name: a `.mtl` can have more than one slot with
the same name (WOR-4135).

### Engine glow on the package root of `scene.blend`

A package with `controls.engine_glow` has three properties on its root (WOR-3792, additive), the ones that
the add-on gives a ship with its engines off: `starbreaker_engine_glow_control` (the control as JSON text),
`starbreaker_engine_glow_strength` (`default_strength`, the slider value for the next "on") and
`starbreaker_engine_glow_on` (`false`).

### Finished materials in `scene.blend`

**The exporter makes every material. The add-on makes none (WOR-3924).** It picks a finished material for a slot, changes
values in a copy, and runs the passes in `runtime/package_passes.py` that follow the scene. A slot or a step that the
exporter did not finish is a fault of the export: the add-on shows a message, repairs nothing, and the cure is a new
export. The last add-on that could make materials is at the tag `last-material-builder`.

The exporter builds the material of a slot when its data is complete (WOR-3709, WOR-3710, WOR-3711,
WOR-3791, WOR-3792, WOR-3845, WOR-3855): each translated surface, layered, relief (POM), glass, cloth or glow, with all
graph operations, mesh attributes, paint colours and the picture of a screen, also of a character; a decal; a
surface that the game does not draw (NoDraw); a record with `missing_data` and no graph; and a record with no
graph and no `missing_data`. The last kind has two forms. A family that has no graph by design (`EXCLUDED_FAMILIES`
in `pipeline/blend_assembly/hand_made.rs`: sky, water, planet, beams, particles, clouds, `Ping`, debug shaders) is
made by hand from the textures, the palette and the values of the record. Any other family gets the missing-data
group, with the cause `refused`.
So each kind of record has a path. A slot has no finished material only when its data is not complete: a file or a graph
that the record names is not in the export, a graph that the exporter refuses, a value that is no number, a record
with no name, key or cause, or a screen whose UI only a child of the scene (`children`) with the same mesh has.
The UI of an interior placement belongs to no other object: a placement with no `ui_bindings` shows no picture.
A finished material has the emission sampling of the Realistic lighting mode; the add-on sets it again when the
mode or the paint changes. A glow that no object of the file draws, as one of another paint, is no mesh light until then.
The export logs a warning with the reason for each material that is not finished (WOR-4285);
`RUST_LOG=starbreaker_3d=debug` logs each other material too, with its variant and its slots. A finished
material has the node groups, images and custom properties that the add-on reads, and
`starbreaker_material_writer` = `exporter:<n>`; the package root then has `starbreaker_ready`, and
`starbreaker_translation_report` with the count of these materials. `material_version` in `starbreaker_ready` is the
same `<n>`. It is there also when a step is not finished. A file with no such number, or a lower one than the add-on
needs, is from an old export: the add-on does not change its materials (WOR-3922). It calls `character build` again for a character (WOR-4574) and `entity export-again` for a ship (WOR-4575), and asks the user for a new export of any other package. A slot with no finished material has its placeholder, and the file then has no `materials` mark: the user gets the message that the exporter did not finish.
A finished material has the `blender_material_name` of its record (`<material file>:<submaterial>`); a placeholder
has the slot name of the mesh (`<material file>_mtl_<submaterial>_<index>`).

Slots share a finished material when they have the same sidecar, the same record, the same palette and, for a
screen, the same picture. A record with `ui_image_missing_data` has one more material, for the objects with a UI.
The first
material of a record has the name of the record; each other one has `#` and the first 8 hex digits of the SHA-256
of its `starbreaker_material_identity` after it. The palette of a slot is, in this order: the one with the ID that
the object asks for (`palette_id`), the one with the most similar name, the same two steps for the root palette,
the root palette of the package, the record with the role `no_palette_default`. The cases
are in `crates/starbreaker-3d/tests/fixtures/palette_resolution.json`.

The colours of a palette are in one node group, `StarBreaker Palette <package> <scope>`, which all materials of
that palette read. The scope is in `starbreaker_palette_scope_map` on the package root, by palette ID.
`starbreaker_palette_signature` on the group is `palette_group_v<n>:<SHA-256 of the palette record>`. A paint change sets the slots from the table of paints below.

The exporter also makes the scene content of the closing passes (WOR-3712, WOR-3846), and marks each finished pass in
`starbreaker_ready` (`"passes": {"fog_volumes": 2, "holo_volumes": 1, ...}`). What a missing mark means:

- **`materials`, `pom_foreign_hosts`, `projected_decals`, `raised_sheets`, `holo_volumes`:** only the exporter does these.
  The add-on shows the message of an unfinished export.
- **`engine_glow`, `shared_glow`, `game_match`, `environment_probes`, `fog_volumes`, `area_lights`, `skin_media`,
  `transparent_depth`:** the add-on runs the pass itself. It also runs one again when a pass that it needs ran (`needs` in
  `PACKAGE_PASSES`), and when the scene, the lighting mode or the outfit changed. None of them makes a material.
- **`world`:** the scene keeps the world that it has.

A pass that the exporter cannot finish for one slot, one card or one probe loses only that one (WOR-4285). The file has
the rest, a warning in the log names what is lost, and the pass has no mark, so the user gets the message. This also
counts for what is lost in another paint only. `environment_probes` and `fog_volumes` keep their marks, which are for the Realistic lighting mode: `"unfinished"` in
`starbreaker_ready` is the list of those that lost a material of the Game match mode, for example
`["fog_volumes"]`. It is absent when nothing is lost. The add-on shows the same message for it, and never removes it.

The passes:

- **Fog volumes:** `fog_<name>` under the empty of its interior, for each `interiors[].fog_volumes[]` record with fog to draw, with the volume material of the Realistic lighting mode. The package root has
  `starbreaker_fog_volume_report`. The add-on changes the material when the lighting mode changes.
  Each volume is 0.1 mm larger on each side than the one before it, so no two have a face in one plane: Cycles
  sees only one of two faces at the same distance (WOR-4181). Only the exporter does this: the volumes of a file with
  `fog_volumes` 1 keep their size until a new export.
- **Environment probes** (`environment_probes`, WOR-3857): always marked, because the Realistic lighting mode has no
  probe boxes. The materials of the Game match lighting mode are in the file, see below.
- **Engine glow** (`engine_glow`, WOR-3998): marked when the root has the properties above, or when `scene.json`
  has no `controls.engine_glow`. The engines are off in the file, so no material has a glow copy.
- **Shared glow** (`shared_glow`, WOR-3998, WOR-4023): always marked. The slider is at 0, so no material has a glow
  copy. A package with no table of paints has the list of the targets and the slider on the root
  (`starbreaker_shared_glow_control`, `starbreaker_shared_glow_strength`), when it has a target. With a table the
  list follows the paint: the add-on makes it after a load, an append and a paint change.
- **Radar holograms:** `holo_<helper_name>` under the empty of the helper, for each `Sphere3D` binding, with the
  material of `holo_volume.card_material_sidecar`. A card that needs something that the exporter cannot write (no
  sidecar, a graph that it refuses, no canvas image) is not in the file, and then there is no `holo_volumes` mark.
- **World** (`world`): the `skybox` world of `scene.json` as the world of the scene. No mark when the file of
  the sky or a value is missing.
- **Transparent depth** (`transparent_depth`): `transparent_max_bounces` of Cycles is 1024.
- **Game match** (`game_match`), in the state of the Realistic lighting mode, the mode of a new scene:
  `starbreaker_game_match` on the scene is 0. A finished glow whose faces are mostly dark is no mesh light
  (`emission_sampling` `NONE`). An object whose UI shows only from the pilot's seat has
  `starbreaker_ui_pilot_view_only`. No mark when the exporter cannot read the texture or the faces of a glow.

Values that a material reads from the scene at render time (WOR-4100). An Attribute node of the type View Layer reads 0
when the scene has no such property, so the scene always has all of them, as custom properties (`SceneValue` in
`crates/starbreaker-nodes/src/scene_value.rs`):

- `starbreaker_game_match`: 0.
- `starbreaker_season`: 0. In the package of an area of the ground of a planet it is the season of the export, see `--season` there.
- `starbreaker_adapted_luminance`: 0.18, and `starbreaker_mean_log_luminance`: its log2, the engine at exposure 1.

They belong to the scene of the file. An object that is appended or linked into another scene reads the values of that
scene. When it has none, the object gets the defaults above, with the add-on on or off: the node group of a shader mixes
in each default that is not 0 where the Alpha of the Attribute node is 0 (WOR-4109).

Materials of the Game match lighting mode (WOR-3857). No object uses them in the state of the file; the package root
keeps them in it with two custom properties:

- `starbreaker_game_match_materials`: a JSON text, `{"environment_probes": [[<id>, <number>], ...], "fog_volumes":
  [[<id>, <number>], ...], "moves_with_ship": true, "places": [[<index of the interior>, [<12 numbers>]], ...], "schema": 2}`. The ID is that of the add-on's object (`starbreaker_env_probe_id`,
  `starbreaker_fog_volume_id`): `<index of the interior>:<entity_id, or name>`. The probes are in the engine's order.
  A fog volume that no probe reaches is not in the list: its material is the same in both modes. `places` has the
  first three rows of the world matrix of each interior's empty, as the exporter wrote it (WOR-3858).
  `moves_with_ship` (WOR-4289): the materials are in the space of their object. A file without it has places in the
  world in them.
- `starbreaker_game_match_registry`: a list of materials (below). The add-on adds the
  Realistic material of each fog volume, `realistic:<id>`, when it first shows the other one.

A list of materials (WOR-4551) is a pointer to a text datablock of the file, `SB Paint Materials`, `SB Hair Materials` or
`SB Game Match Materials`. The custom properties of the text are number as text -> pointer to the material. The pointers
are users, so Blender keeps the materials that no slot shows on save, clean-up and append. They are not on the package
root itself: Blender gives the render each material that a custom property of an object points at, with its pictures, but
not those that a text points at. The text has one line, for a user who finds it in the Text Editor. When the user deletes
it, the property has no value: the ship keeps its look, and cannot change its paint or its hair, or get the materials of
Game match, until it is exported again. A duplicate of a ship points at the same text, so whoever changes a list gives the
ship a copy of the text first. In a file from before WOR-4551 the property is a group with the same keys. The add-on reads both.

`SB Env Probe Fill <name>` is the material of a probe's box, `SB Fog Volume <name>.001` the fog with the light of the
probes. Their images are packed in the file: half-float EXR, `Linear Rec.709`, `SB Env Probe <cube> probe_axes
<diffuse|specular|fog>`, with the source, the convention, the kind and the size in `starbreaker_env_probe_source`, by
which the add-on finds them. Each material starts from the space of its object (`Vector Transform`, World to Object),
so a ship that is moved, turned or duplicated takes its light along. A material also has the probes and the Ambient
lights of other interiors that reach it, so it is right only while the interiors are together as the exporter put them:
the add-on compares `places`, as one group with `moves_with_ship`, else each in the world. When an interior is out of its
place, or the file has neither property, the package gets no probe boxes in
Game match and its fog keeps the Realistic material. The reason is in `starbreaker_env_probe_report`.
A probe whose cube cannot be read, or whose place is not known, has no material and is not in those of the probes next to
it. A fog volume does not have the light of such a probe, and with no other probe it is not in the list (WOR-4285).

What a relief decal adds (WOR-3845). A relief decal (`decal_rules.rs`) has no
colour of its own:

- **On its own object:** a split slot (`starbreaker_decal_host_slots`) whose host is a finished, solid surface has
  a copy of the host's material with the relief in it, `<decal>__host_relief_<key>`: one material for each pair
  of decal and host. Its host nodes read the `starbreaker_decal_host_*` layers.
- **With no host, or on glass:** the slot has the decal's own material, a multiply over what is under it.
- **Over another object** (`pom_foreign_hosts`, WOR-3848): the object has its own mesh in `scene.blend`, a copy
  of the one in the mesh file, which stays as it is. Its decal faces are cut at the borders of the surfaces below,
  the `starbreaker_decal_host_*` layers have the values of those surfaces, and its added slots
  (`starbreaker_decal_foreign_host_slots`) belong to the mesh: `<decal>__host_relief_<key>`, or
  `<decal>__host_over_light`, which draws nothing, for a face over a light. In a file with a paint table, and in one of a character, the mesh
  has `starbreaker_source_mesh`, a pointer to the linked mesh, and `starbreaker_source_mesh_shape`, the digest with
  which the add-on knows a mesh that the user edited; the table has the result for each paint (see "Paint Table").
  A copy of a glow has the emission sampling of the faces that it has in the file, and so has its original.
  A decal keeps its multiply when its host is not finished, and there is no mark then, nor when a relief decal is not
  finished. No mark, and no new mesh at all, when a hologram card can cover a relief. The root of a character has `starbreaker_keep_source_meshes` with
  the mark: a change of the outfit can take the host of a decal away, and the item files then have the new mesh.

A `MeshDecal` with parallax that is no relief has a surface of its own, and its material blends over what is
under it. It takes nothing from its host, so its material is the last one, on each host (WOR-3904).

What a projected decal adds (`projected_decals`, WOR-3849). For each projector of `scene.json` the file has an
empty with the name, place and properties of the projector, in the collection of the interior:

- **For each object in its box:** an object `decal <empty> <object>`, child of that object, with the faces inside
  the box, cut at its sides and lifted above the surface. It casts no shadow.
  - A face that lies fully under a higher decal with a solid material is left out: that decal draws the same surface,
    with this decal in its material. If no face is left, there is no decal object (WOR-4056).
  - The mesh is 1 mm above the highest decal mesh that has one of its faces, or above the surface if there is none.
    Boxes that overlap it but have no face left under it do not lift it.
  - Faces that share an edge stay together, so the lifted mesh has no gap that shows the bare surface (WOR-4391). A point
    that they share goes to the nearest place at least one lift above the planes of all its faces: at an edge, where the
    lifted planes meet. It moves 2 lifts at most, so at a very sharp edge the faces lie lower. Faces that would lie lower
    than half a lift there do not all stay together: two that turn away from each other by more than 151 degrees, as the
    two sides of a sheet do, or faces that look all ways, as the sides of a needle do at its tip. Then the faces that
    turn least from each other stay together, and the sharpest edges open. All the decal meshes of an object use the
    same places, in units of the lift, so they keep their order. A gap that a modifier of the object itself opens at an
    edge (the 1 mm decal offset) stays as it is, and does not grow with the height.
  - The mesh has only the layers that its materials read, and those that it shows as active or default.
  - `starbreaker_projector_receivers` on the empty, and `decal_meshes` in the report, do not count a decal that has no
    object for this reason.
- **Its material:** `<material> + <empty>`, the finished material with the decal in it. The nodes that only make the
  values of the surface are in one group for each material, `SB Receiver <material>`, with the name of the material in
  `starbreaker_decal_receiver` (WOR-4025). All decals on the material use that group: a room can have 37,000 decal
  materials. The decal material itself has the lighting, the output, that group and the group of the decal. It has
  `starbreaker_decal_projector` and not the `starbreaker_material_writer` mark: it is not a material of the package.
- **A projector that is refused** (no proved box, no material) has only its empty, with the reasons in its properties.
- **The package root** has the counts in `starbreaker_projector_report`.

The faces come from the object as Blender shows it after the import: with no NoDraw faces, with the glass moved off
its surface, with its armature at rest, and with the decal offset. When an object in a box has other modifiers (weld,
weighted normals, an armature that a clip moves), it has no decal. A slot whose material is not finished has none
either. The other slots and objects have theirs, and the pass has no mark.

What a raised sheet changes (`raised_sheets`, WOR-3850). A paint stripe can be an opaque sheet 0.5 to 12 mm above the
panel, in the same mesh. Its shadow would be a dark line that the game does not show:

- **The slot of the object** (not of the mesh) has `<material>__raised_sheet`, a copy of the finished material with the
  group `StarBreaker Runtime Shadowless Wrapper` in front of its output. This also goes for a decal mesh.
- **The copy** has the name of its material in `starbreaker_raised_sheet_source`. It has no
  `starbreaker_material_writer` mark and no `starbreaker_material_identity`: it is not a material of the package.
- **The original material** is in the file only when another slot or the paint table uses it.

The pass draws on the result of `projected_decals`. When the file has nothing of that one, it has nothing of this pass
and no mark. A sheet whose material is not finished has no copy, and then there is no mark. The sheets of the other paints are in the paint table.

The state of the lamps (`area_lights`, WOR-3851). A new scene is in the Realistic lighting mode, and the file has the
lamps as they are in that mode (the add-on sets the same state after a mode change):

- **Terms that only the game has:** the links out of the forced fade and the clip box of a lamp are muted. The
  glossy-only copy of a lamp is not rendered, and the lamp itself shows in glossy rays. A lamp that this changes has
  `starbreaker_realistic_changed`.
- **Blockers:** a lamp with `shadow_casting: false` has a collection `SB Shadow Exclusions <lamp>` when a mesh is
  nearer than 2 cm to its origin, or when it belongs to a placed brush. The meshes in it throw no shadow in its light.
  A mesh that throws no shadow in any light, such as a decal mesh, does not count as the nearest one: the mesh behind it does.
  Lamps with the same meshes share one. Cycles has room for 64 sets, so the first ones in the scene get it.
- **The package root** has the counts in `starbreaker_area_light_report`.

When such a lamp is near an object that throws a shadow and has other modifiers, or a material that is not finished, or when
the file has nothing of one of the passes that make meshes, the file has no collection and no mark, and the add-on does the pass. A change to Game
match and back makes the collections again. The blockers of the other paints are in the paint table.

What each mesh object has besides its materials (WOR-4029):

- **`StarBreaker NoDraw Faces`**, first in the modifier stack (after `StarBreaker Zones` of a character): it deletes the faces of the slots whose material the
  game does not draw. **`StarBreaker Glass Panes`**, next in the stack: it moves the faces of each `GlassPBR` slot with
  `alpha_config.cull_back` 0.5 mm along their normals. An object has one only when a face of its mesh has such a slot.
- **Their node groups** have the name of the modifier and the slots (`StarBreaker Glass Panes 0,3`). Objects with the
  same slots share one. The slots and the faces are those of the paint of the export: the add-on sets both modifiers
  again at a paint change.
- **`starbreaker_palette_id`** is the palette that the object wears: its own one or that of its material file, else the
  one of the ship, else the record for "no palette". The anchor of the object has only its own one, and so has an
  object with no material slot (a mesh with no faces).
- **`starbreaker_ui_default_state_is_off`** (`true`) is on an object whose own UI binding has `default_state_is_off`.
  An object whose UI only a child of the scene with the same mesh has does not have it.

The step then has its mark, `"materials": 1` in `starbreaker_ready` beside `passes` (WOR-4023). With every mark the
add-on does nothing on the first load. There is no mark when:

- one slot of an object with a material file has no finished material,
- a mesh that needs one of the two modifiers cannot be read, or
- an object has no UI of its own, and the UI of a child of the scene with the same mesh is off or shows only from
  the pilot's seat.

A pass with nothing to do is finished too. `starbreaker_translation_report` counts the finished materials, the
cards included, and lists each hand-made one in `fallbacks` (`family`, `material`, `reason`, `source`, `submaterial`).

What a character adds (WOR-3711):

- **A texture that is read at a level** (the card discard of hair): `scene.blend` has the mip images
  as packed PNG files and the group that blends them. Levels: `starbreaker-nodes/src/mip_chain.rs`.
- **Face controls and choices** (`character.controls`, `character.choices`): a finished material has the control
  nodes and texture slots that its panels set, with the values of the export.
- **Skin medium:** the meshes on one armature that scatter by random walk render as one mesh. The one with the
  most vertices is the host. Its last modifier `StarBreaker Skin Medium` joins the others, which then have drivers
  that keep them out of every ray, and the property `starbreaker_skin_medium_host`. A mesh
  whose materials have graphs of a light that does not scatter is no part of it. When every material of the
  medium is finished, `starbreaker_ready` has the pass `skin_media`. The add-on makes the medium again after a change of the
  outfit or the hair.

### scene.blend armatures

`scene.blend` gives each entity (the root and each child scene instance) that
has a skeleton its own armature object: the `.cga` NMC rig (one bone per node)
or the `.chr` / `.skin` skeleton of its mesh asset. Bone rests are the bind
frames in entity space, so the armature is a child of the entity's anchor
(`<object>_anchor`) with an identity local transform. The root entity's
armature is `<root entity>_armature` and carries the root's clips; a child's is
`<entity_name>_armature` (numbered when an entity repeats). An entity gets an
armature only when something below binds or links to it:

- A skinned mesh object gets an Armature modifier (`StarBreaker Armature`,
  after the modifiers for NoDraw faces and glass panes) to the armature, of the root entity or of its own entity,
  that holds the most of its joint names; the root wins a tie. A character's
  clothing binds to the body; a ship's skinned thruster or landing gear binds
  to its own skeleton.
- Every other NMC node object (mesh object or node empty) whose node has a
  bone of the same name (any case) in its own entity's armature has one Copy
  Transforms constraint: target the armature, subtarget the bone, owner and
  target space `LOCAL`, mix `AFTER_FULL`. The bone's pose is a delta in the
  node's own frame; with every bone at rest the constraint is the identity,
  so object animation (the add-on's clip playback on node objects) is
  unchanged, and posing a bone moves the part and its children (WOR-1612).
  Links never cross entities. A node named like its mesh asset (the asset's
  wrapper empty, the asset's outermost object, keeps that name) is written as
  `<name>_mesh` below the wrapper (directly, or under `<name>_scene_axes` in an
  interior rig); that object links to the bone `<name>` and the wrapper does
  not. Any other object named `<X>_mesh` is an ordinary node and links by its
  own name (WOR-1625).

### Interior containers

Each `interiors[]` entry (`interior_container_json`) carries `name`, optional
child-attachment parents (`parent_entity_name`, `parent_node_name`),
`palette_id`, `container_transform`, `placements[]`, `lights[]` (see
[Light Records](#light-records)), `environment_probes[]` (see
[Environment probes](#environment-probes-wor-1823)) and `fog_volumes[]` (see
[Fog volumes](#fog-volumes-wor-1965)). Each placement carries `cgf_path`,
`material_path`, `mesh_asset`, `material_sidecar`, `entity_class_guid`,
`transform`, `palette_id` (a per-placement palette that overrides the
container's: the socpak object's own per-object tint palette, or a
loadout-attached child's palette), and `ui_bindings[]`.

Placements also carry the container entity they are
(`pipeline/interior_entities.rs`, `socpak/entity_links.rs`):

- `entity_class_guid` — the entity class record the placement was spawned
  from: the `.soc` `EntityClassGUID` (also when the entity authors inline
  geometry, which overrides only the class geometry), or the record of a
  loadout-attached item; `null` for `IncludedObjects` geometry.
- `entity_id` — the `.soc` `EntityCryGUID`; `null` for `IncludedObjects`
  geometry and loadout-attached items. Ids are unique within one `interiors[]`
  entry only: a container instanced several times repeats its ids, so joins
  stay inside one entry.
- `links[]` — the ids the entity's `EntityLinks` target, in authored order
  (e.g. a door control panel links the door it operates). Targets that are not
  exported (light chipsets, cameras) remain in the list.
- `loadout_owner_entity_id`, `item_port_name` — for a loadout-attached item:
  the `entity_id` of the container entity whose loadout (directly or through
  nested items) attached it, and the port it occupies on its parent. An
  entity's inline `EntityComponentDefaultLoadout` replaces its class loadout
  (e.g. a door's control panels at `control_panel_a` / `control_panel_b`).
- `brush_key` — for `IncludedObjects` geometry: `<soc entry>#<index>`, the
  brush's index in its `.soc`'s object list. That index is the id a light's
  `GeomLink BrushID` names (see `geom_link_brush_key` in
  [Light Records](#light-records)). `null` for entities and loadout-attached
  items. Unique within one `interiors[]` entry only (WOR-1372).
  The index counts type-1 (brush) records only. This is verified only on an
  all-type-1 list (the Clipper's `base_int_body_main.soc`). Whether the
  engine's `BrushID` also counts type-7 / type-16 records placed between
  brushes is not yet known.

Animated placements (an `.cga` whose class has `SAnimationControllerParams`)
take their clips and Mannequin fragments from that class (see
[Animation Records](#animation-records)).

The `mesh_asset` of an interior `.cga` placement keeps the asset's NMC node
hierarchy, in GLB and in native `.blend`: each node with geometry is its own
object, named as the node (e.g. a door's `Door_Bulkhead`), because a clip's
bones are those node names (CRC32). In `scene.blend` each node object of the
placement gets its own anchor, as a loadout child does. An interior `.cgf`
stays one flat mesh object. In a native `.blend` asset an interior `.cga`
turns to scene axes at an empty `<asset>_scene_axes`, a child of the
asset's wrapper object and the parent of every source node; the wrapper stays
identity, so an importer that resets an interior template's root keeps the turn, and the source node transforms (what clips
animate) stay in the source frame. A source root node named as the asset is
then written as `<asset>_mesh`. An interior `.cgf` turns its vertices
(WOR-1540, WOR-1569).

`proximity_sensors[]` lists the container's walk-up triggers: entities whose
class has `SCItemProximitySensorParams` (recognised by that component, not by
class name). Each carries `entity_id`, `entity_class`, `entity_class_guid`,
`transform` (4×4 column-major, container-local: the frame of `placements[]`),
`volume`, `exit_delay` (seconds, the class's `exitDelay`) and `links[]` (the
ids the sensor drives, e.g. a door). `volume` is `{"kind": "box", "extent",
"offset"}` from `SCItemProximitySensorBoxParams`, as authored, in the sensor
frame. The `.soc` `Radius` of these entities equals `|extent|`, consistent
with a box spanning `offset ± extent`; the half-size reading is inferred from
that, not documented by the data. Other shape types are not exported (logged).

A door's interactions therefore join as: its placement `entity_id` ←
a panel placement's `links[]`, ← a panel placement's
`loadout_owner_entity_id`, ← a sensor's `links[]`.

`room_volumes[]` lists the extents of the rooms the container registers in
`<name>/metadata/entitycomponentroom.xml`, one entry per `AreaComponent`
segment that links a registered room GUID: `room` (GUID), `room_name` and
`source` (labels only), `transform` (4×4 column-major, segment space →
container-local space, the frame of `lights[]`), and `kind`: `box` (`box_min`,
`box_max`), `prism` (`points` in the segment XY plane, extruded along +Z by
`height` from the lowest point) or `trimesh` (`vertices`, three per
triangle). A light flagged `affects_this_area_only` is confined by the engine
to the area it sits in; the volumes let a consumer make that decision. The
array is empty when the container registers no rooms. A point on a shared
edge or vertex of a `trimesh` must be counted once: `RoomVolume::contains`
(`socpak/room_containment.rs`) casts +Z and breaks edge ties symbolically.

#### Environment probes (WOR-1823)

`environment_probes[]` lists the container's baked environment probes: the
`EnvironmentProbe` nodes in a light group's `BakedInLights`, each with an
`EntityComponentEnvironmentLight` (`socpak/environment_probe.rs`,
`decomposed_env_probes.rs`). The array is empty when the container has none,
and when the export skips lights. Additive: older consumers ignore it.

With GI off, the engine's only indoor fill is the probe:
`ambientAcc += DiffuseCube(projectorMatrix · n) · light.color · probeWeight`
(`TiledLight_SampleDiffuseProbe_Default`, `MergedTiledShadingUtility`), where
`light.color` is the active state's intensity (× colour). The specular term samples
the specular cube at mip `MAXMIP · (1 − gloss)` along the box-parallax-corrected
reflection vector, × intensity × `specular_multiplier`
(`TiledLight_SampleSpecularProbe_Default`). Evidence and the measured fill on the
Clipper: `docs/engine-light-ambient-exposure-rule.md`, section 1 "The deep-space
interior, closed doors".

Each entry:

- `name`, `entity_id` (the node's `EntityCryGUID`), `group` (the light group's
  entity `Name`).
- `position`, `rotation` (`[w, x, y, z]`), `transform_basis`
  (`"cryengine_z_up"`): container-local, the frame of `lights[]`, composed
  from the group transform and the node's `RelativeXForm` exactly as a baked-in
  lamp.
- `active` (component `active`), `runtime` (`runtimeParams.enable`: the engine
  captures this probe at run time and the exported cubes, if any, are not what it
  shows), `affects_this_area_only`, `sort_priority`.
- `box_size_m` — `sizeParams` `sizeX/Y/Z` in metres, as authored, in the
  probe frame; `global` (`sizeParams.global`). CryEngine's box probe reads these
  as full edge lengths centred on the probe (Lumberyard `EnvironmentProbe`:
  extents = size / 2); not confirmed from Star Engine code.
- `attenuation_falloff_max` (`miscParams.attenuationFalloffMax`, the fade band
  at the box edge; the engine's exact falloff curve is not yet read).
- `specular_multiplier` (`miscParams.specularMultiplier`).
- `box_projection` (`projectionParams.boxProject`), `box_projection_size_m`
  (`boxSizeX/Y/Z`, metres): the parallax box of the specular lookup.
- `active_state` (`"defaultState"` when authored, else empty), `intensity`,
  `color` (the active state's), and `states`: every authored state
  (`defaultState`, `auxiliaryState`, `emergencyState`, `cinematicState`; missing
  ones absent) with `intensity`, `color` (linear RGB) and `cubemap_override`
  (`cubemapTextureOverride`, `null` when empty; the override cube is not
  exported).
- `cubemap_source` — `miscParams.cubemapTexture` as authored; `null` when empty
  (a run-time probe, e.g. the hangar's; it has no baked cube to export).
- `specular_cube` — export-root-relative `.exr` of `cubemap_source`
  (`*_cm.dds`); `diffuse_cube` — the `.exr` of the diffuse irradiance cube baked
  beside it (`<x>_cm.dds` → `<x>_cm_diff.dds`). Each is `null` when there is no
  source or it could not be read or decoded (logged). The cubes ship inside the
  container's socpak (which mounts at its own directory: `…/<name>.socpak`
  serves `…/<name>/…`); a cube the socpak does not hold is read from the P4k.
- `cube_layout` — `"dds_faces_stacked_y"`: the `.exr` is half-float RGB, mip 0
  only, width = face size, height = 6 × face size, faces top to bottom in DDS
  order `+X, −X, +Y, −Y, +Z, −Z`, each face in its stored row order (the D3D
  cube face orientation). Decoded byte-exact against OpenImageIO on the
  Clipper's habitation cubes. The specular cube's lower mips are not exported; a
  consumer that wants `MAXMIP · (1 − gloss)` filters mip 0.

The engine samples the cube with `projectorMatrix · n`; `projectorMatrix` is a
CPU constant, not in the shader cache. The cube's +X/+Y/+Z faces look down the
probe's own +X/+Y/+Z axes (`probe_axes`), confirmed by structure on the
Clipper (WOR-1903): six 90° Cycles views from each probe centre, compared per
pixel with the cube read through each of the 48 signed axis maps, match
`probe_axes` best (habitation corr 0.44, medbay 0.48; next best 0.25 / 0.26).
The D3D Y-up reading (cube +Y = probe +Z, `y_up`) scores 0.06 / −0.09: the
Blender add-on read it that way from WOR-1825 until WOR-1907, which put the
wrong part of the room on each surface. Brightness tests (WOR-1818, WOR-1825)
could not tell the two apart, because a rotation keeps the cube's total energy.
The add-on's reading is `runtime/env_probe_utils.py` `CUBE_FROM_PROBE`, chosen
by `ENV_PROBE_CUBE_CONVENTION`. The exporter writes the cube as stored.

#### Fog volumes (WOR-1965)

`fog_volumes[]` lists the container's authored fog volumes: the top-level `.soc`
entities with a `FogVolume` render-proxy child (`socpak/fog_volume.rs`). The
engine adds their in-scatter and transmittance to the scene through its froxel
volumetric fog (`VolFog_Texture`, applied by `GlassPBR` and the
`CombineVolumetrics` pass). The array is empty when the container has none, and
when the export skips lights (fog is only visible when lit). Additive: older
consumers ignore it.

Each entry:

- `name`, `entity_id` (`EntityCryGUID`), `entity_class_guid`
  (`EntityClassGUID`, the record that gives the defaults).
- `position`, `rotation` (`[w, x, y, z]`), `scale` (entity `Scale`, as
  authored), `transform_basis` (`"cryengine_z_up"`): container-local, the frame
  of `lights[]`.
- `defaults_record` — the name of the class record whose
  `FogVolumeComponentParams` gave the defaults (e.g.
  `EntityClassDefinition.FogVolume`); `null` when it was not found (logged), and
  then `params` holds only the authored fields.
- `params` — every `FogVolumeComponentParams` field, resolved: DataCore field
  names and nesting, without `_Type_` tags. Today that is `active`,
  `volumeType`, `size` (`{x, y, z}`), `color` (`{r, g, b}`), `hdrDynamic`,
  `useGlobalFogColor`, `globalDensity`, `densityOffset`, `fallOffDirLong`,
  `fallOffDirLati`, `fallOffShift`, `fallOffScale`, `softEdges`, `rampStart`,
  `rampEnd`, `rampInfluence`, `densityNoiseScale`, `densityNoiseOffset`,
  `densityNoiseTimeFrequency`, `densityNoiseSize` (`{x, y, z}`),
  `densityNoiseWindInfluence`, `affectsThisAreaOnly`, `maxDistance`. The list
  follows the record: a field added in DataCore appears without an exporter
  change.

Resolution: the `.soc` `PropertiesDataCore` component is a delta
(`__fullyInstanced="0"`). It holds only the attributes that differ from the
class record, also inside nested values: the Clipper's coloured volume writes
`<color g="0.402" b="0.250"/>`, so `r` is the record's (1.0), not 0. An entity
with no `PropertiesDataCore` (the Clipper's `FogVolume-008` / `-009`) is the
record component unchanged. Each authored value takes the JSON type of the
record value it replaces (bool, integer or float).

`size` is read as full edge lengths centred on the entity (the volume spans
`±size/2` in the entity frame). Evidence: the `.soc` `Radius` of each volume
equals `|size / 2|` (Clipper `FogVolume-001`, size 4 × 5 × 3: radius 3.5355;
`-008` at the record size 1 × 1 × 1: radius 0.866). In CryEngine `volumeType` 0
is an ellipsoid and 1 a box. That is from CryEngine, not yet confirmed from Star
Engine code. The density, falloff and noise formulas are not yet read from the
shader source.

### Engine-glow controls

`controls.engine_glow` is additive metadata for engine-emission tuning in
importers:

- `label` (`"Engine Glow"`) and `units` (`"material_property_glow"`): the value
  written to the material's **Glow** property, not lumens, normalized thrust,
  or the multiplier's input parameter
- range metadata (`min_strength`, `max_strength`, `default_strength`) derived
  from the authored modifier chains as described below
- `targets[]` keyed by `mesh_asset` + `material_sidecar` + `source_material_index`
  (deduplicated on those plus `geometry_path`)
- each target also carries `entity_name` and `geometry_path` (source evidence
  for the target entity) and the informative labels `submaterial_name` and
  `blender_material_name`
- target records come only from child entities whose DataCore
  `Category` is `Thruster` **and** whose `SAttachableComponentParams.AttachDef.Type`
  is `MainThruster` (`should_export_engine_glow_targets`), and only from
  an enabled DataCore `SEntityComponentEffects.entityEffects.materialEffects`
  link writing `materialProperty = Glow`. Static emission alone never qualifies.
  A named `subMeshName` joins exactly (case-insensitive) to the owning entity's
  NMC node, then to source material IDs. Empty and `"*"` selectors apply to the
  owning entity's entire mesh; they do not require an NMC node name.
  Both enabled `tagEffects` and `triggerEffects` are supported. A node-level
  write qualifies only glow-capable slots: forward-rendered Illum/HardSurface
  (`MtlFlags & 0x8000`), or a material with an `EMITTANCE_MAP` /
  `MACRO_EMISSIVE_MAP` feature token. Deferred materials without those sources
  do not become targets merely by sharing the node. Neither material names nor
  texture names are emission evidence. Dynamic bindings do not change static
  sidecar emission strength
- each target has `property_links[]`, preserving `effect_kind` (`tagEffects` or
  `triggerEffects`), `effect_index`, `property_link_index`, `submesh_name`,
  `parameter_record_id`, `tag_record_id`, and the ordered `modifiers[]` chain.
  The supported modifiers are `{kind:"multiplier", multiplier:...}`,
  `{kind:"min_max", minimum:..., maximum:...}`, and
  `{kind:"override_value", override_value:...}`. Unknown or malformed modifier
  types fail export
- per-target `multiplier[]`, `minimum[]`, and `maximum[]` are parallel arrays
  aligned with `property_links[]`, so several tag effects retain separate values
  on one material target. The same summary fields occur on each link.
  `multiplier` is the product of its authored multipliers (null if none);
  `minimum` / `maximum` are output bounds after applying the ordered chain,
  with null for an unbounded/unauthored bound. An override sets both bounds to
  the finite authored value at its position in the chain. Later modifiers apply
  to that value. Multipliers are dimensionless. Override values, output bounds,
  and `static_glow` use Glow property units

Control bounds are the union of the individual link output ranges: the lowest
minimum and highest maximum, or null when any contributing bound is unknown.
The manual control's initial `default_strength` is the derived lower bound (also
null if unknown), not a prediction of the active game tag or idle thrust.

`default_state` (WOR-1958) is the engine state of the exported ship: always
`"idle"`. Every link is a `tagEffects` / `triggerEffects` entry
(`EntityEffectSystem_MaterialTagEffect`), which the engine applies only while
its tag (e.g. `Thrust`, `AfterBurn`) is set on the entity. An idle ship has no
tag set, so no link writes Glow and each target renders its `static_glow`
(the material's own Glow, usually 0: a dark nozzle). Importers must start in
that state and must not write `default_strength` into the targets until the
user turns the control on; `default_strength` is then the slider's first
value. Packages without `default_state` predate this field and have the same
meaning.
Every target has at least one authored property link; `static_glow` only records
the material's original value and does not supply control bounds.
There is no invented input-parameter domain or display cap; very
large authored clamp maxima are preserved verbatim. Importers must handle null
bounds and must not sum mutually exclusive effects just because both are listed.
Evaluating game tags and their input parameters remains runtime behaviour.

### Decal texture coordinates from LOD1 (WOR-3616)

A decal's `UVMap` holds the LOD0 coordinates of the game file, with one
exception. In a few files a tool unwrapped a whole LOD0 node again, so its
decals no longer lie on their stamps in the texture. At LOD 0 the exporter
finds these decals (`pipeline/decal_lod_uvs.rs`) and writes the coordinates and
game tangents of the LOD1 face under each of their faces. The shape is that of
LOD0. The vertex count can grow, where LOD1 has a texture seam. No name,
property or layer changes.

### Decal host split (WOR-2500)

A relief-only POM decal face shades as the host surface under it. The mesh
`.blend` asset carries that binding, so no copy of the linked
mesh is needed for it (`pipeline/blend_assembly/decal_host.rs`).

- **Roles.** A POM decal slot is a MeshDecal with
  `PARALLAX_OCCLUSION_MAPPING`, or an Illum with `DECAL` and
  `PARALLAX_OCCLUSION_MAPPING`. An Illum relief decal without parallax counts as
  one too (WOR-3538): it has `DECAL` and the `MtlFlags` bit 0x20000000, and no
  colour art and no emissive colour (`shader_graph/relief_decal.rs`). A host slot is any other family except
  MeshDecal, GlassPBR, Hologram, HologramCIG, Shield_Holo, UIMesh and NoDraw
  (unknown families are hosts). A NoDraw surface is never drawn, so a decal
  bound to it would vanish (WOR-3239). An Illum is a host when its pass
  writes the G-buffer, and not when it blends (a decal, an additive glow, an
  opacity below 1; WOR-3172). An importer that cannot draw a clone of an Illum
  host keeps the decal's own material on that slot.
- **Border cut** (WOR-2527, WOR-2488). Before the
  binding, a POM decal face that lies across a host border is cut along it
  (`decal_host_split.rs`). A host border is a host edge with one host face,
  or with host faces of different materials; border edges join into chains.
  Edges are matched by position, not vertex index, so a UV or normal seam
  (vertex copies at one position) inside one host material is no border. A face is cut along each chain run that crosses it, and a cut
  corner blends the face's own corner values (UVs, normals, colour, skin), so
  the decal keeps its UVs and authored normals. The parts are triangulated in
  the place of their face; the submesh ranges grow with them. The GLB keeps
  these triangles. The `.blend` writer joins the triangles of each part back
  into one polygon (`polygons.rs`, WOR-2582), so no needle triangle at a cut
  corner can flip under the decal offset; a part whose outline is not one
  closed loop stays triangles. A light (an opaque `Illum` that glows) whose
  closed border lies inside one face meets no edge of it; that face is first cut
  in two through the middle of the light, so the border then cuts the light out
  and a copy of the surface beside it does not hide it (WOR-3643). A light that
  blends (a glow card: additive, or an opacity below 1) is no host, but its
  border cuts a relief face too, so a relief part lies over the light or beside
  it, not both (WOR-3725).
- **Binding.** Per mesh object (per NMC node mesh in a hierarchy asset), each
  POM decal part takes the host triangle straight under it, as the add-on
  does. A part is the triangles the cut wrote for one polygon (a cut part, or
  an uncut triangle); the cut records the part of each triangle and the writer
  carries it through the node subsets (WOR-2531). The lookup starts at the
  centre of the part's largest triangle: the first hit of a ray down that
  triangle's normal, no further than the part's size (the largest distance of a
  corner from its first corner). A surface above the decal wins when nothing is
  below, or when it is within 5 mm, the decal lift of a large hull, which draws
  the decal over it (WOR-3323, WOR-3163). With more than one
  within 5 mm the top one wins, also when another is nearer: it is the one that
  shows, and a copy of one below would hide it (WOR-3636).
  Objects with a 1 mm lift share the file; there a surface 1 to 5 mm above hides
  the decal, so its host does not show. That top surface can be a narrow part
  that crosses the decal. It wins only when its material is the surface (by this
  same rule at each point) of at least as much of the part's area as the
  nearest surface, below or up to 1 mm above; else the part takes that one (WOR-3532).
  A host more than 5 mm below the centre is not under the decal there (curved
  paint can pass over the centre just out of the lift's reach): the part then takes
  the surface with the largest share of its area, by the same rule at each point,
  with the triangle at the point nearest the centre. Only points where that surface
  is within 5 mm of the part count, so a surface the decal does not lie on, such as
  a part of the frame, does not replace the host at the centre (WOR-3553).
  A host triangle that faces away from the decal (the back of a surface) is
  not a hit: the ray goes on through it (WOR-2659, WOR-2657). A part that no ray meets takes the host triangle whose surface is closest to
  that centre, no further than the part's size either; with none that near, the
  part keeps its slot (WOR-3172). All triangles of a part take the same host, so a small or
  sliver triangle of a cut part does not bind alone to a nearer host beside it.
  A degenerate host triangle binds nothing; the part keeps its slot.
  So does a part whose host is a light when the copy would not look like the light on
  more than half of the area over it: a UV more than 0.05 from the light's own (whole
  repeats apart), or a vertex colour channel more than 0.05 of its range, if the light
  reads vertex colours. A copy carries the values of one triangle to the corners of the part; a
  ring that glows only along its middle would then be dark (WOR-3643).
- **Painted markings under a relief face** (WOR-3323). A bound face is drawn as
  an opaque copy of its host, so it would hide a decal that paints its own
  colour between the two (`decal_paint.rs`). A relief decal is no such decal,
  also without parallax (WOR-3538). Such a decal counts where its
  `TexSlot1` alpha is at least one half, and only when most of its visible
  texels are nearly opaque (dirt streaks are not); a decal with no `TexSlot1`
  file, or a `TexMod` on it, does not count. A stencil decal that names
  `$TintPaletteDecal` (a ship name, an emblem) counts where the decal texture
  of at least one palette of the ship has a colour channel of at least one half
  (WOR-3692): paints with other palettes share the mesh asset, so no single
  palette decides. The palettes are those of the ship, of its paints and of its
  parts, and the defaults of its materials (`paint_art.rs`). The decal counts on
  its whole card (WOR-3494) where they are not known (a part with a material file
  that is not the ship's own, an interior placement), where a texture does not
  read, and where `StencilTiling` is not 1. The faces of a relief-only
  POM decal (MeshDecal, or Illum since WOR-3528) that join at a corner position and UV are one stamp. When the
  stamp covers (by its own `TexSlot1` alpha) such paint of the same mesh object,
  more than 0.005 mm below it and less than 1 mm under the host surface (5 mm, the
  lift above, where the host lies above the relief face; WOR-3532), on 3 % or
  more of its covered area, the whole stamp binds nothing: it keeps its slot,
  and the importer multiplies it over what is below. "Below" is as drawn, at a lift of
  1 mm or 5 mm: each corner goes up along its own vertex normal, so a card with corners on
  bevels rises less than flat relief (WOR-3874). A light (an `Illum` that
  glows: opaque, blended (WOR-3725) or a colour decal) counts as such paint. One
  that is no decal is not lifted (but see "Lamps that blend"): it counts only where it lies over the host surface, and up to 5 mm
  above the relief face, because the lift moves the relief over it. One that is
  the host surface itself does not count: the copy glows too. In an
  asset written as one object per node, the paint and lights of the other nodes
  count too, in the rest pose (WOR-3597). The importer draws the copy opaque
  wherever the relief's alpha is above 0, so over a light the relief covers
  there. Over paint it covers from an alpha of one half, or from half the
  strongest alpha of the stamp when that is lower: the soft rim of a strong
  relief does not count. The 3 % holds for lights and for paint apart, and
  also for both together where the relief's alpha is at least one half (WOR-3629).
- **Slots.** Each (decal slot, host slot) pair that binds gets one extra
  material slot, appended after the mesh's own slots in sorted pair order. The
  extra slot repeats the decal slot's material; the bound faces move to it.
- **`starbreaker_decal_host_slots`** (mesh ID property, int array): one entry
  per mesh slot, the host slot of an extra slot, else -1. It is written on
  every mesh with a POM decal face, all -1 when nothing binds.
- **Native library paths.** Decomposed entity libraries put a versioned
  material layout ID before the LOD suffix. The ID covers the full source
  material path, the ordered authored slots, hidden-face policy, and
  decal and host-cut inputs, with the palette decal textures of the ship where
  the split reads them (WOR-3692), and with the lift rules of the other paints where one
  needs a `starbreaker_decal_offset_<n>` group (WOR-4052). A decal slot that shares its name
  with another slot also changes the ID, because the lift goes by slot number (WOR-4135). A library for an interior placement also has
  its own identity because its mesh is written in a different space.
  Consume the exact `mesh_asset` in the scene manifest. CHF character
  outfit paths follow the separate character catalogue contract. Run a
  full export before a UI-only refresh when a package's mesh references would
  change or these libraries are missing.
- **Authored IDs.** A native library's material datablock carries
  `starbreaker_source_material_id` (int) when the submesh has an authored
  material ID. Extra decal slots repeat the decal's material and keep its ID.
  `starbreaker_decal_host_material_ids` (mesh ID property, int array) gives
  the authored ID of the host at each extra slot. An entry is -1 when that
  slot has no bound host with an authored ID.
  In `scene.blend`, a local mesh object carries `starbreaker_source_material_ids`
  (int array): the authored ID of each slot of the mesh it links, as that library
  file holds it, else -1. It is absent when the file holds none. The placeholder
  materials are shared by name, so they carry no ID.
- **Corner layers**, written only when a face binds: `starbreaker_decal_host_uv`
  and `starbreaker_decal_host_uv2` (FLOAT2, Blender UV space) and
  `starbreaker_decal_host_color` (BYTE_COLOR), each present when the mesh has
  the matching `UVMap` / `UVMap.001` / `Color` layer. A bound decal corner holds
  the host face's value at the corner's plane-barycentric weights in the host
  triangle (extrapolated past its edges); colour RGB is interpolated in linear
  space and clamped, alpha as stored. Every other corner repeats its own plain
  value. The decal's own `UVMap`, `UVMap.001` and `Color` are unchanged: host
  nodes read the `starbreaker_decal_host_*` layers, decal nodes the plain ones.
- The mesh file has one mesh at a time. The step that writes `scene.blend` binds a relief
  POM face whose first host is another object to that object's host
  (`crates/starbreaker-blend/src/relief_hosts.rs`, WOR-2528): it adds a slot
  (listed in the mesh prop `starbreaker_decal_foreign_host_slots`) and
  writes the host corner layers of that face by the same rule. Before that, a
  face that lies across another object's host border is cut along it, by the
  border-cut rule above (WOR-2594), so each
  part binds to the host under it. A stamp whose copy would hide a light or a
  painted marking, on any object, is not bound and keeps the multiply overlay; so
  is each face whose copy would close a hole with an item mounted more
  than 5 mm down in it (another `starbreaker_attachment_instance`), but not the rest of
  its stamp (WOR-3529; what is a hole: WOR-3766). A face that has no host clone
  and lies mostly over a light (also one that blends) draws nothing, because the overlay would darken
  the glow (WOR-3689).
- **`starbreaker_decal_tangent`** (corner layer, FLOAT_COLOR, WOR-2618):
  written on every mesh with a POM decal face whose geometry has game vertex
  tangents, whether or not a face binds. Each corner holds its vertex's game
  tangent: the axis in object space (xyz, unit length) and the bitangent sign
  (w, +1 or -1; bitangent = w * cross(normal, tangent), along rising game V,
  which is falling Blender V). A vertex the border cut adds holds the
  normalised weighted blend of the edge's tangents and the sign of the heavier
  end. The decal material builds its tangent frame (decal normal map, POM UV
  frame) from it, not from MikkTSpace on `UVMap`: a decal face's half-float
  UVs can have zero area, where MikkTSpace is undefined.
- **`starbreaker_decal_source_size`** (corner layer, FLOAT, WOR-4195): written when
  the border cut cut a face of the mesh and a part of it has no host in the mesh. Each
  corner of such a part holds the size of the face it was cut from (the largest distance
  of a corner from the first one, in metres), every other corner 0. The search for a host in another object reaches that
  far, so a small part finds the hull that the whole face lies over. The add-on does
  not read it.
- **`starbreaker_decal_host_cut`** (mesh ID property, int 19): written on every
  mesh with a POM decal face; it marks the border cut, the ray binding and
  each cut part written as one polygon (WOR-2582). Value 1 marked cut parts
  written as triangles; value 2 an older binding, where no Illum surface was a
  host and the closest host had no distance limit (WOR-3172); value 3 a binding
  without the two rules of WOR-3323 (painted markings under a relief face, a host
  just above the face); value 4 one where a name from the palette did not count
  as a painted marking (WOR-3494); value 5 a binding that left relief decals with
  a tint mask out of the first of these rules (WOR-3402); value 6 one that left
  Illum relief decals out of it (WOR-3528); value 7 one with a 1 mm limit, not
  5 mm, for the host above a face and the marking under such a host, and so
  without the area test of a host more than 1 mm above (WOR-3532); value 8 one
  that gave Illum relief decals without parallax no host (WOR-3538); value 9 one
  that kept a host far below the centre of a face when another surface has the
  larger share of the face (WOR-3553); value 10 one where lights, the markings of
  other nodes and markings 0.005 to 0.1 mm under the relief did not count (WOR-3597);
  value 11 one where the relief counted only from an alpha of one half (WOR-3629);
  value 12 one where the nearest surface within the lift was the host, not the top one (WOR-3636);
  value 13 one that left a light inside a relief face under a copy of the surface
  beside it, gave relief on a light a copy that did not look like it, and missed a border that
  crosses a face just at a corner of it (WOR-3643); value 14 one where a light that
  blends did not count, and was not lifted with the relief under it (WOR-3725);
  value 15 one where such a light was not moved over the relief above it (WOR-3768);
  value 16 one where an opaque light was not lifted with a mark under it that draws its
  own surface, and such a mark counted as relief (WOR-3831); value 17 one that compared
  the stored places of a marking and the relief, not the drawn ones (WOR-3874); value 18 one
  that gave relief beside a light a copy of it, when the light was the only host near, and had no
  `starbreaker_decal_source_size` (WOR-4195).
- A mesh asset on disk with a POM decal face but no
  `starbreaker_decal_host_slots`, or a `starbreaker_decal_host_cut` that is
  not 19, or (with game tangents) no `starbreaker_decal_tangent`, is written again.

## Light Records

Schema v2 exports attached vehicle light groups in `root_entity.lights` and
`children[].lights`. Lights without a resolved group helper remain in
`interiors[].lights`; a source light occurs **once**, never in both arrays.
All entity arrays are emitted (empty when none). Standalone SOC packages retain
the container representation. Schema-v1 consumers must add entity light-array
support before consuming v2 scenes.

Vehicle discovery follows DataCore `VehicleComponentParams.objectContainers`
and loadout children. In current game builds, the MultiLight XML port can be
unequipped: actual groups are authored as SOC `SLightGroupComponentParams`
with baked `LightComponentParams`, not as a ship-specific equipped light item.
`root_entity.vehicle_light_ports` and `children[].vehicle_light_ports` preserve each owner's XML ports and their
`attachment_points` map (point name -> bone), including modification overrides.
Explicit SOC group helpers take precedence over XML attachment-point mappings.
Do not infer a missing item, light, helper or colour from an asset name.

Entity light records add `owner_entity`, `source_container`,
`source_container_index`, `source_light_index`, `source_parent_node_name`,
`parent_node_name` (actual resolved NMC node), `parent_local_position` and
`parent_local_rotation`. Their flat position/rotation are **owner-entity local**;
parent-local values are an equivalent transform for attaching the light to an
animated helper. Apply either the entity-local transform or the parent-local
transform under that helper, never both. Interior light records retain their
container-local transforms and add the same source indices. Those indices join
the metadata-only `entity_light_catalogue` with an export using the same options;
they are not persistent IDs across source builds or export-option changes.

`attachment` is null for single lights, or contains the source `group`, optional
`helper`, and optional `attachment_point` parsed from SOC `TileAttachmentParams`.
A light group stands at its `.soc` position in the frame of its container, with
the lamps of that container. A group can also name an item port
(`TileAttachmentParams@ItemPortName`) of the container descriptor (`<name>.xml`,
`TileItemPortEntries/ItemPort`). The `interactionOffset` of these ports is in the
frame of the owner entity for some containers and in an unrelated frame for
others (12 m beside the MPUV-1T), so the ports place the groups only when they
are proven right: they put at least one group within 1.5 cm of the hull node its
`helper` names, and the `.soc` positions put none there (WOR-3585). Then each
group with a port moves so that its origin is on the port; its lights keep their
offsets from that origin and their orientation (the descriptor ports carry no
usable rotation). When no group is within 1.5 cm of its node, not in the frame of
the container, not in the frame of the ship and not by its port, but more than
half of the named nodes, and at least two, are missed by one common vector longer
than 5 cm, the lights of the container move by that vector (2.8 m on the 100i,
38.9 m on the 890 Jump, WOR-3594). Its meshes do not move, and a light group that
drives one of them (`geom_link_brush_key`) stays with it.
This applies to the containers listed directly on an entity's
`VehicleComponentParams.objectContainers`; groups in nested child containers
and in containers of loadout children always keep their `.soc` placement.
A helper-parented container's `container_transform` is relative to that
helper (`parent_node_name` of `parent_entity_name`); the bundled GLB hangs
the container node under the helper node, or under the owner entity node
when the container names no helper, and falls back to the scene root with a
warning only when neither node exists.
A container of the root entity that names a bone but is drawn in the ship's
frame is exported without a parent, so its `container_transform` is in the
ship's frame. It is one when its light groups stand at their
`EntityComponentLightGroup@helper` hull nodes without the bone, unless the bone
is at the origin of the hull part it hangs on (WOR-3576). Then the container
keeps its bone, but each light group that stands at the `helper` node of another
part is placed there, in the ship's frame, with the lamps its lights drive
(`GeomLink`): in the MPUV-1T the lights of the nose and the headlights, not those
of the body (WOR-3595). Their positions in the container are written relative to
the bone like the others.
A missing or ambiguous helper leaves the light in its original container and
emits a diagnostic; the exporter does not substitute the origin. Empty groups
produce no fallback lights. The catalogue keeps all lights and their resolved
entity positions, including lights retained in interior arrays by the exporter.
Catalogue projector references are source paths; exported references are images.

Each light record (built in `decomposed.rs` from the `LightInfo` parsed in
`socpak.rs`) carries:

- `name`, `light_type` (the raw source type: `Omni`, `SoftOmni`, `Projector`,
  `Ambient`, …), and `semantic_light_kind` (a normalized reusable kind:
  `point`, `spot`, `area`, `sun`, or `ambient_proxy`)
- `position`, `rotation` (quaternion `[w, x, y, z]`), and `direction_sc` (the
  normalized SC-space forward direction, so consumers need not derive a
  spotlight axis from the quaternion), all in the basis named by
  `transform_basis` (`"cryengine_z_up"`). The Blender addon applies the axis
  conversion and the spot-axis basis correction.
- `color` (linear RGB; derived from the active state's temperature when the
  component sets `useTemperature`)
- `intensity_raw` (the authored CryEngine intensity of the active state),
  `intensity_unit` (`"cryengine_authored_intensity"`), and
  `intensity_candela_proxy` (the exporter's candela-style scaled value);
  `intensity` is a legacy alias of `intensity_candela_proxy`.
  `intensity_candela_proxy_model = "raw_x1500"` labels the retained compatibility
  recipe, **not physical candelas**. Ambient proxies still apply the existing
  `glow_multiplier × 0.25` gain after ×1500; this change does not recalibrate it.
- `radius` and its explicit metric duplicate `radius_m` (attenuation radius in
  metres)
- `inner_angle` / `outer_angle` for projectors: **half-angles** in degrees
  (`outer = FOV / 2`, `inner = 0.8 × outer`). A Planar light with a
  `projectorParams.FOV` has `outer_angle = FOV / 2` and `inner_angle = null`
  (WOR-2108): the engine gives it a spot cone whose falloff comes from `outer`
  alone (`docs/engine-light-ambient-exposure-rule.md`, "Planar lights").
  `null` for other types
- `projector_texture` for projector gobos: the export-root-relative path of
  the exported texture, `.exr` when the source is HDR (BC6H), otherwise `.png`
  (a white PNG fallback if both fail); `null` for non-projector lights
- `light_style`, the active state's authored style (also retained per state)
- `active_state` and a `states` map capturing every authored CryEngine state
  (`offState`, `defaultState`, `auxiliaryState`, `emergencyState`,
  `cinematicState`; missing states are absent). An authored `defaultState` is
  always active, including intensity **0**; its colour, style and intensity
  populate the flat fields. Only when defaultState is absent, select the first
  positive-intensity state in `auxiliary → emergency → cinematic` order.
  If none qualifies, `active_state` is empty and the flat intensity is zero. The full map lets the Blender addon switch between
  states at runtime without re-exporting.

Each `states` entry carries `intensity_raw`, `intensity_unit`, `intensity_cd`,
`intensity_candela_proxy`, `intensity_candela_proxy_model` (`"raw_x1500"`),
`temperature` (Kelvin), `use_temperature`, `color`,
`light_style` (the authored CryEngine light-style id, e.g. strobe patterns;
its curve is in the top-level `light_styles` table, below),
and `preset_tag` (an optional authored preset tag such as `fast` / `slow`).
`temperature` and `use_temperature` exist only per state, not on the flat
record. Background on the light data: `docs/star-citizen-lighting-research.md`.

The following component fields appear in all three scene light arrays,
the metadata-only light catalogue, and each
bundled GLB `KHR_lights_punctual.lights[].extras` record:

Sparse entity components are overrides of their `EntityClassDefinition` record.
At export time, the `LightComponentParams` record is read from DataCore and
merged attribute by attribute, including nested state, size, shadow, fade and
miscellaneous parameters. Explicit zeroes, false flags and empty strings override
class values. Missing state intensity inherits the matching class state; it is
never interpreted as an authored zero. Class states also participate in default
state selection. Low-level SOC parsing without DataCore retains the unresolved
source for the export pass.

The final column below applies only when both the component and class lack the
attribute.

| JSON field | Authored source | Missing attribute |
| --- | --- | --- |
| `bulb_radius_m` | `sizeParams.bulbRadius` | 0.05 m (CryEngine Light.lua default) |
| `plane_width_m`, `plane_height_m` | `sizeParams.planeWidth`, `planeHeight` | null |
| `shadow_casting` | `shadowParams.shadowCasting` | null |
| `max_shadow_cast_distance_m` | `shadowParams.maxShadowCastDist` | null |
| `affects_this_area_only`, `affect_gi` | component `affectsThisAreaOnly`, resolved `affectGI` | null |
| `affects_objects`, `affects_fog` | component `affectsObjects`, `affectsFog` | null |
| `attenuation_tweak` | `miscParams.attenuationTweak` | 1.0 |
| `plane_softness` | `miscParams.planeSoftness` | null |
| `fade_min_distance_m`, `fade_max_distance_m` | `fadeParams.minDistance`, `maxDistance` | null |
| `fade_min_fade_m`, `fade_max_fade_m` | `fadeParams.minFade`, `maxFade` (WOR-2014, additive) | null |
| `importance` | component `importance` (integer or DataCore enum option index) | null |
| `glow_multiplier` | `miscParams.glowMultiplier` | null |
| `link_ignores_color` | `miscParams.linkIgnoresColor` (WOR-1524, additive) | null |
| `specular_multiplier` | `miscParams.specularMultiplier` (WOR-1576, additive) | null |
| `style_animation_speed` | `styleParams.animationSpeed` (WOR-2150, additive) | null |
| `style_animation_phase` | `styleParams.animationPhase` (WOR-2150, additive) | null |
| `style_random_animation_phase` | `styleParams.randomAnimationPhase` (WOR-2150, additive) | null |
| `geom_link_brush_key` | baked light's `<GeomLink BrushID="N"/>` | null |
| `clip_box` | `clipBoxParams.useClipBox` with the baked light's `RelativeClipBounds` + `ClipFadeAABB` | null |

The four `fade_*` fields (WOR-2014, the fade widths additive) are the raw
`LightFadeParams` of the light: the engine dims a lamp by its distance `d` to
the camera. Measured on Clipper captures (WOR-1966, 58 lamps), the factor is a
near fade-in over `[fade_min_distance_m, fade_min_distance_m + fade_min_fade_m]`
times a far fade-out over `[fade_max_distance_m - fade_max_fade_m,
fade_max_distance_m]`, each smoothstep-shaped. They inherit like the other
fields (class component, then the soc override, attribute by attribute). A null
field means not authored: apply no fade on that side. The exporter writes no
default and bakes no fade into the light power; this is an engine distance rule,
so the add-on applies it in `GAME_MATCH` only.

### `light_styles` (WOR-2150, additive)

scene.json has a top-level `light_styles` object: the engine curve of every
style id that a `light_style` field of the scene names (flat or per state, in
any light array), keyed by the id as a string. A light state's `lightStyle`
selects a `Style` of `technique LightStyles` in the game's `Light` effect
(`Light.cfxb` in the shader cache); the export reads that table from
`Data.p4k`, so it carries no copy of it. Each entry:

- `speed`: the style's `Speed`, or null when the style sets none (styles 0
  and 6 today, both a single keyframe).
- `keyframes`: the `KeyFrameParams`, one array per `|`-separated keyframe,
  holding the numbers written in it. Almost every keyframe is one intensity
  multiplier (`[[1], [0], ...]`); a few styles (25, 26, 27, 40 today) write
  three numbers in their single keyframe. Values above 1 occur.

A curve that reaches 0 in any keyframe blinks or flickers: the lamp is off
for part of the cycle (e.g. style 5 is `1` then 16 × `0`). A curve that
never reaches 0 only dims (style 28 runs 0.2 → 1 → 0.2). The export refuses
a scene whose lights use an id the table lacks; the object is empty when no
light names a style. The light records also carry the component's
`styleParams` (`style_animation_speed`, `style_animation_phase`,
`style_random_animation_phase`, table above), with which the engine scales
and offsets the curve. The export applies neither the curve nor these: the
light power stays the authored state value.

`light_styles_skipped` (WOR-2568, additive, optional): a string, present only
when the export could not read the table because the shader cache has a
version this build has no keyword grammar for (a newer game patch). It names
that version. `light_styles` is then empty although lights name style ids;
the export never decodes the table with a near version's grammar. A consumer
treats every style id as steady when this field is present. Without it, a
style id missing from `light_styles` means an export older than WOR-2150.
Every other shader cache error still fails the export.

`specular_multiplier` (WOR-1576, additive) scales the light's specular term and
not its diffuse term: `TiledShadingFragLib` `frag_default_light_callback` does
`specularScalar *= attenuation * light.color.a`, and `light.color.a` is this value.
Null means not authored: render the light unchanged. Cycles has no per-light
specular gain, so `scene.blend` has a light with
`k != 1` as its lamp with glossy rays hidden (`Object.visibility_flag`
`OB_HIDE_GLOSSY`) plus, for `k > 0`, a glossy-only copy of the lamp at `k` times
the energy whose light data carries `starbreaker_light_specular_multiplier = k`
(the light state switcher multiplies the state energy by it).

`geom_link_brush_key` (WOR-1372, additive) is the `brush_key` of the placement
the light drives: the placement in `interiors[source_container_index]` whose
`brush_key` is equal. The engine sets that brush's instance glow from the
light: `Emissive = glowColour * (materialGlow + instanceGlow * GlowFactor)`
(`ShadeLib.CalculateEmissive`). That is the only glow of a material with
MtlFlags bit `0x8000` and no `Glow` (for example `Glow_Linked` and
`Decal_Glow_Linked`). The CPU sets the value, and the shader cache does not
show it; it was read from the LIVE executable
(`docs/engine-light-ambient-exposure-rule.md` section 4). The value is the
light's state colour × intensity × `glow_multiplier` × a geometry term
(WOR-1524), in the light's own units. The geometry term is `4π (1 + r)²` for
`Omni` / `SoftOmni` (`r` = `bulb_radius_m`, at least 0.002);
`Ω (1 + r)²` for `Projector`, with `Ω = 4 asin(sin² a)` and `a` =
`outer_angle` (at most 87.5°), halved when `projector_texture` is set; and
`w h (1 + 1/r)²` for `Planar` (`w`, `h` = `plane_width_m`, `plane_height_m`,
each at least 0.004; `r = (w + h) / 4`). A light of another type, or one
without the size its type needs, gives no glow (warning). With
`link_ignores_color` true, the colour is replaced by its Rec. 709 luminance
in all three channels. `GlowFactor` is per material
and lives in the shader graph, not here: 0 without MtlFlags `0x8000`, 1 with
it, 2 with it and a `TexSlot1` texture (WOR-1463). A link
that names no brush of the light's `.soc` is dropped with a warning. A `.soc`
with a second IncludedObjects list gives the brushes of that list no key.

`scene.blend` writes that reading onto the object of each linked placement
(WOR-1381, additive): the custom property `starbreaker_instance_glow`, JSON
text `{"active": [r, g, b], "states": {"<state>": [r, g, b], ...}}`. Each
value is the sum over the lights in any light list whose
`geom_link_brush_key` and `source_container_index` name the placement, of
the state colour × `intensity_raw` × `glow_multiplier` × the geometry
term above (before WOR-1524: without it). `active` sums each
light's `active_state`; `states` sums by state name, so a state switcher can
set the value for the state it applies. A state with `use_temperature` has
the colour of its `temperature`, as the light does. A light without
`glow_multiplier` adds nothing (warning), and a state without colour or
intensity is left out. A placement that no light names has no property.
`starbreaker_instance_glow_rgb` (WOR-3792, additive) is the `active` value
again, as three doubles: an Attribute node cannot read inside a JSON text. The
material reads this value for the shader graph input `Instance Glow`
(`docs/shader-graph-contract.md`).

LIVE authors `importance` as a named enum. `importance_name` preserves that name,
while `importance` is the zero-based option index read from DataCore's
`LightComponentParams.importance` property enum at run time; no ordinal table is
copied into the exporter. Numeric XML importance is kept directly. Low-level SOC
parsing without a database (or an unknown enum name) preserves the name and
leaves the index null; the shared interior-building path resolves it for scene,
catalogue and bundled exports.

`clip_box` (WOR-1517, additive) is the engine's light clip box: the light is 0
outside it and fades in at its faces (`TiledShading.LightBoxFade`). It is an
object `{"origin": [x, y, z], "axes": [[...], [...], [...]], "fade_min": [x, y, z],
"fade_max": [x, y, z]}` in the light's own frame: source metres and axes,
relative to `position` and rotated by `rotation`, so it moves with the light. A
point `origin + u.x axes[0] + u.y axes[1] + u.z axes[2]` is inside for `u` in
`[0, 1]^3`, and the light there is multiplied by
`(prod_k saturate(u_k / fade_min_k) * saturate((1 - u_k) / (1 - fade_max_k)))^2`.
It is null when `useClipBox` (after class inheritance) is not true, or when the
light has no `RelativeClipBounds` or `ClipFadeAABB`. Only baked-in LightGroup
lights carry the bounds. `scene.blend` multiplies the factor into the lamp's
Cycles light node tree (`docs/engine-light-ambient-exposure-rule.md`, "Light clip
box"); EEVEE ignores light node trees.

`affect_gi_mode` preserves the original `affectGI` spelling. `affect_gi` resolves
`On` / `Off` or boolean spellings directly, and `InheritAffectsObjects` from the
merged component's `affectsObjects` flag. `affect_gi` is nullable: unknown modes
or a missing inherited objects flag remain null, preserving the raw mode.
`affects_objects = false` means the engine does not apply the light to
surfaces (it only drives a flare and/or fog); a renderer should leave such a
light out of surface lighting. `affects_fog` is kept for volumetric consumers.
A light with `light_type = Ambient` (`semantic_light_kind = ambient_proxy`)
adds no light in the engine: it scales the ambient (probe) term inside its
radius. `scene.blend` has no lamp for it, and a renderer without a per-volume
indirect gain should leave it out too (WOR-1448).
Both flags are additive, nullable fields (WOR-1327); see
`docs/engine-light-ambient-exposure-rule.md` for the light rule they feed.
Unresolved GI warns once per export. Missing importance enum metadata also
warns once per export; ordinals remain null and source names are preserved.

All dimensions/distances are source metres; explicit zeroes remain zero.
No bulb-size or attenuation hypothesis is baked into the proxy. Optional numeric
fields serialize as null rather than invented dimensions or distances.
GLB extras preserve the entire LightInfo, including all states and source fields;
the standard glTF intensity/range remain compatibility values.

The Blender addon honours `shadow_casting` for `use_shadow` in its Game match
lighting mode (scene setting `starbreaker_lighting_mode`, WOR-1897). In the
Realistic mode, the default, every lamp casts shadows. For a lamp with
`shadow_casting: false`, Cycles shadow linking excludes that lamp's GeomLink
brush and mesh blockers found by rays less than 2 cm from its origin
(WOR-2642). The receiver set stays unrestricted and Realistic mode omits the
baked probe fill. The light power, window and
`specular_multiplier` are the same in both. In Game match it links lamps with `affects_this_area_only` to receivers in
their room with Cycles light linking. Each placed interior has its own receiver
set per room GUID, shared by all segments of that room.
It classifies a lamp by its world position and a receiver by its world bounding-box
centre against `room_volumes[]`; this is an object-level approximation of the
engine's stencil test. A mesh spanning rooms belongs only to the room of its
centre. Portals are not modelled. Lamps outside all rooms link to package meshes
outside all rooms. When missing or unplaced room data prevents classification,
area-limited lamps keep shadows enabled and link to package meshes outside the
known rooms.
A receiver set with no meshes uses a geometry-free Empty so Cycles excludes
every surface. Package replacement removes the receiver collections and their
Empties. The package root's `starbreaker_area_light_report` records shadow
counts and receiver sets keyed by placed interior index and room GUID.
Cycles allows 64 light linking sets per scene, across all packages. When the
scene has no room for a room's set, its lamps stay unlinked with shadows on;
the report lists them (`lamps_over_link_limit`, `rooms_over_link_limit`).

The exporter maps `bulb_radius_m` to
`shadow_soft_size`, and plane width/height to rectangular AREA `size`/`size_y`.
Missing/null dimensions preserve the older package's import behavior. Zeroes and
false flags are applied, not mistaken for missing data. The active state is used
as exported; an off default is not replaced with a lit auxiliary state.

Scene and material schema versions remain **2**. Consumers must accept null
for unresolved flags, radius, glow multiplier, light type, colour, style, state
intensity, temperature, temperature-use flag and preset tag.
The intensity aliases/proxies are null if their source inputs are unknown.
The documented engine defaults apply only to bulb radius (0.05 m) and attenuation
tweak (1.0), after class inheritance. Bundled glTF leaves unresolved intensity
dark because its standard light object requires a number; its extras retain
null, an unknown/nonpositive range is omitted, and an unknown colour uses neutral
white only in the renderer (with a diagnostic). Native Blender lamp assembly
skips lights whose intensity, radius, colour or type cannot be resolved, with a diagnostic;
scene metadata retains them. Its Omni / SoftOmni / Projector lamps carry the
engine's distance window (bulb falloff and the `lightRadius` cut-off) in their
light node tree, for Cycles, and its Planar (AREA) lamps the `lightRadius`
cut-off alone (WOR-1517); EEVEE uses the lamp's cut-off distance
(`docs/engine-light-ambient-exposure-rule.md` section 2). A missing temperature does not enable blackbody
colour conversion. The addon preserves null state values during manifest parsing
and state serialization; switching to a state without a temperature keeps authored
RGB and clears any stale temperature property. Package caches must include the exporter revision/format
identity so changes to inheritance or field semantics invalidate older exports.

### Cross-DCC Semantic Fields

The semantic fields above (`semantic_light_kind`, `transform_basis`,
`direction_sc`, `intensity_raw`, `intensity_unit`, `intensity_candela_proxy`,
`radius_m`) were added beside the raw fields rather than replacing them. They
are intentionally DCC-agnostic and must not encode Blender-only decisions such
as final Watt conversion, Blender spotlight-axis corrections, or Blender gobo
node-graph details.

Proposed but **not emitted**: `outer_angle_full_deg` / `inner_angle_full_deg`
(explicit full-angle names) and `projector_texture_format_hint`. Consumers
must treat `inner_angle` / `outer_angle` as half-angles.

### Transform Fields

Every child scene instance carries an exporter-resolved local transform
(`resolve_child_instance_transforms`):

- `source_transform_basis` — basis label for `local_transform_sc`. Child
  instances emit `"gltf_y_up"`: the matrix is the child's glTF node matrix from
  the exporter's scene-graph builder. The addon also accepts
  `"cryengine_z_up"` (and then applies its scene axis conversion); it applies a
  `"gltf_y_up"` matrix directly as the Blender basis.
- `local_transform_sc` — the 4×4 local matrix relative to the exported parent,
  as four column arrays (column-major, as glTF stores it).
- `resolved_no_rotation` — `true` when the child uses `no_rotation`, meaning
  the exporter has already baked the helper-suppression rule (and
  duplicate-offset suppression) into `local_transform_sc`; importers should
  consume that matrix directly rather than re-implementing the rule.
  The rule drops only the rotation of the port helper. The child keeps the
  rotation of the item that owns the port, so the barrel of a gun mounted
  sideways or upside down turns with that gun (WOR-3103).
  An entity attachment that names no helper
  (`SItemPortDefAttachmentImplementationEntity`, empty `Helper.Helper.Name`)
  authors its offset in the parent entity's frame, not the frame of the node
  that shares the port's name. The exporter expresses that placement relative
  to the parent node, so the raw `offset_position` can equal the parent
  helper's own position while `local_transform_sc` is close to identity
  (WOR-1640: ship coolers, shield generators, power plants and similar
  component ports).

A world-space `world_transform_sc` was proposed but is **not emitted**.
Interior containers and placements carry plain `container_transform` /
`transform` matrices and no basis label. They are in the CryEngine Z-up
basis, relative to the parent helper (`parent_node_name`) or the package
root. An importer that converts the placements to a Y-up frame must undo
that conversion on the container (the Blender add-on and the `.blend`
writer both do; WOR-847).

The exporter owns Star Citizen-specific transform composition, helper
resolution, and duplicate-offset suppression. Importers own only the final
mapping into their host DCC's coordinate system.

### Compatibility Rules

- Older sidecars that lack the semantic fields remain valid; the addon falls
  back to the raw `light_type`, `position`, `rotation`, `intensity`, `radius`,
  and per-state payloads (`manifest.py` reads `intensity_candela_proxy`
  falling back to `intensity`, and `radius_m` falling back to `radius`).
- The raw fields continue to be emitted alongside the semantic fields.
- Blender-specific behavior such as final Watt conversion, gobo UV wiring,
  per-image gobo compensation, and shadow soft-size heuristics stays in the
  importer.

Current retained compatibility aliases and fallbacks:

- `intensity` remains on the flattened light record as the legacy exporter
  candela proxy field; importers should prefer `intensity_candela_proxy` when
  present.
- `intensity_cd` remains on state snapshots as a compatibility alias for older
  runtime JSON payloads; importers should prefer `intensity_candela_proxy` and
  fall back to `intensity_cd` only when needed.
- raw `offset_position`, `offset_rotation`, and `no_rotation` remain part of
  the public sidecar for debugging and older importer compatibility even though
  migrated consumers should prefer `local_transform_sc` and
  `resolved_no_rotation`.

## Material Sidecars

A sidecar is shared by every mesh of its source `.mtl`. Submesh slots
follow the engine (`crates/starbreaker-3d/src/material_slots.rs`, CryEngine
`GetSafeSubMtl`): a `.mtl` without `<SubMaterials>` serves every slot, and a
slot past a multi-material's submaterials (a mesh compiled against an older
`.mtl`) draws with the engine default `Materials/material_default.mtl`. A
DataCore material override (`SGeometryDataParams.Material`) without
`<SubMaterials>` therefore serves every slot of the mesh it is set on; only a
multi-material override too short for the mesh falls back to the mesh's own
`.mtl` (WOR-2125). Such
a mesh's sidecar appends that material at the slot's `index`, so its content
differs and it is written under a hashed variant of the shared path.

The mesh keeps the slots of the ship's own `.mtl` in every paint (`paints.json`),
also when the ship is exported in that paint. So the sidecar of a paint has a record
at each slot `index` of the mesh past the paint's `.mtl`: the engine default, or a
copy of the one material of a `.mtl` without `<SubMaterials>` (WOR-4194,
`material_slots.rs`, `cover_slots`). A slot that is a `MeshDecal` in the ship's own
`.mtl` draws nothing there, as in the game: its record is NoDraw, or there is none
when no paint of the ship draws the slot (WOR-4309). This decal rule is for the hull:
a missing slot of an attached part has the engine default. A reader only looks up the
`index`. This adds records and no field.

A `.cdf` merges its attachments into one mesh with one sidecar, that of the
first part's `.mtl`. Each later part draws with its own material: the
attachment's `Material`, else the material its geometry file names. A material
such a part uses from another `.mtl` is appended the same way, once per `.mtl`
and slot, after the first `.mtl`'s submaterials (WOR-3105). No field changes:
the mesh's authored IDs and the sidecar's `index` still match.

A paint of such a mesh (`paints.json`, or an export in that paint) keeps those slots.
Its `.mtl` goes on the parts that its DataCore entry lists in `MaterialAttachments`;
a part that it does not list has its own material. So the sidecar of the paint has the
source path of the file that the first part wears, which can be another file than that of
the paint. An entry with a file and no list puts it on the parts that wear the file of
the first part. A `MeshDecal` slot of a listed part with no entry in the paint draws
nothing, as above. Two parts that a paint treats differently have slots of their own, also
on one `.mtl` (WOR-4431, `material_slots.rs`, `paint_parts`). No field changes.

A submaterial that its `.mtl` hides (the NoDraw shader; opacity never drops
geometry, the shader's pass blends with it, WOR-2125) is left out of
the mesh and the sidecar, unless another `.mtl` of the same paint family draws
it. The paint family of an entity is its root `.mtl` and the `.mtl` of each of
its paint variants (`paints.json`); it covers every mesh bound to one of those
files (root, and children that share the root `.mtl`). An attached part that a
paint gives another `.mtl` has a family of its own (WOR-3619); two families that
share a file are one. The engine keeps every face with its submaterial ID and
the `.mtl` bound at run time decides what is drawn, so the faces of an ID any
family member draws stay in the mesh with a slot. Each family sidecar (the root's, each `exterior_material_sidecar`) then
lists that ID; a member that hides it lists it with activation state
`inactive` / `nodraw`, so it is NoDraw until a paint that
draws it is applied (WOR-1332).

Each `*.materials.json` sidecar preserves:

- source material path and geometry path
- per-submaterial name, raw shader string (`shader`), shader family
  (`shader_family`), and activation state. `shader_family` is the exporter's
  canonical name for a family it classifies (`HologramCIG` for a `.mtl`
  `Hologramcig`, `GlassPBR` for `ScopePBR`, `NoDraw`); for any other shader it
  is the `.mtl` shader name as written (`Ping`, `Particleimposter`, `Sky`), and
  `""` when the `.mtl` names no shader. It is never the placeholder `Unknown`
  (WOR-1420): it tells an excluded family from a refused one.
  The same rule applies to `shader_family` in resolved layer records and in the
  GLB `extras`.
- decoded feature flags from `StringGenMask`
- direct texture-slot inventory with semantic roles, virtual-input flags, source paths, and exported texture paths
- screen-family `screen_effects` metadata; `apply_crt = true` is emitted when
  authored DisplayScreen/UIPlane data exposes a `screen_pixel_layout` slot, with
  the source slot/path and authored `PixelGridTilingX/Y` values when present
- DisplayScreen/UIPlane render-to-texture slots carry no image of their own;
  generated screen images are attached per scene instance through
  `ui_bindings` (see [UI Bindings](#ui-bindings))
- DDNA identity markers on exported normal-gloss source PNGs plus `alpha_semantic` / `alpha_channel` markers such as `smoothness` in alpha when the source texture carries shader-relevant data
- derived DDNA roughness references that describe their source texture identity, source channel, value transform, packed output channel, and constant packed channels
- structured `texture_transform` objects derived from authored `TexMod` blocks when texture UV animation or tiling metadata is present
- public params as structured JSON values where simple coercion is safe
- layer manifests including source material paths, authored layer attrs, `Submtl`-selected resolved layer-material metadata, palette routing, UV tiling, resolved layer snapshots, per-layer semantic `texture_slots`, and exported layer texture references
- `cover_texture_slots` (optional, per submaterial): the texture slots of the material that covers this one (soil, sand or snow on a rock, see [Placed objects](#placed-objects)), in the form of `texture_slots`. Only a submaterial that takes a cover has it
- authored material-set metadata such as root attributes and root-level `PublicParams`
- authored submaterial attributes exactly as read from the `.mtl`
- authored per-texture metadata, including nested child blocks such as `TexMod`
- authored non-texture child blocks such as `VertexDeform`
- material-set identity and palette-routing metadata
- resolved paint-override selectors when equipped paints choose a palette or material through `SubGeometry` or `materialVariants` tag matching
- variant-membership hints for palette-routed and layered materials
- `declared_param_defaults` (optional, per submaterial): an object
  `{ "<ParamName>": [lane, ...] }` (one to four floats) holding the defaults
  that the game shader declares for this submaterial's shader family and
  `StringGenMask` flags. The game uses these for a parameter the `.mtl` leaves
  out. It is written only with shader graphs on (it needs the shader cache; every CLI and app export since WOR-2508),
  only on the material sidecars of authored projectors
  (`interiors[].projectors[].material_sidecar`, see
  [Projector composition fields](#projector-composition-fields-wor-1065)), and
  only when the family source decodes and declares at least one default.
  Consumers read an authored `public_params` value first and this field
  second. When the field is absent, the default is unknown: a consumer must
  refuse or name the gap, not invent a value. The exporter uses it for
  the projected Decal blend modes (`AlbedoBlendMode` and the others).

### Record key

Each `submaterials[]` record has `record_key` (WOR-3337): 32 lowercase hex
characters that identify the content of the record.

```json
"record_key": "61cc664a5802cf12249704d677b8ab85"
```

- It is the first 16 bytes of the SHA-256 of the record without `record_key`,
  as compact JSON with the keys of every object sorted.
- The same game data, exporter and export options give the same key on each
  export, also when another package writes the shared sidecar. Any change in
  the record gives another key: `index`, a name, a parameter, a texture path
  (so also `--mip`), the shader graph.
- It covers the record only. The same record in two sidecars has the same key,
  so a consumer that needs one name per material adds the sidecar path.
- Consumers compare it as text and do not calculate it: number text differs
  between languages (`1e-7` in Rust, `1e-07` in Python).
- The code is `crates/starbreaker-3d/src/decomposed_record_key.rs`. It runs last,
  after the shader graph records.

The field is optional for a reader, so the schema stays **v2**. A sidecar of an
older export has no key; a consumer then hashes the record itself, as before.

A finished material has the custom property
`starbreaker_material_identity` (WOR-3338), plain text by which the add-on knows it again:

```text
runtime_material_v15|<sidecar path>|<index>|<record key>|<palette scope>
```

A sidecar has no record for a slot that its `.mtl` hides. The slot draws nothing in
that paint: it gets a NoDraw material with the text `no_record` as record key
(WOR-4101). In an export from before WOR-4194, a slot past the `.mtl` of the paint has
no record either.

`|missing_data` follows when the record has that field, also when only the copy
for an object with a UI has it; then `|ui:<image path>` for a
screen with a UI image.

### Curated emission and decal semantics (material schema v2)

Every submaterial has `emissive`. The validator checks explicit integer schema
versions on root/package `scene.json` and material sidecars: `1` and `2` are
accepted; missing, non-integer and unsupported versions are errors.

- `color`: tint-only linear RGB factor. Nonzero `Emissive` is the tint; an all-zero
  triplet means no tint and exports `[1,1,1]`.
- `strength`, in priority order: positive `Glow`; otherwise `1`
  for Illum/HardSurface with `MtlFlags & 0x8000` and non-black Emissive;
  otherwise `1` for an enabled `%EMITTANCE_MAP` or `%MACRO_EMISSIVE_MAP` token;
  otherwise `0`. Both tokens count as emittance maps.
  Bit 0x8000 is the game editor's `MATERIAL_PROPERTY_LINKED_GLOW` (every
  `*_Linked` / `*_Unlinked` submaterial pair differs only by it; WOR-1466). It
  is not a forward-rendering flag. This rule identifies glow cards without using
  material or texture names. LayerBlend_V2 and materials without the flag never
  emit from Emissive alone.
- `linked_glow` (WOR-1471; replaces `forward_rendering`, which named the same
  bit wrongly; `alpha_config` no longer carries it): the authored
  `MtlFlags & 0x8000` decision. The flag alone does not imply emission (runtime-driven
  thruster surfaces and glass can also have it). `MtlFlags` is parsed as signed
  64-bit and reinterpreted as bits, preserving negative authored values.
- `glow`: parsed raw scalar (`Glow`/`GlowAmount`); absent is zero.
- `uses_base_texture`: false for `%EMITTANCE_MAP` or `%MACRO_EMISSIVE_MAP`, true
  otherwise. These are exact decoded permutation tokens, not slot/asset names.
- `emittance_texture`: original slot reference or null. With the corresponding
  token enabled, explicit `Emittance`/`Emissive` bindings or HardSurface's
  documented `TexSlot14` locate the map. A token without a resolvable binding
  still enables strength but leaves this reference null; no texture is invented.
- `alpha_glow_cutoff`: authored scalar from PublicParams/attributes, or null.

Final emission is `surface × color × strength`, where surface is
`Diffuse × base-colour texture` when `uses_base_texture` is true, or the emittance
map otherwise. Black Emissive with positive Glow therefore emits its surface
colour. Neutral white Emissive with no Glow/map stays off unless it is an
authored linked-glow Illum/HardSurface card. Colour remains tint only; importers must
not apply strength or Diffuse twice.

`SubMaterial::emissive_factor()` returns `color × strength`. This shared fix also
changes bundled GLB emissive factors and the emissive-texture/screen-back-colour
paths in `pipeline/textures.rs`; it is not confined to sidecars. Bundled texture
baking remains an approximation of the source shader.

Scene and material sidecars remain schema **v2** after these corrections. The
validator continues to accept both v1 and v2; raw authored fields are preserved.
The viewer cache format is independently bumped to v6 to invalidate earlier
v2 packages with the superseded emission semantics.

Every submaterial also carries `alpha_config`:

- `two_sided`: authored `MTL_FLAG_2SIDED` (0x2), independent of shader inference.
- `cull_back` (optional, WOR-1387): `true` when the engine culls this
  submaterial's back faces in the main view. That means every pass of the
  effect's `General` technique, and of the technique its script names
  `TechniqueZ` (the G-buffer pass), draws with `CullMode = Back`, with the
  `#if` branches resolved on the submaterial's generation flags. It also needs
  `two_sided` false, unless the pass sets `IgnoreMaterialState = true` (then
  the pass's own cull mode wins). So it can be `false` with `two_sided: false`:
  HairPBR cards without `%HAIR_CAP`, legacy Hair, and Illum with
  `%TRANSMITTANCE_LIGHTING` all draw both sides. Anything the exporter cannot
  resolve (no shader cache, an undecodable family, a pass with no `CullMode`)
  gives `false`. The field is written only with shader graphs on, because it
  needs the shader cache. When it is absent, consumers keep both sides. The
  Blender add-on reads it for its backface-cull group (WOR-1379).
- `alpha_test` and `opacity`: parsed authored `AlphaTest` and `Opacity`, both 0
  when absent. The engine's opacity starts at 0 and the material editor leaves
  `Opacity` out when it is 0, so a missing `Opacity` is opacity 0; the shader
  graph binding tables use the same value. Whether it hides or blends depends
  on the shader's pass (WOR-2125). Raw attribute presence remains available in
  `authored_attributes`.

Forward emissive cards need soft coverage: reconstruct them as additive or
translucent unlit surfaces, without imposing a host's default mask threshold.
The flags and authored thresholds are provided independently so a forward flag
on a non-emissive material is not mistaken for a glow-card blend decision.
This metadata does not change the legacy bundled glTF `alpha_config()` or
`is_double_sided()` approximation (the latter treats decals as double-sided).
That glTF path applies `opacity` only where the family's binding-table pass
(`Table::pass`) blends by a scalar alpha (alpha, additive, premultiplied,
source-1 alpha, one-src-alpha) and the table binds the material `Opacity`
attribute: an Illum transparent pass, UIMesh, Hologram, HologramCIG. The
G-buffer, an `opaque` pass, and a `dual_source` pass (GlassPBR, whose opacity
scales a per-colour transmittance that one glTF alpha cannot carry) stay
opaque with alpha 1 (WOR-2133).

`decal` is null outside MeshDecal. MeshDecal entries carry:

- `kind`: `relief_only`, `color_sheet`, `stencil_palette`, or `unknown`.
  Stencil-map plus the `$TintPaletteDecal` virtual binding selects the palette
  path. POM without structural colour/stencil/tint controls selects relief.
  Otherwise DIFFUSE_MAP with TexSlot1 selects the colour-sheet path; ambiguous
  combinations remain unknown. Classification follows the Blender control-only
  POM exclusions, including DECAL_OPACITY_MAP, slots 5–8 and `DISABLE_ALPHA_BLEND`
  (the game then writes the decal's own surface, WOR-3826), but a tint mask in
  `TexSlot6` does not exclude a material with `MtlFlags` bit `0x20000000` (WOR-3402).
- `slots`: only present inputs, referenced by their original `TexSlotN` names:
  `coverage`, `base_color` (colour sheets), `normal_gloss`, `height`, `breakup`,
  `tint_mask`, `stencil`, and `grime`. Resolve them through `texture_slots` to
  obtain paths, virtual-input metadata and UV transforms. Relief-only TexSlot1
  supplies coverage alpha, not owned base colour.
- `public_params`: authored `DecalAlphaMultiplier`, `DecalDiffuseOpacity`,
  `DecalFalloff`, `PomDisplacement`, `PomHeightBias` and every `Stencil*` parameter.
  Scalars/bools are JSON numbers/bools; RGB triplets are numeric arrays. Missing
  parameters remain absent; the exporter does not invent shader defaults.

The original `authored_attributes`, `authored_public_params`, `public_params`,
feature flags and texture inventory are preserved. Consumers of v1 sidecars can
continue their existing reconstruction; v2 consumers should prefer these curated
objects. Geometry/material slot indices and exported asset names are unchanged.

Blender importer note:

- Control-only `MeshDecal` POM materials are not treated as visible colour
  decals. When they have POM enabled but no structural decal/stencil/tint-mask
  signals, `TexSlot1` is used as a coverage alpha mask, `TexSlot3` as
  normal-gloss input, and `TexSlot4` as height.
- Blender represents the game-style GBuffer overlay by cloning the host
  material and putting the decal's relief into that clone, so the host material
  remains the owner of base colour, roughness, metallic, and specular response.
- A `MeshDecal` POM with a surface of its own keeps its material: the engine
  blends a MeshDecal over the surface under each pixel, and so does the
  material. It takes no colour from its host (WOR-3904, WOR-3911).

The current sidecar contract is now substantially closer to the raw `.mtl` XML surface, but it is still intentionally split into two layers:

- curated semantic fields meant for Blender reconstruction and stable downstream use
- authored XML-derived fields kept for inspection, debugging, and future reconstruction upgrades

### Texture Export Rules

- Decomposed exports now write source textures as `.png` using the original `Data/...` filename with only the extension changed.
- A texture `.png` whose pixels are all grey (R = G = B) and opaque (alpha 255) has one 8-bit grey channel. A reader must take that value for R, G and B, and 1.0 for alpha. A texture `.png` with a colour or an alpha has four channels. The rule looks at the pixels only, so the same source texture always gives the same kind of file. It does not apply to the images that the export makes itself: UI screens, mip levels and the white placeholder.
### Optional compressed texture container

`ExportOptions::texture_container` is `TextureContainer::Png` by default. This
preserves the existing PNG bytes and paths (and omits the default option from
serialized export options). `TextureContainer::Dds` applies to decomposed Generic
and Normal texture assets, palette decal textures, and DDNA alpha derivations.
Bundled exports, player-package `texture_png`, generated UI PNGs, and gobo PNG/EXR
exports retain their existing paths. `ui_only_files` projected paths remain PNG-only.

Supported sources are written as `Data/.../<stem>_TEX<mip>.dds`; sidecar
`export_path` always names the emitted container. `<mip>` is the mip of the export,
except for a slot with the role `stencil`: it is always written at full size
(`_TEX0`), in either container, because the shader cuts it at a threshold and a
smaller mip breaks thin shapes. So read the path from `export_path`; do not build
it from the mip in the package name. Unsupported sources use the
existing PNG conversion. Block-compressed sources also fall back to PNG when the
selected top mip width or height is not a multiple of 4 (including 1×1, 2×2 and
odd sizes). Smaller tail mips are allowed. Empty chains and chains exceeding
`floor(log2(max(width, height))) + 1` mips cannot pass through. A DDS normal
map passes through only when the source is BC5, whatever its filename; any other
format uses the PNG conversion. That conversion reads a BC5 source with any
filename, and another format whose filename has a normal/gloss token, as a normal
map. Any other file in a normal slot is converted as the image of a generic slot.
Smoothness siblings are separate.
Decomposed DDS assembly defers bundled texture loading for root entities and
children, including standalone FPS weapons. DDS files are reusable texture assets.
DDS normal source refs retain DDNA identity but omit PNG-only alpha-channel claims.
DDNA alpha uses `<stem>_smoothness_TEX<mip>.dds` and its derived ref and derivation
status describe `packed_texture_format = "smoothness"`,
`packed_channel_semantics = { "r": "smoothness" }`, `value_channel = "r"`,
`value_transform = "identity"`, with no constant channels. Provenance still names
the source DDNA alpha, and the semantic role remains `roughness`. PNG fallback
keeps `roughness_grayscale` and `sqrt_one_minus` below.

Package DDS consists of `DDS `, a 124-byte header, an always-present DX10 header,
and the selected mip through the last available mip, verbatim. Selection clamps
to the available colour or alpha chain independently. Width/height describe the
selected mip; mip count describes the written chain; header flags are
`DDSD_MIPMAPCOUNT|DDSD_LINEARSIZE|CAPS|HEIGHT|WIDTH|PIXELFORMAT`, and linear size is
the first written mip's byte count. The pixel FourCC is `DX10`; resource dimension
is 3 (2D), misc flags are zero, and array size is 1.

Pass-through formats are DXGI 61, 71/72, 74/75, 77/78, 80/81, 83/84, 98/99,
87/91, and 28/29. Legacy DXT1, DXT3, DXT5, ATI1/BC4U, BC4S, ATI2/BC5U, BC5S
map respectively to 71, **74 (BC2)**, 77, 80, 81, 83, 84. Legacy R8/L8 mask
0xff maps to 61; RGBA8 and BGRA8 masks map to 28 and 87. Source sRGB encoding
promotes 71→72, 74→75, 77→78, 98→99, 87→91, 28→29, so consumers need only DXGI.
BC6H, unsupported formats, cubemaps, arrays, volumes, sRGB sources without an
sRGB variant, and incorrectly sized mip payloads fall back to PNG. Alpha DDS
chains must have one uniform BC4 UNORM, BC4 SNORM, or R8 format across every
written mip, each with its exact expected byte size; smoothness is linear.

DDS export and both prewarm passes perform no pixel decode or PNG encode for
pass-through assets. DDS derivation diagnostics retain dimensions, mip selection,
and alpha format/layout; decoded smoothness and roughness statistics are omitted.
PNG paths retain their existing statistics. Existing-file reuse distinguishes
DDS and PNG, including PNG fallback when the preferred container is DDS.

The following alpha-in-PNG and grayscale-roughness rules describe PNG export:

- DDNA normal-gloss exports preserve smoothness in the source PNG alpha channel and mark that slot with `texture_identity = ddna_normal`, `alpha_semantic = smoothness`, and `alpha_channel = a` only when the same source has an exported `ddna_derivations[]` smoothness payload. DDNA sources with `status = missing` keep `texture_identity = ddna_normal` but must not claim `alpha_semantic = smoothness`. The DDNA identity is detected from the source filename stem token `ddna`, not from directory names or arbitrary path substrings.
- Rust also emits derived DDNA roughness PNGs when alpha mips are available. Any texture slot classified as `normal_gloss` with `texture_identity = ddna_normal` is eligible, even when the authored DDNA sampler is not the conventional TexSlot2 field. Derived roughness refs are written to `derived_textures[]` for direct material normal-gloss slots and to per-layer `roughness_texture` for layer-material normal-gloss slots.
- Newer sidecars also emit `ddna_derivations[]` beside direct submaterial textures and inside each layer manifest. These records are diagnostic coverage entries for every eligible DDNA normal-gloss source. Each record carries the DDNA transform contract (`derived_from_texture_identity = ddna_normal`, `derived_from_semantic = smoothness`, `derived_from_channel = a`, `value_transform = sqrt_one_minus`, `value_channel = r`, `packed_texture_format = roughness_grayscale`, packed channel semantics, and alpha channel constants) so even `status = missing` entries describe how the source would have been converted. `status = exported` also includes the derived `export_path` plus mip selection and parse metadata (`requested_mip`, `selected_mip`, `mip_selection`, `alpha_mip_format`, `alpha_mip_layout`, `width`, `height`, `alpha_mip_count`), decoded source smoothness statistics (`smoothness_min`, `smoothness_max`, `smoothness_mean`, byte range 0-255), and derived roughness statistics (`roughness_min`, `roughness_max`, `roughness_mean`, byte range 0-255). `mip_selection = requested` means the requested texture mip had a matching alpha mip; `mip_selection = clamped_to_available_alpha_mip` means the requested mip exceeded available DDNA alpha mips and the exporter used the last available alpha mip. `alpha_mip_format` is one of `bc4_unorm`, `bc4_snorm`, or `r8_unorm`. `alpha_mip_layout` is one of `numbered_sibling`, `headered_tail`, `raw_tail_split`, or `raw_single_payload` and describes how the selected alpha mip was sourced from split CryEngine DDS siblings. `status = missing` includes a structural `reason` such as `missing_alpha_mips` when the source DDNA has no alpha/smoothness payload.
- Split DDNA alpha/smoothness mips are decoded according to their alpha tail DDS header when present. Raw `.a` tail payloads without headers are split across the remaining mip levels when their total byte size exactly matches raw `R8_UNORM` or BC4 mip sizes; otherwise they keep the legacy single-payload fallback. Raw alpha sibling payloads are inferred from the current mip dimensions when the byte size unambiguously identifies raw `R8_UNORM`; otherwise BC4 remains the default. DX10 `R8_UNORM` alpha tails and inferred raw R8 siblings are treated as one-byte-per-pixel smoothness.
- Every texture ref with `role = normal_gloss` and `texture_identity = ddna_normal` must have a matching `ddna_derivations[]` record by normalized `source_path`, including identity-only refs whose smoothness payload is missing.
- Derived DDNA roughness references use `export_kind = derived_ddna_alpha`, `derived_from_texture_identity = ddna_normal`, `derived_from_semantic = smoothness`, `derived_from_channel = a`, `value_transform = sqrt_one_minus`, `value_channel = r`, and `packed_texture_format = roughness_grayscale`.
- A derived DDNA roughness reference must match an exported `ddna_derivations[]` record with the same normalized `source_path`; its `export_path` is the derivation `export_path`. Direct submaterial refs live in `derived_textures[]`; layer refs live in the layer's `roughness_texture` object.
- Derived DDNA roughness PNGs are decomposed-friendly grayscale roughness images: RGB all store perceptual roughness (`sqrt(1 - smoothness)`) and alpha is unused (`1.0`). The same data is described by `packed_channel_semantics` and `constant_channel_values` on the texture reference. GLB export may still use glTF metallic-roughness packing internally, but decomposed `*_roughness_TEX*.png` assets are grayscale parameter maps.
- Validation checks exported DDNA source alpha and derived roughness PNGs both by metadata statistics and by per-pixel transform: each roughness RGB value must match `round(sqrt(1 - source_alpha / 255) * 255)`.
- Contract groups may expose paired `*_alpha` inputs next to diffuse-style color sockets. The Blender importer resolves those inputs from the alpha channel of the same source-slot texture automatically.

### Remaining XML-first Expansion Priorities

The exporter-side contract gaps are now mostly closed. The remaining work is primarily broader sampling and evidence collection:

- any additional raw submaterial attrs not yet surfaced in the curated semantic contract, especially rare family-specific fields that matter to reconstruction
- broader sampling of non-texture child blocks beyond the currently preserved payload shapes, including any deeper waveform trees that appear in future fixtures
- broader sampling of referenced layer materials to confirm rarer `Submtl` selector patterns and any layer-only child blocks that do not appear in the current fixtures

## Palette And Livery Rules

- Shared palettes are emitted once in `Packages/<package name>/palettes.json` and referenced everywhere else by `palette_id`.
- A palette's `finish.<channel>` has `specular` (linear RGB) and `glossiness` (the `TintEntry.glossiness` byte as a 0 to 1 fraction; 1 changes nothing). `null` means that the game data has no value: `glass` has no finish. An older exporter wrote `null` or the 0 to 255 byte for `glossiness`; the add-on reads neither as a value and reports each material that reads it (`starbreaker_palette_finish_report` on the package root).
- Material sidecars describe palette routing, but scene instances choose the concrete shared palette.
- The parts of a character definition (`.cdf`) that the entity lists in `MaterialAttachments` (by `AName`) use the
  entity's material. Every other part keeps the attachment's `Material`, else its file's.
- An attached part whose DataCore geometry sets `rootOverridePaint` always carries the
  `palette_id` of the package root when the root has one, also when the part has no
  palette of its own.
- An attached part without that flag and without a palette of its own carries the
  `palette_id` of the package root when it wears the same material file as the root
  (full path, case ignored). On any other file `palette_id` is `null`, also when both
  materials name the same `DefaultPalette`. It is also `null` on such a part of a
  docked craft: it does not compare with the ship that carries the craft. The rule
  comes from in-game pictures (WOR-3587), not from a read of the engine.
- A wheel or tread from the vehicle's definition XML has no item of its own. It carries
  the `palette_id` of the package root only when its material and the root's material
  name the same `DefaultPalette`. If its material names another one, `palette_id` is
  that palette. If it names none, `palette_id` is the record with the role
  `no_palette_default`, also when the root's material names none either. The rule for
  "none" comes from in-game pictures of one vehicle family (WOR-3507).
- An attached part whose `palette_id` is `null` uses the sidecar's authored
  `DefaultPalette`, also when the package root has a palette. An interior placement
  does so only in a package without a root palette, and it uses
  its container palette first. Records exported solely for these defaults carry
  `"role": "material_default"` and are available by exact ID. Blender excludes
  these records from alias matching, automatic fallback and palette menus.
  `palettes.json` also has the default of each part that has no palette only in a paint
  of `paints.json`, of the file that the paint brings or, without one, of the part's own.
- Each package has one record with `"role": "no_palette_default"`: the DataCore
  record `TintPaletteTree.default`, read at export time. A consumer uses it for a
  surface that has no palette of its own, from its container, from its material
  or from the package root. Find it by `role`, not by ID or name. It is not a
  paint, so keep it out of alias matching and palette menus. A `palette_id` can
  also name this record; it then resolves by exact ID, and the record is still
  there only once, with this role (it replaces `material_default`).
  `palette_id` stays `null` where the game data has no palette. The choice of
  record is a match to an in-game picture (WOR-3117), not a read of the GPU
  constants. A package from an older exporter has no record with this role.
- `Packages/<package name>/liveries.json` groups entity and material usage by shared palette identity so Blender-side tooling can switch palettes centrally.

### Paint List

`Packages/<package name>/paints.json` has `version` 1 and `paint_variants`, one row for
each paint of the entity. The exporter paints the ship once for each row, with the code
that paints it in the equipped paint (`pipeline/ship_paints.rs`, WOR-3619).

**Which paints.** The tagged entries of the entity record: `Geometry.SubGeometry` first,
then `Material.materialVariants`. The first of two equal tags counts. An entry is left out
when paint items select it and none of them fits the `Paints` port of the ship (a port
takes an item that has all its `requiredTags`): it is the paint of a sister ship. An entry
that no paint item selects stays. A paint item whose tag has no entry on the ship
changes nothing in the game's records, so it is not a row. An entity with no tagged entry
has no `paints.json`.

**Fields of a row**

- `subgeometry_tag`: the tag of the entry, in either list.
- `palette_id`: `palette/` and the tag in lower case, without `Paint_`. It is in
  `palettes.json` when the entry or, failing that, the ship has a palette.
- `display_name`: the localized name of the paint item, or `null` when it has none
  (no text, a reserved `@LOC_*` key or the game's placeholder text).
- `equipped` (additive): `true` in the row of the paint that `scene.json` and `scene.blend` show. No row has
  it when the ship wears its own look.
- `exterior_material_sidecar`: the material file of the hull. `null` when the hull keeps
  the file of `scene.json`. A paint without a file of its own names the ship's own file
  here when the equipped paint brought another one to the scene.
- `parts` (additive): the attached parts that wear the paint: they take a file from it, or the
  palette of the ship. Each row
  has `children` (indices in `children` of `scene.json`), `material_sidecar` and
  `palette_id`. `material_sidecar` `null`: the part keeps its file from `scene.json`.
  `palette_id` `null`: the part draws with the `DefaultPalette` of its file. A part that is
  in no row looks as in `scene.json`.

### Paint Table

`scene.blend` has the finished materials of every paint, and a table that names the material of each slot
(`pipeline/blend_assembly/paint_table.rs`, WOR-3853). The add-on changes the paint with it; the format is in the module doc of
`blender_addon/starbreaker_addon/runtime/paint_table.py`. All of it is additive:

- On the package root: `starbreaker_paints`, `starbreaker_paint_registry` (a list of materials, see
  `starbreaker_game_match_registry`) and `starbreaker_active_paint`. Paint 0 is the
  look of the export. Its ID is the palette of the root entity, else the ID of the equipped row, else `as_exported`.
- On each object that a paint changes: `starbreaker_paint_slots_<paint>`, one for each paint. The number -2 is a slot
  that the exporter cannot finish: the add-on then refuses a change to that paint, and changes nothing.
  The number -3 is a slot with no material record in any paint: it stays as it is. An object with no row looks the
  same in each paint. `starbreaker_paint_looks` names the material sidecar and the palette of the object in each paint.
- On each object that has its own mesh for relief decals in some paint: for those over other objects (WOR-3848), or
  because the materials of the paint give it another decal host split than the mesh file has (WOR-4081). Such a mesh is
  split from the mesh before the cuts. A pair of a decal and a host that the mesh file does not have gets a slot after
  those of the object, and `starbreaker_decal_foreign_host_slots` lists it with the slots of the other pass:
  `starbreaker_paint_mesh_<k>`, a pointer to each different mesh, and `starbreaker_paint_meshes`, the `k` for each
  paint. The rows of this object have a number for the added slots too. Paints with the same cuts share the mesh, also
  when the added slots have other materials. `hosts` in `starbreaker_paints` is true when every paint has this
  result. A paint in which the relief decal or its host is not finished has it for all other decals, and the add-on
  refuses that paint, because it has a slot with the number -2. It is false when the pass cannot be done at all in one of the paints: then only the paint of
  the export has it, and the add-on refuses each paint change.
- `starbreaker_paint_decals` on the package root (WOR-3913): the file has the projected decals of every paint. There is one
  decal object for each projector on each object that it draws on in some paint. A decal object that some paint changes has
  `starbreaker_paint_slots_<paint>`, `starbreaker_paint_meshes` and `starbreaker_paint_mesh_<k>` as above; all its slots
  belong to its mesh. `starbreaker_paint_hidden` (0 or 1 for each paint) is there when a paint has no decal there, and that
  paint has -3 in the slots. `objects` and `slots` in `starbreaker_paints` do not count the decal objects.
  With no mark, only the paint of the export has its decals, and the add-on refuses a paint change.
- `starbreaker_paint_sheets_<paint>` on an object with slot rows, also a decal object (WOR-3914): for each slot the number of
  the copy that the object draws when the slot is a raised sheet, else -1. The slot rows keep the original materials. A paint
  with no sheet on the object has no such list, and an object with no slot rows has the same sheets in every paint. `sheets`
  in `starbreaker_paints` is true when every paint has this result. Else only the paint of the export has it, and the add-on
  refuses a paint change.
- `starbreaker_paint_blocker_<k>` on a lamp whose blockers are not the same in each paint (WOR-3916): a pointer to each of its
  collections `SB Shadow Exclusions <lamp>`. `starbreaker_paint_blockers` has the `k` for each paint, -1 for no collection.
  A paint changes them when it changes which faces near the lamp are drawn. A lamp with no such list has the same blockers
  in every paint. `blockers` in `starbreaker_paints` is true when every paint has this result. Else only the paint of the
  export has it, and the add-on does the pass at a paint change in the Realistic mode.
- `starbreaker_paint_lifts` on an object with slot rows (WOR-4027): for each paint the vertex group of the decal offset modifier.
  0 is `starbreaker_decal_offset`, `n` is `starbreaker_decal_offset_<n>`, and -1 turns the modifier off: the object has no
  decal in that paint, also when it has one in the paint of the export (WOR-4186). There its mesh can have the group
  `starbreaker_decal_offset_<n>` with no vertex. An object with no such list has the same decal offset in every paint. The passes for the relief over other objects and for the projected decals
  use the decal offset of each paint.
- `starbreaker_paint_texts` on the package root and on the empties of the projectors: a JSON text, the name of a property ->
  its text in each paint. It has only the texts that differ (the report, the receivers and their notes).
- A paint changes the hull and the parts in its row of `paints.json` only (WOR-3931). Each other object keeps its look from
  the export in every paint: a part in no row, and each object of `interiors`. That holds too for an object with no
  palette whose file has no `DefaultPalette`: it does not take the palette of the new paint. A copy of a relief decal
  changes with its host.
- On each object of the hull and of `children`: `starbreaker_scene_child`, its index in `children` of `scene.json`, or -1
  for the hull.

A package whose paints change no object has no table, and neither has a weapon or a character: the add-on cannot change
their paint. A weapon or an armour part has a separate object in the game for each paint, with its own export. A character
has no other paints.

### Choice Table

`scene.blend` of a character has the finished materials that each hair, beard and brow option gives the objects linked to it
(`character.choices`, `linked`: the scalp takes the material file of the hair), and a table that names the material of each
slot (`pipeline/blend_assembly/choice_table.rs`, WOR-3903). The object of an option has its own finished materials, so it is
not in the table. All of it is additive:

- On the package root `starbreaker_choice_materials`, a JSON text:
  `{"schema": 1, "rows": [{"slot": "HairSelect", "option": "hair_10", "object": "m_universal_scalp", "row": 1}]}`. `slot`,
  `option` and `object` (the `entity_name`) are the ones of `character.choices`. An option with more than one linked object has
  one entry for each. The option of the export has entries too, so the way back is the same.
- On the package root `starbreaker_choice_registry`: a list of materials (see `starbreaker_game_match_registry`).
- On each mesh of the object: `starbreaker_choice_slots_<row>`, the registry number of each slot, in slot order. Options with
  the same materials share a row.

An option with a slot that the exporter cannot finish has no entry, and its linked object keeps its materials. A character
whose options give no linked object other materials than the file shows has no table: for example a package that has only
the options of the file. A character with no hair and one hair to choose has a table with that one (WOR-4285).
A chosen option that has no `linked` (no hair) changes no material.

## Shader Graphs

With `ExportOptions::shader_graphs` the exporter translates the compiled G-buffer pixel shader of each material to a
shader graph. The exporter makes shared node groups from the graphs in `scene.blend`. The graph
file format is `docs/shader-graph-contract.md`. The code is
`crates/starbreaker-3d/src/shader_graph/` and the crate
`starbreaker-shadergraph`.

The CLI and the app always set it (WOR-2508; the `--shader-graphs` option is
gone). A material sidecar is shared in `Data/` and always written again
(WOR-2489), and a material with no `shader_graph` record gets the missing-data
group, so an export without graphs would strip the records that another package
needs. `false` is for library tests only.

The compiled shaders come from the user's own game data at export time. The
repository has no shader and no game value.

The old `Hair` family gets `hair_lobes` graphs (WOR-1137; the WOR-1068
prototype is now the shipped table `Hair.json`). A `%HAIR_CAP` material uses
the cap pass (`HairPS`), every other material the transparent strand pass
(`HairTransparentPS`); both blend SRC1_ALPHA. The sorted technique's opaque
alpha-tested pass draws the same colour where the alpha reaches the alpha
reference, which the transparent pass's alpha (`saturate(a / alphaRef)`) also
gives 1, so the transparent pass stands for the three passes. Fog, scattering
and instance opacity take the values of every other forward table (no fog,
opacity 1). A material with `SoftIntersection` above 0 reads the frame's depth
and gets the shared missing-data group (`runtime_value`).

### Files

| File | Content |
|---|---|
| `Data/ShaderGraphs/<variant_key>.json` | One graph. All materials with this variant key use it, in all packages of the export root. |
| `Data/ShaderGraphs/index.json` | The exporter's own record of earlier results. Consumers do not read it. |
| `Data/Engine/...png` | An engine texture that a graph reads. It is at the texture's path in the game data, below `Data/`. A 3-D texture is `..._atlas.png`: its slices side by side along U. |
| `Packages/<package name>/shader_graphs.json` | The report of this export. |

### The material record

A submaterial record of a `*.materials.json` sidecar that has a graph gets
the field `shader_graph`. This is the same for the sidecar of a paint's own
material file.

```json
"shader_graph": {
  "variant_key": "<key>",
  "values": {"WearBlendBase": 0.5, "Primary Diff": [1.0, 0.5, 0.0]},
  "textures": {"Primary_Diffuse": "Data/Textures/.../paint_diff_TEX0.png"}
}
```

- `variant_key`: the graph is `Data/ShaderGraphs/<variant_key>.json`.
- `values`: one entry for each `parameter` and `packed_field` input of the
  graph, by the name of the input. A float input has a number. A vector
  input has three numbers; a component that the graph does not read is 0.
- `textures`: one entry for each `texture` and `engine_texture` input of the
  graph, by the name of the input: the path of the image from the export
  root. The value `$RenderToTexture` is not a path: the material's slot is
  the render target of a screen, which the game draws at run time. The
  consumer uses the UI image of each object (its UI binding,
  `generated_image_path`), sRGB with straight alpha. When a translated graph
  has no image to bind, its consumer uses a target with all four channels
  set to 0 (WOR-1416). A missing path can also mean image generation failed.
  Runtime links and render-slot overrides can select a producer outside the
  exported UI bindings (WOR-2776). A screen with a proven empty target shows
  its glass, back colour and reflections with no image emission. The Clipper's
  `drak_mod_com_wall_component_150_*` "SYSTEM ACCESS" screens, which have no
  UI entity, are dark in `reference/in-game/Clipper/clipper_apis_7.png`.
  The UI that the game shows on a plain mesh's screen (the Clipper's
  `drak_clipper_upper_eng_console`) comes from a separate UI entity mounted
  on it, which has its own binding and image.
- `ui_image_missing_data` (optional): a `missing_data` record (`cause`,
  `reason`). The graph is right only for an object that no UI draws into: its
  render target has all channels 0, so the screen is dark with any glow. An
  object with a UI needs a glow that the engine sets at run time. The
  consumer keeps the graph for such an object too, so the screen draws as
  dark glass. It invents no glow, and it reports this record as missing data
  (WOR-3226). An object has a UI when its scene instance has an entry in
  `ui_bindings`, also one with no image or for another mesh. If the consumer
  cannot tell, it treats the object as one with a UI.
- A `palette_entry` input has no value in the record. Entry `1`, `2`, `3` is
  the primary, secondary and tertiary entry of the palette of the scene
  instance (`palette_id`). The shader reads the palette buffer at the layer's
  palette index minus 1, so entry 1 is the first buffer entry. The part
  `decal` (contract version 3) is a decal colour of that palette: entry `1`,
  `2`, `3` is the colour for the red, green and blue channel of a stencil
  texture (`decal.red`, `decal.green`, `decal.blue` of the palette record in
  `palettes.json`).
- A `mesh_attribute` input has no value in the record: it comes from the mesh.
- A record with no `shader_graph` field has no graph. The consumer uses its
  other fields, as before.
- `without_parallax`: only for a material with parallax. It is a second
  record with the same three fields (`variant_key`, `values`, `textures`):
  the graph of the same material with a parallax depth of 0. That graph has
  no parallax search, so it is much smaller. A consumer selects one of the
  two graphs.

```json
"shader_graph": {
  "variant_key": "<key>", "values": {}, "textures": {},
  "without_parallax": {"variant_key": "<other key>", "values": {}, "textures": {}}
}
```

- `slot_defaults` (only for a submaterial that a character's face controls
  edit, `character.controls`): an object keyed by the `texture` input name.
  Each input read from a texture slot that a serialization preset exports,
  and whose engine default is an image, has `{"slot": "TexSlot9", "image":
  "<path from the export root>"}`: the engine default image of the slot. A
  slot whose engine default is not an image is not listed. An
  exported slot with no CHF image reads that image (it is not folded to a
  constant), so a pattern can replace it later; a consumer that takes a
  pattern away puts this image on the slot.

Values of the instance: the record has the values of an object in its first
state. Wear (`Instance Wear`) is 0 and is always an input, so a consumer can
change it. Dirt and damage are 0 and are constants of the graph. The object
tint and the glow of the instance are 0, and the object is not in a fade.

Glow: a material with an emissive colour that is not 0 has the input
`Emission Strength`. Its value is the linear glow of the shader, `400 *
Glow * Glow` for the material attribute `Glow`. It is always an input (also
with the value 0), so a consumer can change it. The `emission` output of the
graph is the colour times this strength.

A packed field value is the number that the shader gets after its unpack: a
byte field as `byte / 255`, a half float as its value. A colour field that
the game stores as a square root has the square root as its value.

### The variant key

Materials with the same key have the same graph. The key is a hash of: the
compiled shader, the values that are constants in the graph (integers that
the shader uses in integer logic, and inputs that are 0 in the material), the
textures that are constants, how each texture image is read, what each pixel
input is, and the versions of the translator.

### Textures

- A texture input names its `encoding`. It comes from the format of the
  source texture file, not from the slot name: `srgb` for an sRGB format,
  `signed` for a signed two-channel normal map, else `linear`.
- A normal map image has the two channels of the game's texture in red and
  green, each as `value * 0.5 + 0.5`. In the game's normal maps the first
  channel is the slope along V and the second is the slope along U. The
  shader's own code exchanges them. The graph has that code, so the consumer
  does not exchange the channels.
- A normal slot can name a file that is not a normal map, such as a specular
  image. The game binds that file, so the slot exports it, with the `encoding`
  of the file. In a PNG export this is the same file as in any other slot that
  names the image. In a DDS export the normal slot has a `.png`, because a
  normal slot passes only BC5 through; the other slots can have a `.dds`.
- The gloss of a normal map is in the alpha of the normal map image. The
  graph has a second input for it (for example `Primary_Gloss`) with the path
  of the same image.

### When a material has no graph

The export does not stop. The record has no `shader_graph` field, and the
report gives the reason. Reasons are, for example: no binding table for the
shader family, an instruction that the translator does not have, an input
with no value in the material, a texture with no file and no value in the
binding table, a pixel input with no binding.

### Missing data (`missing_data`)

When the reason is data that the game does not have, the record has the field
`missing_data` in place of `shader_graph`, and the consumer gives the material
one shared group (`SB_MissingData`, fixed and visibly synthetic values, not a
family shader). The `cause` is one of:

| `cause` | Meaning |
| --- | --- |
| `texture_file` | A texture file that the material, or the engine default of its slot, names is not in the game data. |
| `layer_file` | A layer file that the material names is not in the game data, and the shader family has no rule for it (`HardSurface` has one: the material gets a graph). |
| `layer` | The shader reads a layer that the material does not have, a layer entry with no file, or a layer whose file has a shader with none of the layer parameters that the shader reads. |
| `per_vertex_value` | The vertex stage computes a value of the material for each vertex and the graph has no per-vertex input for it (also wind bending, which reads the time and the world's wind). |
| `random_value` | The engine gives the value a random number at run time (a TexMod jitter: a new random UV offset each period). |
| `runtime_value` | The engine supplies a value the graph needs at run time. Examples include instance glow for a DisplayScreen with an image file (a render target screen has `ui_image_missing_data` in its `shader_graph` record) and scene textures such as `$OceanNormalMap`. |
| `engine_slot` | An empty texture slot names an engine slot that only Star Engine has, and no source gives its default texture. |
| `shader_variant` | The shader cache has no compiled pixel shader of the pass for the material's flags. |
| `undefined_value` | With the material's values the shader's math is undefined (it divides by 0, for example Illum `AnimGlowNumFrames = 0`). |

```json
"missing_data": {"cause": "texture_file", "reason": "<the refusal reason>"}
```

The causes, their row counts and owners are in
`docs/retirement/missing-data-register.md`. The report counts these materials
apart (`missing_data`), not as `not_translated`.

### Stencil only (`stencil_only`)

A material whose pass only marks the stencil buffer draws nothing that is
seen (the owner's rule, WOR-1268; WOR-1272). Its record has the field
`stencil_only` in place of `shader_graph`, and the consumer makes it fully
transparent, the same as a `NoDraw` material. The literal graph would be an
opaque black surface.

```json
"stencil_only": {"reason": "<the refusal reason>"}
```

The rule is generic (not one family or material). Both must be true:

- The global script of the shader family (`float Script: STANDARDSGLOBAL
  <string Script = "...">` in the decoded effect source), with the
  material's flags, has the tag `WriteStencilMask`.
- The selected pass is unlit, writes 0 to each value of its render targets,
  and never discards (each root of the translated pass is a constant).

The first case is `ScopePBR` with the flag `%MASK` (`ScopePBRMaskPS`; 42
submaterials in the LIVE data of Dec 2026, census WOR-1132, shader evidence
WOR-1264).

Caveat: the colour write mask of a pass is pipeline state, and the shader
cache does not contain it. That the game writes no colour is the reading of
the `WriteStencilMask` tag and of the zero output, not a proof from the
shader cache.

The report lists these materials apart (`stencil_only`), not as
`not_translated` or `missing_data`.

### Mesh steps (shader-graph contract version 10)

A graph can read the mesh attributes `position_step_x`, `position_step_y`,
`uv_step_x`, `uv_step_y`, `uv2_step_x` and `uv2_step_y` (the screen
derivatives of a frame, `docs/shader-graph-contract.md`, "Mesh steps"). A
`.blend` mesh asset carries them as six point-domain `FLOAT_VECTOR`
attributes (WOR-1221):

| Attribute | Value |
| --- | --- |
| `starbreaker_step_x` | `a`: a unit vector on the tangent plane of the vertex, in the mesh's own axes (object space). |
| `starbreaker_step_y` | `b = a x N` (so `N . (a x b) = -1`, `N` the vertex normal). |
| `starbreaker_uv_step_x`, `starbreaker_uv_step_y` | The change of the first UV set along `a` and along `b`: `(du, dv, 0)`, the game's UV convention (V down, as the graph's `uv`). |
| `starbreaker_uv2_step_x`, `starbreaker_uv2_step_y` | The same for the second UV set. |

- **Which meshes.** Each mesh asset with both UV sets that has a submesh
  whose submaterial a binding table's `mesh_steps` rule names (today:
  `HardSurface` with `%PARALLAX_OCCLUSION_MAPPING`, `%USE_UV2_FOR_MACRO_MAPS`
  and `%MACRO_HEIGHT_MAP`). The writer computes the set from the material
  file of the mesh; a graph that reads a step for a material that the rule
  does not name is refused, so a graph never reads steps that were not
  written. A mesh asset that is reused from an earlier export to the same
  root and lacks the steps is written again.
- **Values.** Each UV set is affine on a triangle, so its gradient there is
  exact; a vertex takes the area-weighted mean of the gradients of its
  triangles, on the plane of its normal (the authored normal, else the
  area-weighted face normal). `a` is the direction of the gradient of the
  first UV set's `u` (any direction on the plane gives the same frame).
- **Handedness is the material's job.** The material transforms the steps object
  to world (vector), and where `dot(a' x b', Incoming) > 0` negates the three
  `*_step_y` inputs together (mirrored objects, back faces). The mesh
  has the fixed pair above, with no orientation.
- **No weld.** The values are per vertex (point domain). They are right
  because a game vertex buffer is already split at each UV seam and the
  writer keeps one Blender vertex per game vertex. A tool that welds these
  meshes (merge by distance) averages the gradients across a seam and makes
  them wrong there.
- **A mesh with no second UV set** gets no steps (no value is made up). Its
  graph also reads `uv2`, which such a mesh does not have either, so the
  material reads zeros for both, as for any graph that reads `uv2` there. A
  material is shared by all its meshes, so this cannot be a per-material
  `missing_data` cause. Whether a game mesh has such a material and no
  second UV set has not been checked. The `.glb` format does not carry the
  steps.

### Unpacked vertex colour (shader-graph contract version 15)

A plant can pack several values in the bits of its vertex colour. The game
unpacks them in the vertex shader, and the pixel gets their mean between the
vertices. The mean of the packed colour gives other values, so a `.blend` mesh
asset carries the unpacked values of each vertex, in the point domain:

| Attribute | Type | Value |
| --- | --- | --- |
| `starbreaker_unpacked_color` | `FLOAT_VECTOR` | The height of blend layer 1 (bits 2 to 5 of blue, over 15), of blend layer 2 (bits 1 to 4 of green, over 15), and the ambient occlusion (bits 5 to 7 of alpha, over 7). |
| `starbreaker_unpacked_color_alpha` | `FLOAT` | The displacement mask (bit 1 of blue). |

A mesh asset has them when it has a vertex colour and a submesh whose
submaterial the `packed_color` rule of a binding table names: `Organic` with
`%ORGANIC_WIND_BENDING`, and `Vegetation` with `%WIND_BENDING_VEGETATION` and the
parameter `PackedVertexData`. A graph that reads them for another material is
refused. A mesh asset of an earlier export to the same root that lacks them is
written again. The colour itself stays in `Color`.

### Box of pictures (shader-graph contract version 18)

A material with the rule `pictures` of a binding table (`Vegetation` with `%OCTAHEDRAL_HEMI`) draws a grid of pictures of the object, one for
each direction. The mesh in the game is one face. Its vertex shader reads only the box of the mesh and turns the face to the viewer.
The `.blend` mesh asset has that box (8 vertices, 12 triangles, each side looks out) in place of the face, with these attributes
in the point domain. The pictures are in the axes of the game's model, and the exporter turns the mesh of a model that it places, so the
mesh says where those axes are:

| Attribute | Type | Value |
| --- | --- | --- |
| `starbreaker_box_point` | `FLOAT_VECTOR` | The vertex from the centre of the box, in metres. |
| `starbreaker_box_size` | `FLOAT_VECTOR` | The size of the box, the same at each vertex. |
| `starbreaker_box_x`, `starbreaker_box_y`, `starbreaker_box_z` | `FLOAT_VECTOR` | The axes of the game's model in the axes of the mesh, length 1, the same at each vertex. The two values above are along them. |

The box is that of the packed positions of the mesh (`MeshInvBounds` of the shader). The material draws only the side where a ray comes
in. The image of a texture array has the pictures in one grid, along each row from the top left, with the name `<texture>_atlas.png`.

The pictures are as the game has them. Some materials draw the plant smaller than its full model (`OctImpostorCaptureScale` below 1), and the
pictures of a bare tree have few of its twigs. Two pictures can show at the same time between two directions, as in the game.

Known difference: where the normal in a picture points away from the viewer, Cycles leaves out the light of the sky from behind the side of the
box. These points are too dark. The light of the sun is right there.

### UV density

A mesh with a first UV set and a submesh whose submaterial takes a cover (`cover` in the table of its shader family) has the point attribute
`starbreaker_uv_density` (`FLOAT`): the area of the first UV set on one square metre of the submesh, in the mesh's own units. It is
0 where a submesh has no area. A material works out from it which size of its textures the camera needs
([Smaller textures far away](#smaller-textures-far-away)). A reused mesh asset without it is written again.

### UV metric (shader-graph contract version 12)

A graph can read the mesh attributes `uv_pixel_x` and `uv_pixel_y` (the
exact screen derivatives of the first UV set, `docs/shader-graph-contract.md`,
"Pixel derivatives"). The material makes them from one point-domain
`FLOAT_VECTOR` attribute:

| Attribute | Value |
| --- | --- |
| `starbreaker_uv_metric` | `(Pu . Pu, Pu . Pv, Pv . Pv)`: `Pu`, `Pv` are the changes of the position for a unit change of `u` and of `v` of the first UV set (the game's convention, V down), in the mesh's own units. |

- **Which meshes.** Each mesh asset with a first UV set and a submesh whose
  submaterial's family table has a `pixel_derivatives` rule (today:
  `HairPBR`, all variants). A graph that reads `uv_pixel_*` for another
  family is refused. A reused mesh asset that lacks the attribute is written
  again. A mesh can have both the mesh steps and the metric.
- **Values.** The UV set is affine on a triangle, so `Pu` and `Pv` are exact
  there (`crates/starbreaker-3d/src/pipeline/blend_assembly/mesh_steps.rs`,
  `vertex_uv_metric`); a vertex takes the area-weighted mean of its
  triangles' metrics. A triangle with no UV area is skipped; a vertex with no
  such triangle gets 0, and the UV change is 0 there (level 0).
- **No weld**, as for the mesh steps.

### A layer texture with no file (assumed values)

A layer of a material can have no file in a texture slot that the shader
reads. The game then binds a default texture, and the game data does not say
which one. The binding table can give the four channels for such a slot
(`absent`: `channels`, and the note `assumed`). The graph of the material then
has that value as a constant, and the texture is not an input of the graph.

These values are **assumed**. They are not read from the game. A note
can name the place in the old hand-made shader of the add-on (tag `last-material-builder`) that did the same thing.
The report counts each material that uses one (`assumed_values`). With no
`absent` value for a slot, a material that reads the slot with no file has no
graph.

### The report

`Packages/<package name>/shader_graphs.json`:

```json
{
  "version": 10,
  "graphs_translated": 21,
  "families": {
    "HardSurface": {
      "materials": 47,
      "translated": 45,
      "variants": 21,
      "from_cache": 0,
      "assumed_values": {"materials": 12, "textures": {"Wear_Detail": 12}},
      "not_translated": {"<reason>": ["<material file>: <submaterial>"]},
      "missing_data": {"<cause>": ["<material file>: <submaterial>"]},
      "stencil_only": ["<material file>: <submaterial>"],
      "without_parallax": {"materials": 30, "variants": 12, "not_translated": {}},
      "runtime_flags_missing": {"<runtime flag>": ["<material file>: <submaterial>"]},
      "missing_layer_files": {"<layer file>": ["<material file>: <submaterial>"]},
      "graphs": {
        "<variant_key>": {
          "class": "compiled_translation",
          "scalar_nodes": 390, "tidy_nodes": 264, "regions": 9,
          "texture_reads": 7, "volume_textures": 1, "inputs": 26,
          "before_encode": [true, true, true],
          "compared": 40, "set_aside": 0, "worst_error": 0.0002
        }
      }
    }
  }
}
```

- `graphs_translated`: the graph files that this export translated and
  wrote. It is 0 when all results came from the index.
- For each shader family: the number of material records, how many have a
  graph, the number of different variant keys, how many results came from
  the index, and each reason with the materials that have it.
- `assumed_values`: how many of the materials with a graph have an assumed
  value for a layer texture with no file, and for each such texture
  (`<layer>_<texture>`) how many materials. Version 2 of the report added
  this field.
- `graphs` (version 3): each graph file that this export translated and
  wrote. A file from an earlier export is not here. `scalar_nodes` is the
  size of the shader's scalar graph for the variant, `tidy_nodes` the number
  of nodes that the renderer gets from the file. `volume_textures`: 3-D
  textures that the graph reads from an atlas. `before_encode`: for albedo,
  normal and reflectance, true if the graph has the value before the G-buffer
  encode; `null` for a forward pass (version 6), which has no encode.
  `compared`: the pseudo-random inputs on which the file gives the
  numbers of the scalar graph, `worst_error` the largest relative error on
  them. `set_aside`: inputs that do not count, because the shader itself
  gives a value that is not finite there. A file that differs on one input
  is not written: its materials are in `not_translated` with the reason "the
  tidy graph is not equal to the scalar graph".
  `class` (version 7): `compiled_translation`, or `compatibility_prototype`
  for a `hair_lobes` graph of the opt-in old `Hair` prototype. Such a graph's
  proof covers its cut values only: Blender lights them with its own lobes,
  so it is not a translation of the game's picture. The log names how many
  new graphs of a family are compatibility prototypes.

- `without_parallax` (version 4): how many materials with a graph also have
  a graph without parallax, the number of different variant keys of those
  graphs, and each reason with the materials that have parallax and no such
  graph. `variants` of the family does not count these graphs. `graphs` has
  them.
- `runtime_flags_missing` (version 5): for each runtime flag, the materials
  with a graph whose compiled shader does not have the flag, although the
  material wants it (see "Which compiled shader"). Such a graph lacks what
  the flag gives: no `emission` output, or no `discard` output. The table is
  empty when each material got a shader with all its flags.
- `stencil_only` (version 9): the materials whose pass only marks the
  stencil buffer (see "Stencil only"). They count in `materials`, not in
  `translated`.
- `missing_layer_files` (version 10): for each layer file that a material
  names and the game data does not have, the materials that have a graph all
  the same (`HardSurface`: the engine keeps the layer with default values, see
  "Missing layers" in `docs/shader-graph-contract.md`). The material record
  keeps the authored path in `layer_manifest`.

The same lines go to the log at the information level.

### The index

`Data/ShaderGraphs/index.json` has the result for each material by a hash of
what the result depends on: the material record (texture paths), the
material as its material file gives it (family, flags, values, layers), the
binding table, the versions, and the identity of the shader cache files in
`Data.p4k` (`Engine\ShaderCache_Vulkan.pak` and `Engine\ShaderCache_EXT.pak`:
offset, sizes, CRC and time of each entry). The compiled shader and the pixel
input binding come from those files, so the hash needs no read of the shader
cache. A later export to the same root takes the result from the index if
the graph file and the texture files are still there. It then translates
nothing, and it does not open the shader cache. The exporter opens the
shader cache at the first material that is not in the index. A change to one
of these things gives a new hash, and only that material is translated
again. A new game build with other shader cache files gives each material a
new hash. The hash does not see the code that selects the compiled shader
of a material or binds its pixel inputs. A change to that code gets a new
`SELECT_VERSION` (`crates/starbreaker-3d/src/shader_graph/select.rs`), which
is one of the versions in the hash.

A refusal has no file that a later export can check, and a fix can give a
refused material a graph with no version change. The index thus records the
exporter build that wrote it (`exporter`: the exporter source digest, as in
the build stamp). An index of another build keeps its graphs, but each
refusal in it (of the material, or of its graph without parallax) is
dropped, and the material is translated again (WOR-2429).

Index format 4 invalidates older stored results once. Engine texture paths
now keep one `Data/` root, including source paths that already start there,
and image-size refusals distinguish an existing input from a missing slot.

The exporter makes the graphs of the materials of one sidecar that are not
in the index on all cores (the `--threads` setting). The files and the
records are the same as on one thread.

An export always writes its material sidecars, also with
`--skip-existing-assets` (CLI) and without "Overwrite existing assets" (app).
A sidecar holds the export's shader graph records, so an existing sidecar of
an older export or of one without the shader graph option has the same time
as its `.mtl` but no records, and its materials import as missing data
(WOR-2489). Only meshes, textures and shader graph files
(`ExportedFileKind::may_keep_existing_copy`) keep an existing copy that has
the time of its source. A plain slot and a normal slot that name one normal map
ask for one file name but get different images. If the existing file is the image
of the other slot, the export keeps it and writes its own as `<name>-<hash>.png`,
the name that the second image gets in a full export.

### Pixel input bindings

A pixel shader does not say what its inputs are (texture coordinate, tangent,
vertex colour). A name such as `TEXCOORD2` is only the label of a link
location. The vertex shader decides it. So the exporter reads the vertex
shaders (`crates/starbreaker-shadergraph/src/vertex.rs`):

1. The candidates are all vertex shaders of the family that give each input
   of the pixel shader (same location and type), with the same value of each
   runtime flag that the two entry points both have. The pair is not unique.
   The generation flags of a candidate are a part of the material's flags
   (the cache keeps for a vertex shader only the flags that it uses), and of
   those candidates only the ones with the most flags count: with the flag
   for vertex colours, the shader that passes the colour counts, and the one
   that writes white does not.
2. Only the vertex shaders of a static mesh are used: the streams
   `POSITION`, `TANGENT`, `BINORMAL`, `TEXCOORD0`, `SECOND_UV` and `COLOR`
   with a position, no texture (also no array of textures or samplers) and
   no storage buffer. A vertex shader with
   no position (the triangle of a full-screen pass) draws no mesh.
3. The exporter runs each one on four probe vertices with known streams (the
   tangent frame packed as the mesh stores it). The object matrix and the
   texture matrix of the material are the identity. Each output scalar that
   is equal to a probe value on all probes gets its name: a component of
   `uv`, `uv2`, `tangent`, `bitangent`, `normal`, `position`, `color` or
   `color_alpha`. A scalar that is the same on all probes is a constant,
   except a mesh value times a product of uniforms: the probe gives each
   uniform 0, which is not the material's value, so that scalar is the mesh
   value times the product for the material. A
   scalar that is the length of the position is the distance from the
   camera: the `view` input `view_distance` of the graph. A scalar that is
   `0.5 * x + 0.5 * w` or `-0.5 * y + 0.5 * w` of the clip-space position
   that the shader writes is an axis of the position on the screen: the
   `view` input `screen_position`. A scalar that is the clip-space `w` that
   the shader writes (the same value, not a constant) is the depth: the
   `view` input `view_depth`. A scalar that is the dot product of the
   tangent, the bitangent or the normal with the vector from the point to
   the camera is the `view` input `view_tangent`. A scalar that only
   multiplies constants and uniforms is one number for each material, from
   the values that the binding table gives the uniforms.
4. All candidates must agree. If they do not, or if there is none, the
   material has no graph, and the report gives the reason. Two derived
   values agree if they are the same instance value (`vertex_instance`,
   below) or both no instance value. A derived value that is an instance
   value in one candidate and not in another does not agree, also if more
   candidates have one of the two (WOR-961). An integer output is named by
   its signed value.

An input with no name has no binding: the handedness sign of the tangent
frame, and a value that the vertex shader derives (for example the position
on the screen). A material whose graph reads such an input has no graph. One
exception is in the binding table: `vertex_instance` names a member of the
instance data in the vertex shader. A derived value that is made from that
member is the instance value of that name (`instance_floats`).
`uniform_sources` gives a uniform of the pixel shader a source of this list
(for example a mesh attribute), with a note that starts with "assumed".

The binding is part of the variant key. The index hash has the shader cache
files that give it.

Limit: the probe does not move the UV. A material with a texture matrix that
is not the identity gets the UV of the mesh in the graph.

### Which compiled shader

The game has many compiled shaders for one entry point. The exporter selects
one with the flags of the material:

- The generation flags (`StringGenMask` of the material) must be equal, for
  the flags that are in the cache key of a pixel shader. The engine keeps in
  a key only the flags that the code of the shader uses: a flag that selects
  only the passes of the technique (UIMesh `%DEPTHPASS`, in no cache entry),
  or that only the vertex shader uses (HologramCIG `%EQUALIZER`), is not in
  the key of the pixel shader. The exporter leaves out the flags that no
  cached pixel shader of the family has. A flag of another pixel entry point
  stays, so the material is refused (see the forward pass below). The vertex
  shader is selected with all the flags of the material.
- The runtime flags are the flags of an object in the surface pass. The
  binding table names them (`runtime_flags`). A material with an alpha test
  also has the flag `alpha_test_flag`: that shader discards the pixels below
  the limit, and the graph has a `discard` output. The exporter takes the
  shader with the nearest runtime flags. The shader cache has only the
  combinations that the game used, so the nearest shader can lack a wanted
  flag. The report names each such material (`runtime_flags_missing`).
- Some generation flags take the surface pass out of the technique of the
  shader. Examples: `HairPBR` with `%HAIR_CAP` (the scalp) and `Eye` with
  `%EYE_SPECULAR_OVERLAY` or `%EYE_AO_OVERLAY` (the wet and shadow layers
  of the eye). The game draws such a material only in its forward pass,
  blended over the surface behind it. The binding table names that pass for
  the flag (`forward` with a `flag` in a G-buffer family), and the graph is
  the one of the forward pass (see the shader graph contract, "Flag-selected
  forward passes"). A flag with no such pass in the table has no graph: the
  reason in the report names the pixel shaders that the cache has with its
  flags (for example `HairPS`, `EyePS`).

### The binding table

The compiled shader gives the bit layout of its packed parameter words. It
does not say which material attribute the game puts into each field. That
rule is a data file for each shader family:
`crates/starbreaker-shadergraph/data/<family>.json`. It has format rules
only (which attribute, which bits, which encoding, which texture slot). It
has no value of a material. A field that the shader reads and the table does
not have is refused by name, so a table that does not fit a new game build
gives a reason in the report and not a wrong value.

Other fields of the table:

- `runtime_flags`, `alpha_test_flag`: see "Which compiled shader".
- `material_attributes`: a leaf of the shader that is an attribute of the
  material itself (for example the emissive colour, the glow, the alpha test
  limit), with its encoding and, for a value that a consumer controls, the
  name of the graph input.
- `parallax_scale`: the public parameter that is the depth of the parallax.
  See `without_parallax` in "The material record".
- `material_textures` and `layer_textures`: the texture slot of each texture,
  and the assumed value for a slot with no file (`absent`).
- `layer_array` and `layer_names`: a material block that holds its layers as
  an array (`LayerBlend_V2`: `layerDefinition[8]`). Element `k` is the layer
  `layer_names[k]` of the material file.
- `material_words`: the fields of a word of the material itself (not of a
  layer), with the same field rules as `layer_words`. The sources are
  `param.<public parameter>`, `material.<attribute>` (0 if the material file
  does not have it) and `virtual.<virtual input>` (1 if a texture slot of
  the material names it). A field can have a `constant` in place of its
  sources, or a value for a source that the material does not have
  (`if_missing`); each has a note that starts with "assumed".
- `parameter_names`: a member of the material block that a public parameter
  with another name fills.
- `texture_ids` and `texture_arrays`: a shader that reads its layer images
  from image arrays that the game makes at run time. `texture_ids` names
  the layer of each word of array indices; `texture_arrays` names the layer
  texture of each array. See "Image arrays" in
  `docs/shader-graph-contract.md`.
- `divide` on a `material_attributes` rule or a word field: the value is
  divided by this number after the encode (the `.mtl` stores `Shininess`
  from 0 to 255, the shader reads 0 to 1).
- A leaf `size(<image>).x` or `.y`: the width or height of level 0 of the
  exported file of that texture. It has a value only when the material has
  the file.
- `screen_derivative`: one assumed value for each screen derivative of the
  shader (Blender has none), with a note that starts with "assumed". With no
  rule, a derivative that is not for a texture read is refused.
- `pixel_derivatives`: the screen derivatives of the first UV set are exact,
  per pixel (`uv_pixel_x`, `uv_pixel_y`), with why. The writer adds the UV
  metric to the family's meshes (see "UV metric").
- `screen_emission`: a G-buffer screen rule with the material texture key,
  the generation flag that enables the image branch, and the missing-glow
  diagnostic. The exporter keeps a proven dark surface when the emissive
  slot is empty and the effective pass omits the image branch. See
  `DisplayScreen` in `docs/shader-graph-contract.md`.
- `dither_textures`: a texture that the shader reads with a texel fetch for
  each pixel as a noise value. The read is the `view` input `view_dither`.
  Each has a note that starts with "assumed".

## Path Rules

- Source game paths are normalized to forward slashes and kept beneath canonical `Data/...` paths rooted at the export directory.
- Case is canonicalized from the actual P4k entry when possible so `Objects` and `objects` do not create duplicate export trees.
- A manifest path has the exact case of the file on disk, also for a file reused from an earlier export in the same folder (WOR-3245).
- Canonical textures preserve the original game-relative location whenever a direct source texture exists.
- Generated mesh and sidecar paths remain stable for the same source geometry or material path.

## Animation Records

Default-pose GLB exports bake only the selected clip's keyed components at
their final sample. An unkeyed rotation or position keeps its bind value;
entirely unkeyed bones remain at bind locally. Cached world transforms are
recomputed through the hierarchy, while inverse-bind transforms remain intact.
The bake uses the skeleton's native CryEngine Y-up basis (quaternions reordered
from `xyzw` to `wxyz`, positions unchanged), before normal glTF emission and its
`CryEngine_Z_up` wrapper. The per-sample Blender Z-up conversion below belongs
only to animation sidecars and is unchanged by default-pose baking. Decomposed
viewer exports default to bind pose with sidecars rather than a baked pose.

Only the root entity carries animations: `root_entity.animations` is an
optional array holding every discoverable clip for the root skeleton and the
attached children's skeletons and controller-bearing interior rigs (`decomposed.rs`). Root/shared clips are merged by clip name; child controllers retain their own namespace.
Animations are discovered by:

1. Locating the skeleton's `.chrparams` CryXmlB file (derived by swapping extension from `.chr`)
2. Parsing the animation map and `$TracksDatabase` reference (usually a `.dba` file).
   `#filepath` is a running directive: each event resolves under the `#filepath`
   in effect where it is declared (a file may declare several), directive names
   are case-insensitive, and the prefix is always joined to the event's path by
   exactly one separator (an empty `#filepath` leaves the path as given).
3. Pairing every event with the CAF its resolved path names
   (`animation/matching.rs`): the tracks-database entry of that name — entry `i`
   of the database's metadata owns key block `i` — or else the loose `.caf` file
   at that path. Nothing else decides the pairing: not the bones a block
   animates, not the words in a name. An event whose CAF is stored in neither
   place gets no clip. For the root rig, database entries that no event names
   follow under their database path as the clip name. A key block that cannot be
   decoded yields no clip and leaves a gap: the blocks after it keep their index
   and so their own metadata entry. A loose CAF that is stored but cannot be read
   or decoded is logged as a warning and costs only its own event.

The default-pose bake resolves its event by the same rule (`clips_for_caf_path`),
loose CAFs included.

A clip merged by name across rigs carries every contributor's bones, each tagged
with its `source_skeleton_path`. In the game each rig plays its own animation of
that name, so the clip keeps every contributing animation apart
(`animation/rig_sources.rs`):

- `sources` — the timing and anchor of every contributing animation, in merge
  order: `{skeleton_path, fps, frame_count, start_rotation?, start_position?}`,
  the values of that animation's own clip (keys absent there are absent here).
  Records equal in every field are one record, so an animation reached through
  several entities is listed once. A record identifies a rig's rate, length and
  start pose, not a key block: two animations of one rig that agree on all of
  them share a record. A rig that contributes no channel has none, and every
  record is named by at least one channel.
  `skeleton_path` is the rig the record's channels name in their
  `source_skeleton_path` (compare without case, slash direction or a leading
  `Data/`). A channel read for the hull and re-stamped to the geometry that owns
  its node moves to that rig's record: the hull's timing and start pose, with the
  owning rig's path. The hull keeps a record only when it keeps a channel.
- Every channel (each variant of a variant array included) carries `source`, the
  index of its animation in `sources`. Its key times are frames at that
  animation's `fps`, within `0..=frame_count` of that record.
- A bone's entry is one channel or a flat array of variants. A contributor that
  brings an array joins it variant by variant; an array never holds an array.
- The clip-level `fps` / `start_rotation` / `start_position` / `fragments` stay
  the first contributor's. The clip-level `frame_count` is the longest
  contributor's duration in frames at the clip-level `fps` (rounded up). A
  contributor whose rate cannot be related to the clip's (one of the two is
  missing) is logged and does not extend the clip.

A consumer times and anchors a channel by its `sources` record: played forward
every animation starts with the clip and a shorter one holds its last key;
played backward (a fragment with `speed: -1`) every animation starts at its own
end. The Blender addon reads only `skeleton_path`, to pick a landing gear rig's
clips, and still uses the clip-level values. Clips that were not built by this merge (the player's) have no
`sources`; their clip-level values apply to every
channel.

Known gaps of the pairing (flagged, not worked around):

- The engine's global CAF index (`Animations/Animations.img`) is not parsed, so
  an event whose CAF lives only in a tracks database its own chrparams does not
  declare gets no clip.
- Only the last `$TracksDatabase` of a chrparams is read; a file declaring
  several loses the events stored in the others.
- Wildcard animation rules (`name="*"`) are not expanded into events.
- A merged clip has one set of fragment references (the first contributor's);
  the other contributors' own fragments are dropped.
- Clips are merged by name alone, so unrelated items whose animations share a
  name (the `open` / `close` of a power plant, a jump module and a fuel port)
  land in one clip and play together.
- The Blender addon ignores the timing in `sources`: it times every channel by
  the clip-level `fps` / `frame_count` and anchors it on the clip-level start pose.
- A loose CAF holding several key blocks yields one clip per block, all under
  the event's name, so they merge into one clip. Which block the engine plays
  is not known.
- Event names are compared case-sensitively and the first declaration of a name
  wins. Seven chrparams in 4.10.2 declare names differing only in case (a
  consumer with case-insensitive names collapses them), and 45 declare the same
  name more than once (`animation_paths` keeps every path, the export uses the
  first).

When there is no root skeleton (socpak interior exports), child clips are
keyed per entity type so identically-named clips on different entities (every
door's `door_open`) stay separate, and each such clip gains a human-readable
`display_name`.

Child `SAnimationControllerParams` are resolved before merging. Their IDs use
`item_<first 16 SHA-256 bytes in hex>__<clip>` from lowercase owner plus normalized
rig path, preserving sidecar names within ustar limits. Fragment animation IDs use
the same namespace, and the sidecar carries `owner_entity`; `display_name` remains
human-readable. This prevents a child's `door_open` from selecting an unrelated
root animation. Interior controllers come from entity-class identity where
available (a `.soc` entity's `EntityClassGUID`, kept when the entity authors
inline geometry; the first class-spawned placement of a geometry supplies it
when the geometry also appears as raw `IncludedObjects`), otherwise an exact
DataCore geometry-path relationship; conflicting controller definitions are
left unresolved. Interior clips are keyed per geometry, so every placement of
that geometry (each a rig of its own) shares them. Both catalogue and export use this
discovery and naming rule. Decomposed GLB interiors preserve the NMC hierarchy
for the animated CGA category, leaving those vertices unbaked so transforms
apply once; static CGF interiors retain the flat-mesh path.

**Animation Clip Structure:**

Each animation clip object (`animation/serialise.rs`, `clip_to_json`) contains:

- `name` — animation identifier (e.g., `lg_deploy_l`, `lg_retract`, derived from .chrparams event name)
- `fps` — playback frame rate (integer, typically 30)
- `frame_count` — the last keyframe time across all channels, rounded up (not a count of samples)
- `bones` — map of bone keys to channel objects (see Bone Identification)
- `start_rotation` / `start_position` — optional DBA-metadata clip start pose
  (`[w, x, y, z]` and `[x, y, z]`, in the same Blender convention as the
  samples). The addon uses it as the anchor for
  `result = bind ⋅ (start⁻¹ ⋅ sample)`; CAF clips omit both and the addon
  anchors on the first sample.
- `fragments` — optional Mannequin ADB fragment metadata for clips reached from the owning entity's `SAnimationControllerParams` (`animation/mannequin.rs`): `fragment`, `guid`, `tags`, `frag_tags`, `blend_out_duration`, `option_weight`, `scopes`, `scope_defs`, `animations` (each with `name`, `blend` timings, and optional `flags` / `speed`), and optional `procedurals`. `option_weight` is absent when the ADB fragment sets no `OptionWeight` (Mannequin then weighs the option 1); exports before WOR-1856 wrote `null` there. Each entity runs its own Mannequin controller: a fragment that several owners carry (e.g. `SeatState` on a pilot seat and on the arms it drives, each clip with its own `owner_entity`) plays one option per scope in each owner
  - `scope_defs` — optional, present whenever `scopes` is: one record per
    name in `scopes`, in the same order, from the ControllerDef `ScopeDefs`
    entry of that scope: `name`, `tags` (the ScopeDef `Tags` split on `+`;
    `[]` when absent), and, when authored, `context` (string) and `layer`
    (integer). Mannequin picks the fragment option for each scope by that
    scope's own tags and stacks scopes by layer; a scope with tags
    `["Landing_Gear_A"]` plays the option tagged `Landing_Gear_A`, an
    untagged scope the untagged option. Fragment and scope names match in any
    case, as in the engine; `name` keeps the spelling used in `scopes`
    (exports before WOR-3055 lost `context`, `layer` and `tags` when the
    `ScopeDefs` spelling differed in case). A scope with no `ScopeDefs` entry
    carries only `name` and `tags: []`. Packages without the field keep the
    name-only `scopes` behaviour.

**Bone Channel Structure:**

Each bone channel contains:

- `rotation` — array of `[w, x, y, z]` quaternions (Blender wxyz convention after axis conversion) per keyframe
- `rotation_time` — array of source frame times parallel to `rotation`; if omitted, consumers should fall back to array indices
- `position` — array of `[x, y, z]` position vectors (Blender Z-up convention) per keyframe
- `position_time` — array of source frame times parallel to `position`; if omitted, consumers should fall back to array indices
- `has_rotation` / `has_position` — boolean flags indicating which channels are actually animated
- `source_skeleton_path` and, when the hash resolves to a skeleton node,
  `source_node_name` — the rig the channel was extracted from
- `blend_mode` — optional `"additive"` or `"override"`, from
  `classify_bone_blend_modes` (override when the bone's bind position lies
  outside the bounding box of its position samples). Bones without it default
  to additive.

**Bone Identification:**

Bone keys are always the bone's CRC32 hash as an uppercase hex string with a
`0x` prefix and no zero padding (`format!("0x{:X}")`, e.g. `"0xC1571A1A"`).
Names are never used as keys; `source_node_name` carries the resolved name.
When two channels in one clip share a hash, the key's value is an **array** of
channel objects instead of a single object; consumers must accept both shapes.

**Serialization Format:**

The inline `root_entity.animations` array in `scene.json` carries
lightweight **index records**: each clip with its `bones` map removed and a
`sidecar` field added (`split_clip_for_sidecar`). `sidecar` is a path
relative to the package directory (e.g. `animations/lg_deploy_l.json`). The
full clip, including `bones`, lives in that companion file at
`Packages/<package name>/animations/<sanitized-clip-name>.json`.

This split keeps `scene.json` small and lets the Blender addon load animation
keyframe data lazily — only when the user actually applies a clip. The sidecar
filename is derived from the clip name with characters outside
`[A-Za-z0-9_.-]` replaced by `_`; collisions are disambiguated with a numeric
suffix (`_2`, `_3`, …).

For shared skeletons or components, all clips are listed and the
Blender addon filters by context.

**Example:**

`scene.json` (index record only):

```json
{
  "name": "lg_deploy_l",
  "fps": 30,
  "frame_count": 120,
  "sidecar": "animations/lg_deploy_l.json",
  "fragments": [
    {
      "fragment": "Landing_Gear",
      "frag_tags": ["Deploy"],
      "tags": ["Landing_Gear"],
      "scopes": ["LandingGear", "LandingGearFront", "LandingGearLeft", "LandingGearRight"],
      "scope_defs": [
        {"name": "LandingGear", "context": "Ship", "layer": 1, "tags": []},
        {"name": "LandingGearFront", "context": "LandingGearFront", "layer": 0, "tags": ["Landing_Gear"]},
        {"name": "LandingGearLeft", "context": "LandingGearLeft", "layer": 0, "tags": ["Landing_Gear"]},
        {"name": "LandingGearRight", "context": "LandingGearRight", "layer": 0, "tags": ["Landing_Gear"]}
      ],
      "animations": [{"name": "landing_gear_extend", "flags": "ForceSkelUpdate"}]
    }
  ]
}
```

`Packages/<package name>/animations/lg_deploy_l.json` (sidecar body):

```json
{
  "name": "lg_deploy_l",
  "fps": 30,
  "frame_count": 120,
  "bones": {
    "0xC1571A1A": {
      "has_rotation": true,
      "has_position": true,
      "rotation": [
        [0.707, 0.0, 0.0, 0.707],
        [0.708, 0.0, 0.0, 0.705]
      ],
      "rotation_time": [0.0, 5.0],
      "position": [
        [0.0, 0.0, 0.0],
        [0.1, 0.0, -0.05]
      ],
      "position_time": [0.0, 5.0]
    }
  },
  "fragments": [
    {
      "fragment": "Landing_Gear",
      "frag_tags": ["Deploy"],
      "tags": ["Landing_Gear"],
      "scopes": ["LandingGear", "LandingGearFront", "LandingGearLeft", "LandingGearRight"],
      "scope_defs": [
        {"name": "LandingGear", "context": "Ship", "layer": 1, "tags": []},
        {"name": "LandingGearFront", "context": "LandingGearFront", "layer": 0, "tags": ["Landing_Gear"]},
        {"name": "LandingGearLeft", "context": "LandingGearLeft", "layer": 0, "tags": ["Landing_Gear"]},
        {"name": "LandingGearRight", "context": "LandingGearRight", "layer": 0, "tags": ["Landing_Gear"]}
      ],
      "animations": [{"name": "landing_gear_extend", "flags": "ForceSkelUpdate"}]
    }
  ]
}
```

**Import Modes (Blender Addon):**

The Blender addon provides four playback modes per animation:

- **None** — leave skeleton bones in bind pose, do not apply animation
- **Snap to First Frame** — apply rotation and position from keyframe 0 only
- **Snap to Last Frame** — apply rotation and position from the literal final keyframe, except source-tagged cyclic transition clips (for example Mannequin Open/Close clips whose first/final samples return to the same state) use the timed transition pose selected from the exported source samples; the end of a forward `Retract` fragment is always the final keyframe
- **Insert as Action** — create a Blender Action with per-bone f-curve channels for full timeline playback

**Compatibility:**

- Sidecars generated without animations (older exports) simply omit the `animations` array; the Blender addon gracefully skips animation UI if absent.
- Future exports may extend this format with additional fields such as per-bone rotation/position masks, compression metadata, or event markers. Importers should safely ignore unknown fields.

## UI Bindings

Ship screen textures are rendered at export time by the `starbreaker-ui`
crate and written into the shared `Data/UI/Generated/` tree. Each
`children[]` entry and each interior placement (`interiors[].placements[]`)
carries a `ui_bindings` array that records the provenance and output location
of every resolved screen for that entity. The root entity carries none.

### `UiBinding` shape

The struct is `UiBinding` in `crates/starbreaker-3d/src/types.rs`; the JSON is
written by `ui_binding_json` in `decomposed.rs`. Every field below is always
present (optional values serialize as `null`). The struct's
`canvas_widget_canvas_path`, `canvas_widget_url_postfix`,
`canvas_widget_url_optional`, and `canvas_variable_binding` are internal and
not serialized.

| Field | Type | Description |
|---|---|---|
| `binding_kind` | string | Screen category: `"mfd"`, `"radar"`, or `"physical"` (annunciators, doors, gauges, …). |
| `source_entity_name` | string | Entity that contributed the binding. |
| `helper_name` | string or null | Named helper on the seat/dashboard that places this screen (e.g. `Screen_Annunciator_L`). The same name appears as the Blender mesh name. |
| `default_view` | string or null | The resolved default view name. |
| `default_state_is_off` | bool | `true` when the authored default view had no concrete content (null/zero or shell canvas). The exporter still renders an "on" image from the first concrete view; consumers can use the flag to start the screen off (the addon stores it on the object). |
| `default_state_name` | string or null | Authored default state name. |
| `default_light_color` | `[u8; 4]` or null | Authored default light colour (RGBA). |
| `default_light_intensity_milli` | u16 or null | Authored default light intensity × 1000. |
| `canvas_guid` | string or null | DataCore GUID of the BuildingBlocks canvas record (for MFDs, the frame canvas). |
| `canvas_record_name` / `canvas_record_path` | string or null | DataCore name / path of that canvas record. |
| `content_canvas_guid` | string or null | GUID of the per-helper content canvas resolved from the parent vehicle's `SCItemUIView_DashboardCanvasDef`. Rendering prefers it over `canvas_guid`, except for MFDs with a distinct frame canvas, which render the frame. |
| `content_canvas_record_name` | string or null | DataCore name of the content canvas record. |
| `dashboard_view_index` / `dashboard_screen_slot` | u32 or null | `View[]` index and `screens[]` slot in the dashboard canvas def that supplied `content_canvas_guid`. |
| `screen_name_loc_key` | string or null | Localization key for the MFD screen name from the resolved `SMFDView.name` (e.g. `@ui_MFD_View_TargetStatus`), injected into the frame canvas's `text_ScreenName` footer. `null` for non-MFD bindings. |
| `transit_location_loc_key` | string or null | Localization key of the transit location a lift-call console serves (nearest `SCTransitDestination`). It sets the console's floor-name heading and is part of the render identity. |
| `mfd_background_enabled` | bool or null | For `mfd` bindings: the seat dashboard's `SMFD.backgroundEnabled` for this screen (`SCItemSeatDashboardParams.MFDParams.MFDs[]`, matched by `helper_name`). The engine pushes it as the MFD namespace boolean that gates the content view's body background; `false` (the 400i holographic pilot MFDs) renders the UI without that backplate. Part of the render identity. `null` when no dashboard entry names the screen (WOR-2158). |
| `mfd_holographic` | bool or null | For `mfd` bindings: the screen item's `ItemDashboardScreenMFDParams.isHolographic`. The engine pushes it as the MFD boolean `holographicMFD`, which gates the content view's full-frame grounding fill (`Background` colour at 0.1 alpha): `true` (the 400i holographic MFDs) keeps it, `false` (physical `Vehicle_Screen_MFD` screens) hides it. Part of the render identity. `null` when the item has no MFD params (WOR-2169). |
| `owner_source_file` | string or null | Host SWF path of the owning UI component. |
| `owner_visibility_tags` | array of strings | `Tag.tagName`s of the owning entity's `UIOwnerEntityComponentParams.visibiltyTags` (DataCore spelling), in authored order; `[]` when it has none. Checked in the game (WOR-2191): the UI of a `Vehicle`-tagged owner (the Gladius flight HUD on `hud_plane`) shows only in the seated pilot view and is hidden in free cam, while untagged owners (radar hologram, MFDs) stay. A consumer that matches a free-cam capture hides `Vehicle`-tagged UI; a seated-pilot render keeps it. Not part of the render identity. Older exports lack the key: read it as `[]`. |
| `owner_brand_style` | string or null | `BuildingBlocks_Style` record name (lowercased, e.g. `s_rsi_hud_2025`) of the seat dashboard that names this screen's canvas (`PhysicalScreenParams`, MFD views): its manufacturer's `SCItemManufacturer.BuildingBlocksStyle`. It can differ from the ship's (the RSI Apollo is `RSI`, its dashboard `RSI_2025`). The canvas and every canvas nested in it pick their brand entry by it. Part of the render identity; `starbreaker ui render` reads it back. `null` when the screen's own data names the canvas. Older exports lack the key: read it as `null` (WOR-2228). |
| `runtime_image_source` | string or null | Runtime image source, when authored. |
| `generated_image_path` | string or null | Export-root-relative path of the generated PNG (see below). `null` when rendering failed. |
| `generated_context_manifest_path` | string or null | Path of the `scene.json` that owns the binding. |
| `generated_resolved_source_path` | string or null | Source the render resolved: `runtime_image_source`, else the widget canvas path, else `canvas_record_path`, else `"unknown"`. |
| `generated_backend` | string or null | Rendering backend; always `"starbreaker-ui"` when an image was produced. |
| `generated_provenance` | string or null | A JSON object **encoded as a string**: `resolved_canvas_ids`, `resolved_canvas_names`, `selected_style_source`, `selected_swf_source`, `render_backend`, `fallback_counters`, `unresolved_references`, `confidence`. |
| `generated_confidence` | u8 or null | 0–100 score of how completely the binding resolved (content canvas, image source, record name, helper name). |
| `ui_screen_aspect_w_over_h` | f32 or null | Physical aspect (width / height) of the screen mesh's render-target faces (`ui_pipeline/screen_aspect.rs`). It drives the render proportions of physical and radar screens; `null` when the mesh can't be measured. |
| `ui_screen_corners` | 4 × [x, y, z] or null | The same render-target faces' vertices at the four UV corners, `[TL, TR, BR, BL]` (smallest u+v, largest u−v, largest u+v, smallest u−v), in the host mesh's model space (metres). The ship UI scoreboard pairs an in-game capture with the screen by this quad's shape (WOR-2009). Not part of the render identity. `null` when the faces can't be located or the mesh has no UVs; screens drawn on engine-built UI planes (helper-only nodes) have none. |
| `ui_map_frame_type` | string or null | The entity's `UIMapEntityComponentParams.frameType` (radar and map displays only). `Sphere3D`: the game draws the radar as a 3D holographic volume (a `HolographicProjection` sphere scaled to `displayParams.radius`), with no flat plane and so no `ui_screen_corners`; `Ellipse2DRTT`: the radar renders into a target shown on a screen mesh. The ship UI scoreboard keeps holo radars out of the flat-screen compare (WOR-2020). Not part of the render identity. `null` for every other binding. |
| `ui_rtt_stage` | object or null | `{field_of_view_deg, card_stage_radius_m}`: the source entity's RTT camera (`UIRenderToTextureEntityComponentParams.fieldOfView`, vertical, and `UISimpleRenderNodeEntityComponentParams.cardStageRadius`), set only when its `defaultPreviewScene` puts the cards on the stage radius (`cardsUseStageRadius`, the HUD projectors' `BuildingBlocks_PreviewSceneEnhancedRealityRtt`). A `useRaw` canvas on that stage is authored in metres (the HUD projectors; the holographic MFDs share the stage but their `auto` canvases stay pixel-space); the UI layout maps it to pixels at `(canvas_h / 2) / (card_stage_radius_m · tan(fov / 2))` per metre, origin at the target centre (WOR-2179). Part of the render identity. `null` for pixel-space screens. |
| `holo_volume` | object or null | Raw `UIMapEntityComponentParams` values of a map/radar display (`pipeline/holo_volume.rs`, WOR-2200): `frame_type` (`"Sphere3D"`: the engine builds the hologram at `helper_name` and there is no screen mesh; `"Ellipse2DRTT"`: drawn on a screen mesh), `radius` (metres), `orientation_deg` ([x, y, z] degrees) and `position` ([x, y, z] metres) in the helper's frame, `display_material_path` (the volume's container `.mtl`), `card_material_path` (the `.mtl` the canvas is drawn with), `card_material_sidecar` (the exported `.materials.json` of `card_material_path`, with its shader graph, written for `Sphere3D` volumes only because no mesh names that material, so a consumer builds the card with it and the canvas as its render target like any screen; `null` otherwise, and absent in exports before WOR-2220) and `powered_view` (the state the radar enters when it powers up; the item's `default_view` is `Off` until then). Additive; not part of the render identity. `null` for items without that component. |

The `generated_*` fields are filled only when the render succeeds; a failed
render logs a warning and leaves them `null`.

### Generated PNG layout

Generated PNGs are stored at (`generated_ui_binding_path`):

```
Data/UI/Generated/{ui_type}/{manufacturer}/{ship}/{asset}.png
```

- `ui_type` is `vehicle` when the root geometry path contains `/vehicles/`,
  otherwise `ship`.
- `manufacturer` is the root entity's manufacturer code (lowercase, e.g.
  `drak`), or `unknown`.
- `ship` is the cleaned root entity label with a leading manufacturer token
  removed (`DRAK_Clipper` → `Clipper`).
- `asset` is the first non-empty of `content_canvas_record_name`,
  `canvas_record_name`, `helper_name`, `default_view`, the widget URL postfix,
  `source_entity_name`, and `binding_kind`, lowercased with characters outside
  `[a-z0-9_-]` replaced by `_`. Transit screens append their floor
  (`transit_location_loc_key` without `@`) so per-floor renders don't collide.
  An MFD with `mfd_background_enabled: false` appends `_no_background` before
  that (WOR-2158), then `_holographic` when `mfd_holographic: true` (WOR-2169).

Example: `Data/UI/Generated/ship/drak/Clipper/mesh_end_screen_plane.png`.

Pixel values (WOR-2147): straight (unassociated) alpha, sRGB. The alpha is
the UI's own coverage, as in the engine's render target, which is cleared to
transparent: 0 where no UI element is drawn, the drawn elements' alpha
elsewhere. Both engine consumers multiply the UI colour by it (UIPlane
`fOpacity = fObjectOpacity * fTextureAlpha`; DisplayScreen through glassLib
`emissiveBack *= emissiveTex.a`), so a holographic UIPlane shows the scene
through the empty canvas. Where alpha is 0 the RGB is 0 too (0,0,0,0), what
the cleared render target holds (WOR-2173): UIPlane `%EMISSIVE_DROP_SHADOW`
reads the RGB regardless of alpha, so any colour left there would glow as a
slab. Where alpha is above 0 the RGB is the canvas composited over the style
`Background` colour (slot 9), straight alpha. A consumer that ignores alpha
therefore sees black, not the background, on empty pixels. Before WOR-2147
every pixel had alpha 255.
Open point: low-coverage pixels (alpha 1-15) still carry the background blend
in their RGB; see WOR-2170.

Paths are names, not content hashes. Each distinct render identity
(`UiRenderKey`: canvas GUIDs, kind, helper, dashboard view/slot, loc keys,
MFD background gate, host SWF, screen aspect) is rendered once and reused across placements. When
two bindings map to the same path, the first file written wins.

Every export that produced generated UI files also writes
`Packages/<package>/.export_stamp.json` (see *Deterministic generated-UI
provenance* below), which the starbreaker-ui visual guard uses to reject stale
PNGs.

### Render pipeline

`crates/starbreaker-3d/src/ui_pipeline.rs` (`render_ui_binding_png`) bridges
the exporter to `starbreaker_ui::pipeline`:

1. **Inputs** — a `UiBindingView` built from the binding, DataCore fetchers
   for canvases and styles (`ui_pipeline/canvas_fetcher.rs`,
   `style_fetcher.rs`), P4K fetchers for SWFs, atlas assets and holograms, and
   per-export shared data (the localization map, plus a default-value registry
   built once per export from it and the ship-derived values in
   `ship_values.rs`).
2. **Target size** — `mfd` renders at 1600×900, `radar` at 1024×1024, and
   other kinds at the canvas's authored size (2048×1024 if none).
3. **Compile** — `compile_ir_for_binding_with` picks the canvas, resolves the
   BuildingBlocks widget tree (`CanvasWidgetTreeResolver`), and builds the
   canonical UI IR document (`ui_ir`): layout rects, resolved text and
   colours, asset references, and the selected style and SWF sources.
4. **Style** — `load_style_for_ir` resolves the manufacturer
   `BuildingBlocks_Style` record from DataCore (`ManufacturerStyleFetcher`);
   if none matches it falls back to the Drake amber defaults with a warning.
5. **Render** — `render_ui_ir_document` (`ir_compose`) rasterises the IR with
   `tiny-skia`; screens whose IR selects a SWF host render through
   `render_ui_ir_with_swf_overlay` (`hybrid_compose.rs`), which composites the
   SWF's static stage where a Flash host node has no BuildingBlocks content.
6. **Encode** — the image is PNG-encoded and written at the path above.

No CRT/tint post-process is applied to exported PNGs, and no AVM1/ActionScript
is executed at any stage; SWFs are read for static atoms only.

### Consumer

For each scene instance or interior
placement with a `ui_bindings` array, the writer of `scene.blend` picks the binding whose `helper_name`
matches one of the object's source node names (falling back to the first
binding with an image). When `generated_image_path` is non-null, the exporter
puts the PNG as the screen emission texture into the object's finished UI
material, and marks the object when `default_state_is_off` is set.

Bindings with a null `generated_image_path` are imported without a texture;
the mesh retains its base material colour (typically near-black for a dark
powered-off screen).

## Metadata-only animation catalogue

`entity_clip_catalogue(db, p4k, record, loadout_tree)` returns the serializable
`animation::catalogue::Catalogue` for the default entity export. It discovers
root, landing-gear and resolved loadout rigs without loading mesh/texture payloads.
It shares the exporter name matcher, merge helper and interior key/label helpers;
DBA/CAF inspection decodes first/final values only, retaining the motion score
used by matching. Time tables are read for the exported final-key frame count.

The catalogue's clip `id` joins `root_entity.animations[].name`. Named clips
shared by several rigs retain the first owner in export order; merged channel
counts and endpoint boomerang flags cover all contributing rigs. Optional
Mannequin fragment annotations use the same DataCore controller source. The
catalogue does not change the animation sidecar or scene index format. As above,
per-entity interior namespaces apply to rootless socpak packages, not ship
packages with a root rig (including Cutlass).

Catalogue review follow-up: the exporter and catalogue now consume the same
ordered rig-source list (including DataCore geometry fallback and exact gear
owner filenames) and clip merger. Rig-local failures warn and skip that source.
Chrparams event names containing `*` or `?` are mapping rules and are no longer
emitted as literal animation names; concrete DBA metadata entries remain in the
union. This can replace an old wildcard index record with a concrete source name.
The catalogue's additive `contributors: Vec<String>` lists contributing owners
and resolved rig node names. Existing `id`/`owner_entity` semantics remain intact;
this does not yet make merged ship door clips independently addressable.

### Blender entity-light consumption

The writer of `scene.blend` consumes `root_entity.lights`, every `children[].lights`, and
`interiors[].lights`. Older scenes with absent entity arrays default to empty
lists. Resolved entity lights attach to the exact helper in their own instance
using `parent_local_position`/`parent_local_rotation`; if the helper is missing,
they use the exported entity-local frame under that instance anchor. Interior
lights retain their container-local frame. The entity-local `direction_sc` is
not reused after switching to a helper-local rotation. Source IDs occur once
across the three locations, preventing duplicate light creation.

## Deterministic generated-UI provenance

When an export contains generated UI files, it writes
`Packages/<package>/.export_stamp.json` (schema version 2) in its own package:
ships exported to one root share `Data/`, so a stamp there would describe only
the last export. Exports written before this kept it at
`Data/UI/Generated/.export_stamp.json`; the visual guard still reads that as a
fallback. The stamp records `archive_build_id` from the adjacent install
`build_manifest.id` (`Data.BuildId`), or a SHA-256 of sorted archive-directory
entries when the manifest is absent; `exporter` (crate name/version and a
compile-time source SHA-256); `entity`; every serialized export `options` field;
and `generated_files` mapping generated paths to SHA-256 payload digests. Set-valued
options are sorted before serialization. Malformed build manifests are errors.

The source digest includes the workspace manifest and lockfile and the source
and build inputs (`Cargo.toml`, `build.rs`, `src/`, `build_support/`) of
`starbreaker-3d` and the workspace crates it depends on, transitively (normal
and build dependencies), with workspace-relative names. Other crates, and every
crate's tests and fixtures, are not exporter inputs: changing them changes
neither the digest nor triggers a rebuild of the exporter. It contains no checkout path, hostname,
Git working-directory state, wall clock or executable timestamp. Identical inputs
produce identical stamp bytes across independent exports and executable consumers.

The Blender `PackageBundle` reader loads scene/palette/livery/paint manifests and
does not consume this auxiliary file; *Entity export again* does. UI visual regression accepts v2 by checking
exporter source identity and compared PNG content hashes; it retains the legacy
timestamp guard for v1 exports. No timestamp exceptions are needed in package
byte comparisons. This provenance file is not a signature for untrusted input.

## Entity export again

`starbreaker entity export-again <export root> <scene> [--p4k <path>]` makes the package of an entity (a ship) again,
over the old one, with the entity and every option of its export stamp. `<scene>` is the package's
`Packages/<package>/scene.json`, relative to the root. Three options do not come from the stamp: `shader_graphs` is
always on, `stream_output_root` is the root of the call, and no file of the old export is reused. A loadout alias file
(`--loadout-aliases`) is not in the stamp, so its entries are lost.

It refuses a package with no stamp of version 2, a stamp of a UI-only export (it does not say all that the full export
had), one that is not of a `blend` package, one with an option that the program does not know, and a package whose
folder was renamed. A failed or stopped call leaves the old package as it was. A package that this very program made
from this archive (`exporter.source_sha256` and `archive_build_id` of the stamp) is not made again: `files.written` is
empty. The stage is on stderr, one line for each: `43 % Writing manifests`.

It prints one JSON object on stdout and exits with 0 or 1:

| Field | Meaning |
| --- | --- |
| `schema`, `version` | `starbreaker.entity_export_again`, `1` |
| `ok` | The package on disk is one of this program |
| `export_root`, `scene` | As in the call |
| `files.written` | The paths that were written, relative to the root |
| `errors` | `[{code, message}]`, empty when `ok` |

## Planet packages

`starbreaker planet export <body> <output> [--p4k <Data.p4k>]` writes the package of one body, a
planet, a moon or a gas giant: the sphere, its surface as seen from space, its air, its clouds, the light of its star and the sky
of its system (WOR-4650, WOR-4664, WOR-4665, WOR-4666, WOR-4738).
`<body>` is the id in the first column of `starbreaker planet list`, for example `stanton2b`. `scene.blend` opens
and renders in Blender with no add-on. The add-on does not load these packages.

It is not a model of the ground: there is no relief, and no city light yet. A sea of ice or water is there, and the clouds as one flat layer.
With `--at` and `--width` the command writes another package, with the real ground of one area, see [Area of the ground](#area-of-the-ground).

### Files

| Path | Content |
| --- | --- |
| `Packages/<body>/scene.blend` | The scene. It refers to its images with paths relative to itself, so the export root can move. |
| `Packages/<body>/scene.json` | The numbers behind the scene, in metres. |
| `Packages/<body>/palettes.json`, `liveries.json` | The usual envelopes, with empty lists. |
| `Data/<climate map>.exr` | Rock bodies. The climate map, 32-bit float, linear. Red and green are its two values. |
| `Data/<container>.near_colors_mip0.exr`, `…mip1.exr` | Rock bodies. Mips 0 and 1 of the far colour table, 32-bit float, already linear. The name is from before WOR-4742, when they had the near table. |
| `Data/<height map>.exr` | Bodies with a sea. The global height map, 32-bit float, linear, 0 to 1 in red. |
| `Data/<container>.sea_snow.png` | Bodies with a frozen sea. How much of the ice is under snow, 8-bit grey, linear, 4096 × 2048, see [Sea](#sea). |
| `Data/<cloud map>.exr` | Gas giants. The global cloud map, 32-bit float, linear. Red and green are its two values. |
| `Data/<tint gradient>.exr` | Gas giants. The tint gradient with all its rows, 32-bit float, linear. |
| `Data/<container>.air_rayleigh.exr`, `…air_mie.exr` | The light of the air to the viewer, 32-bit float, linear, see [Air](#air). |
| `Data/<container>.air_light.exr` | What the air lets through, and the light on the ground, 32-bit float, linear. |
| `Data/<container>.air_inside.exr` | The package of an area, and that of a body with clouds. The light at each height of the air, for a camera inside it, for the sun on all that stands in the air and for the clouds as a volume, 32-bit float, linear, see [Air](#air). |
| `Data/<container>.air_sky.exr` | The package of an area only. The light of the sky on flat ground at each height of the air, 32-bit float, linear, see [Air](#air). |
| `Data/<fog map>.exr` | The package of an area on a body with low fog. The global map of that fog, 32-bit float, linear, see [Air](#air), "The low fog". Red and green are its two values. |
| `Data/<container>.clouds.exr` | Bodies with clouds. The layer of the clouds, 16-bit float, linear, with the size of the property map as the game reads it, see [Clouds](#clouds). |
| `Data/<container>.cloud_tint.exr` | Bodies whose clouds have a tint gradient. The colour of the clouds, 16-bit float, linear, same size. |
| `Data/<container>.cloud_air_rayleigh.exr`, `…cloud_air_mie.exr`, `…cloud_air_light.exr` | Bodies with clouds. The air over the clouds, 32-bit float, linear. |
| `Data/<container>.cloud_property.png`, `…cloud_still.png`, `…cloud_types.png` | Bodies with clouds (`cloud_still.png`: only those with a stencil or a type offset map). The maps of the clouds as a volume, 8-bit, linear, see [Clouds as a volume](#clouds-as-a-volume). |
| `Data/<noise>.slices.png` | Bodies with clouds. The shape noise and the erosion noise, 8-bit, linear, beside their path in the game data. Bodies with the same noise share the file. |
| `Data/<sky container>.world.exr` | The sky, see [Skybox world](#skybox-world). |
| `Data/<colour chart>.chart.exr` | The colour chart of the game at the camera, 1024 × 32, 32-bit float, linear, see [Display](#display). |

The package folder has no `_LOD` or `_TEX` suffix: there is one level of detail. The paths follow the
[Path Rules](#path-rules).

The colour tables are sRGB with 8 bits in the game, and the game makes them linear before it filters
them. Cycles filters an 8-bit sRGB image first and makes it linear after that, which gives other colours
between two entries. For that reason the exporter writes linear float images.

### `scene.json`

The frame is that of each package, `version` 2, with `assembly_kind: "planet"`. `children` and `interiors`
are empty, the paths in `root_entity` are `null`, and `world` is always there. The record `planet` has the
rest. All lengths are in metres.

| Field | Meaning |
| --- | --- |
| `id`, `system`, `container` | Name of the body, name of its star system, path of its container. |
| `tech` | Version of the planet data in the container, `"V4"` or `"V5"`. |
| `radius` | Radius of the sphere. |
| `blender_meters_per_unit` | Metres in one unit of `scene.blend` (1000). |
| `position`, `rotation` | Centre of the body and its rotation (quaternion `w, x, y, z`) in the axes of the star system. |
| `axes` | Unit vectors in the body's own axes: `north`, `map_center` (centre of the climate map) and `map_right` (three quarters of the way to its right edge). |
| `surface.material`, `surface.shader` | The terrain material and its shader. |
| `surface.specular`, `surface.smoothness` | Reflectance of that material (linear), and the smoothness of the far view, always 0. |
| `surface.climate_map` | Rock bodies only. `source`, the game file, and `image`, the exported one. |
| `surface.near_colors` | Rock bodies only. The two images of the **far** colour table, mip 0 first. |
| `surface.cloud_map`, `surface.tint_gradient` | Gas giants only, in place of the two above. Each has `source` and `image`. |
| `surface.sea` | Bodies with a sea only, see [Sea](#sea). |
| `surface.sea.material`, `surface.sea.level` | The ocean material. The sea is where the height map is under `level`. |
| `surface.sea.height_map` | `source`, the game file, `image`, the exported one, and `scale`, the metres between the values 0 and 1. |
| `surface.sea.water` | A sea of water only. `shore_albedo` is the colour of the water where its depth is 0, `albedo` that of deep water, both linear. `full_depth` is the depth from which on it has the colour `albedo`. |
| `surface.sea.snow_share` | A frozen sea only. `source`, the mask that the rule starts from, and `image`, the exported one. |
| `surface.sea.ice`, `surface.sea.snow` | A frozen sea only. `albedo`, `specular` (reflectance) and `smoothness` of the two, linear. `ice.albedo_under_snow` is the albedo that the ice goes to where some snow lies on it. |
| `air.ground_radius` | The radius that the heights of the air and of the clouds start from: `radius` + `OceanRadius` of the game data, also for a body with no sea. The ground that you see can be over it. |
| `air.top_radius` | Radius of the top of the air. |
| `air.mie_g` | How far the Mie part scatters forward (`G` of the game data). |
| `air.rayleigh`, `air.mie`, `air.light` | The three images of the air, see [Air](#air). |
| `air.sun_color` | The colour of the sunlight in the air, red, green and blue: 1, 1, 1 on a body with `Radiometry.UseSolarIrradiance` off. The images have it, the lamp does not, see [Air](#air). |
| `air.inside` | The package of an area, and that of a body with clouds: the image with the light inside the air, see [Air](#air). |
| `air.sky` | The package of an area only: the light of the sky at each height, see [Air](#air). |
| `air.sun_glow` | The package of an area only: the glow around the sun, see [Air](#air), "The glow around the sun". `intensity` and `g` are of the game data, `height_scale` is in metres. |
| `air.ground_fog` | The package of an area on a body with low fog only, see [Air](#air), "The low fog". `source` and `image` are its map, `lowest_top` and `highest_top` the heights of its top in metres over `air.ground_radius` where red is 0 and 1. `dims_sun`: the fog takes light from the sun, which is so on a body with clouds. `dims_sky`: the fog changes the light of the sky on all that is under it, which is so where `atmoParams.ExtendedLightPass` is on. |
| `clouds` | Bodies with clouds only, see [Clouds](#clouds). |
| `clouds.sources` | The game files that the clouds come from. `null` for a map that the body does not have or that the game does not use for it. |
| `clouds.changes_in_game` | The game changes the clouds while it runs. The package has them at the cloud time 0, and `drift` is 0. |
| `clouds.wind` | How the wind moves the clouds, see [Clouds](#clouds), "Cloud time". `null` for clouds that do not move. |
| `clouds.wind.speed` | `WindSpeed` of the game data, in kilometres per hour. The clouds move with a sixth of it. |
| `clouds.wind.turns_per_second` | What each second adds to the shift of the property map, as a part of a turn. Under 0 for a `speed` over 0. |
| `clouds.wind.noise_ratio` | `ShapeNoiseWindSpeedRatio`: the shape noise turns by this part of the turn of the property map. |
| `clouds.layer`, `clouds.tint` | The two images. `tint` is `null` for a body with no tint gradient. |
| `clouds.bottom_height`, `clouds.top_height` | The heights of the layer over `air.ground_radius`, from the game data. |
| `clouds.radius`, `clouds.light_radius` | The distance from the centre at which the flat layer is, and the one that most of its light comes from. |
| `clouds.cover` | The part of the body that the clouds hide, seen from straight above. |
| `clouds.scatter`, `clouds.extinction` | For each kilometre of the game, red, green and blue. |
| `clouds.octaves` | `game_data`, the number in the data, `drawn`, the number that the package uses, and `attenuation`, the factor on the depth to the sun from one octave to the next. |
| `clouds.forward_through` | The part of the forward light that the cloud around a point lets through, red, green and blue. |
| `clouds.light_tint` | The tint of the light of the clouds: `InscatterTint` of the air. |
| `clouds.air` | The three images of the air over the clouds. |
| `clouds.volume` | The images and values to draw the clouds as a volume, see [Clouds as a volume](#clouds-as-a-volume). The materials of `<body> Clouds First` and `Clouds Rest` in `scene.blend` have the same. |
| `sun.entity`, `sun.container` | The star and the container that has it, as in the [System skybox index](#system-skybox-index-dataskyboxesjson). |
| `sun.direction`, `sun.distance` | From the centre of the body to the centre of the star, in the axes of the star system. |
| `sun.angular_diameter` | Of the star as seen from the body, in radians. |
| `sun.color`, `sun.brightness` | Linear colour, and the factor on it at this distance. |
| `sun.curve_covers_distance` | `false` when the body is outside the brightness curve of the star; see below. |
| `sun.altitude_factor` | The factor of the body on `brightness` at the height of the camera; 1 on most bodies, see [Sun, world and camera](#sun-world-and-camera). |
| `sun.lamp_strength` | Strength of the Blender sun lamp: π × `brightness` × `altitude_factor`. |
| `sun.disc` | Only in the package of an area: the `object` that shows the sun, its `light` as linear RGB without the image, and the `image` or `null`, as `surface.light` and `surface.image` of a [star package](#star-packages). |
| `display` | How the scene is shown, see [Display](#display). |
| `display.default` | The display that the file opens with: `"game"`. |
| `display.chart` | `source`, the game file, and `image`, the exported one. `entity`, `container`, `priority` and `radius` say where the chart comes from; `entity` is `null` for the chart of the engine. |
| `display.light_on_ground` | Luminance of the light at the place for the camera and the sun of the package, in the unit of the game: one half of the light meter. |
| `area` | The package of an area only, see [Area of the ground](#area-of-the-ground). |
| `camera` | `position`, `target` and `up` from the centre of the body in the axes of the star system; `lens_mm`, `sensor_width_mm`, `resolution` in pixels, `clip_start`, `clip_end`. |

### Units and axes

- `scene.blend` is in kilometres: one unit is 1000 m, and the scene's unit scale says so. In metres the
  numbers would be too large for the single precision of Blender.
- The centre of the body is the origin. The axes of the scene are those of the star system, so the sky needs
  no rotation. The body object has the rotation that the system file gives it. A moon is placed in the
  container of its planet; its place and rotation are the product of both.
- To put a ship in the scene, scale it by 0.001 and keep the **ship** near the origin: move the body and the camera, not the ship.
  At 3000 units from the origin single precision breaks the ship into pieces (WOR-4651, M50). Its own lamps need their power
  × 10⁻⁶ and their radius × 10⁻³: Blender does not scale these with the object.
- In its own axes the body has its north at +Z. A direction `n` from its centre reads the climate map at
  `u = 0.5 + atan2(-n.y, -n.x) / 2π` and `v = 0.5 - asin(n.z) / π`, with `v` from the top row. The left and
  right edges of the map meet at +X.

### Surface

The rule is that of the game's far view (shader `PlanetTerrain`), the same for tech 4 and 5:

1. Read the climate map at (`u`, `v`), with linear filtering. The map repeats at its edges.
2. Its red value is the column and its green value the row of the far colour table, see below.
3. Read mip 0 and mip 1 of the table there, each with linear filtering, clamped at the edges. The mean of
   the two, in linear colour, is the albedo.
4. The reflectance is `surface.specular`, the smoothness 0.

The far colour table is not in the planet data: the game makes it, and so does the exporter (WOR-4742). It starts as
the near table (`nearColorGlossLUT`). `objectPresetLUT` gives each entry an object preset, an `.opr` file. Where the
`color` of that file has an alpha over 0, the entry is that colour: from far away the plants and rocks hide the ground.
Each next mip is the mean of 4 texels, taken of the sRGB bytes. The game drops the fraction each time it makes a byte.
All mips of microTech and Daymar are equal to the tables in GPU frames. Six bodies have such presets: `ellis3`, `pyro5c`,
`pyro6`, `stanton1`, `stanton3b` and `stanton4`. The others keep the near table.

A gas giant (`stanton2`, `pyro5`) has another rule in the same shader. In place of the steps 1 to 3:

1. Read the cloud map at (`u`, `v`), with linear filtering. The map repeats at its edges.
2. Its green value is the place on the tint gradient, from left to right.
3. Read the first row of the gradient there, with linear filtering, clamped at the ends. That is the albedo.

The gradient of both bodies is stored linear, not sRGB, and the game reads it that way (checked in a GPU frame).

A body with a sea has the sea on this ground, see [Sea](#sea).

The mesh is a sphere of 256 × 128 faces with smooth normals. The nodes work out `u` and `v` from the place on
the sphere and not from a UV map, so there is no seam and no error at the poles. The flat faces move a
shaded point by less than 0.0002 of the radius along the view.

### Sea

Four bodies have a frozen sea: `stanton2c`, `stanton4`, `stanton4c` and `pyro6`. Nine have a sea of water: `stanton1`, `stanton4b`, `pyro2`,
`pyro3`, `pyro4`, `pyro5d`, `pyro5e`, `nyx1` and `ellis3` (which has no package, see [Refused bodies](#refused-bodies)). The game data say
which it is, and the game draws the two with different shaders.

**Where it is.** The game (shader `PlanetTerrain`, `QueryTerrainHeight`) puts the ground at (height map − negative offset) × height scale
over the radius, and the sea at the radius plus its own offset. So the sea is where the height map is under

`level` = negative offset + sea offset / height scale

which is 0.25 on microTech. The game reads the height at texel `u` × width with no shift of half a texel. An image
in Blender has that shift, so the nodes move the address by half a texel.

**Ice.** The rule is that of the shader `FrozenOcean` from far. The dark parts are bare ice, not open water. The light parts are snow on the ice.

1. *m* is the snow mask at (`u`, `v`), *noise* a noise of random values with `SnowMaskNoiseIteration` octaves, and *small* the mean of the image in `TexSlot12`.
2. The share of snow *S* is a smooth step of *m* × (*noise* + 0.05 × *small* + *m*), from `SnowMaskThreshold` − `SnowMaskFalloff` to `SnowMaskThreshold` + `SnowMaskFalloff`.
   The exporter works this out and writes it as `snow_share`.
3. The ice is `ice.albedo` × (1 − *S*) + `ice.albedo_under_snow` × *S*. The albedo of the sea is ice × (1 − *S*) + `snow.albedo` × *S*.
4. Reflectance and smoothness go from the ice to the snow with *S*.

All colours and numbers come from the ocean material and its images. The cracks, the small waves and the gloss map are gone in the shader
at more than a kilometre, so the package has none.

From orbit the game does not stream the mask in: it has only the levels of the `.dds` file and of its first numbered part. In a GPU frame of
microTech the mask of 2048 × 2048 is bound with 32 × 32. The exporter reads that level. With the full mask about half of the sea would be dark.

**Water.** The rule is that of the shader `PlanetOcean` from far, where the water is flat. Only the sun lights it. Its light depends on the line of sight:

1. The depth is (`level` − height) × `height_map.scale`. The colour goes in a straight line from `shore_albedo` at the depth 0 to `albedo` at `full_depth`.
2. *c* is the cosine between the line of sight and the way to the sun. The phase is 0.64 / (4π × (1 − 0.6 *c*)²): the water is
   16 times brighter against the sun than with the sun behind the viewer. This is the formula of the shader source; the frame proves it only with
   the sun behind the camera, see [Known differences from the game](#known-differences-from-the-game).
3. *F* = 0.027 + 0.973 × (1 − cosine between up and the way to the viewer)⁵.
4. The light from the water is sun × cosine of the sun × colour × phase / 0.3 × (1 − *F*).
5. The glint of the sun on the water is a GGX lobe with the smoothness 0.84 and the reflectance 0.027, times *F*. The lobe has its own Fresnel, that of the
   half vector, so the Fresnel counts two times, as in the game.

The sun is the light after its way through the air, as on the ground, and the air comes on top. The light of the sky does not light the water: the game has none there from orbit.
In the package of an area it does, see [From inside the air](#air).
The numbers are constants of the shader. The two colours and the depth are `WaterShorelineTintColor`, `Diffuse` and `ShorelineDistanceFalloff` of the ocean material.

The material has a diffuse and a glossy node for this next to the ground. Three empties, `<body> Sun X`, `Sun Y` and `Sun Z`, turn with the lamp as the shell of
the air does: the material finds the way to the sun with them. Turn the lamp, and the water follows. Keep them with the body when you copy it to another scene.

### Air

The air is a formula of the line of sight and the place of the sun, not a volume. The exporter works out the light
and writes it to three small images; the materials only read them. So there is no noise, and the air is also right in
EEVEE.

- The object `<body> Air` is a sphere with the radius `air.top_radius`. It is a child of the body, so it moves and
  scales with it. A Copy Rotation constraint turns its +Z to the sun lamp: turn the lamp, and the air follows.
- Its material adds the light of the air to the picture behind it, and takes away what the air does not let through.
  It gives no shadow, but in the package of an area it dims the sun ([From inside the air](#air)). In the package of a whole body it shows only its outer side, to every kind of ray (WOR-4802): the ground and the sea get no light from
  it, and what a ship in orbit reflects has the air in it.
- The material of the body has the colour of the sun after its way through the air, and gives back the light of the
  sky as emission. In the package of an area that is so in EEVEE only.

**The rule** is that of the game's `PlanetAtmospherics` shaders. `atmoParams` of the container has the heights and
coefficients. The game makes each body a planet of 6360 km: the heights start at `air.ground_radius` and are scaled
with it, the coefficients per kilometre are not. So the air of a body stays the same when all its lengths change by one
factor. The ground that you see stays at `radius`, and has the sun and the sky of its height in the air.
Light that is scattered one time is summed along each line of sight. All further scatters are one number for each
height and height of the sun, equal from all sides. `crates/starbreaker-3d/src/planet/air.rs` has all steps.

On a body with `Radiometry.UseSolarIrradiance` (`pyro1`, `pyro4`, `pyro5`, `pyro5d`, `pyro5e`, `pyro5f`, `stanton2`, `stanton3`) the sunlight in the air has the colour
`air.sun_color`: 0.98267, 1.23360, 1.27465. It counts for the light that is scattered one time and many times, for the sun on the ground and for the sun on the clouds, not for the
light of the night. The three numbers are the spectrum of the sun at 680, 550 and 440 nm (1.474, 1.8504, 1.91198) divided by 1.5. That spectrum is a table in the program of the game, the one of
the public code of Bruneton; the numbers are not in `Data.p4k`. They were seen in one GPU frame only, that of `stanton2` (WOR-4878). Those of `stanton1` and `stanton4`, with the switch off,
have 1, 1, 1. That the other seven bodies have the same colour as `stanton2` is not seen in a frame.

With `UnifiedRaymarching.UseNewMultiscatterLut` on, that number is `first / (1 - part)`: the light after one scatter and from the ground, and the part of an even light
that the air scatters to that point. **With the switch off** (`ellis3`, `pyro5`, `pyro5a` to `pyro5d`, `pyro5f`, `pyro6`, `stanton2`, and all moons of Stanton but `stanton1b`) the game
adds the light order by order and stops after 4 orders. The ground gives light back in each order, so this counts most where `AvgGroundReflectance` is over 1 (8 on `stanton2` and `pyro5`).
The ground that is seen directly is not in that number, only its light after a scatter in the air. The light of the sky on the ground is then the sum of the same orders, not made from that number.
On `stanton2` the numbers of the package are 1.007, 1.008 and 1.009 of the table in a GPU frame (red, green and blue, mean of the day side), and the light of the sky 1.01, 1.03 and 1.04.
With `first / (1 - part)` they were 0.90, 0.73, 0.91 and 0.88, 0.73, 0.82. That the game adds 4 orders is seen on that body only: it is not in the data, and 3 or 5 orders are more than 30 % off there.
`crates/starbreaker-3d/src/planet/air/orders.rs` has the steps.

On a body with clouds and `UseNewMultiscatterLut` (`nyx1`, `pyro1` to `pyro4`, `stanton1`, `stanton1b`, `stanton3`, `stanton4`) that number has a mean
cloud layer in it, the same all around the body (`AtmosphereLuts` of `volCloudParams`). It has less light under the clouds, most of all less blue, and more light
over them. The air in front of the viewer and the clouds use it. The light of the sky on the ground does not, as in the game.
`crates/starbreaker-3d/src/planet/air/clouded.rs` has the steps. The extinction of that layer is `Beta` × `BetaScale` / `Albedo`. A GPU frame of `stanton4` agrees with it;
for the other two layouts of the data (`BetaEx`, and `BetaExScale` in place of `Albedo`) the formula is not seen in a frame.

**The images.** `rayleigh` and `mie` are 512 × 128: 64 heights of the sun, one time for each of 8 angles between the
line of sight and the sun around the up direction. From the bottom, 64 rows are lines of sight that hit the ground and
64 rows are those that pass it. The light of the air is `rayleigh` × the Rayleigh phase + `mie` × the phase of
Cornette and Shanks, times colour and strength of the lamp. `light` is 128 × 48, three bands of 16 equal lines, from the top: what the air lets
through for each line of sight, the sun on the ground (with `air.sun_color` and the soft edge of the day, see below) and the light of the sky on the ground for each height of the
sun. `AirLayout` in `crates/starbreaker-nodes/src/planet_air.rs` has the exact place of each texel.

**From inside the air** (the package of an area, WOR-4767). A camera inside can see a point at any distance, so there is no finished
sum to read. The nodes do the same sum themselves, in 12 steps from the camera to the point, with no noise. The group `SB Air In Front`
gives the light of that air and what it lets through. The inner side of `<body> Air` shows the sky with it. The materials of `<body>` and `<body> Area` show the haze
with it: they add the light, and take away what the air does not let through. A camera outside the air sees what the package of a whole body
shows. Only what the camera sees directly has this air: a reflection of the sky is the even light of the next paragraph.

**The shadow of the clouds in that air** (WOR-5026). On a body with clouds the sky, the ground and the clouds have the air of the group `SB Air In Front With Shadow` or
`SB Air On Way With Shadow` in Cycles. At a point of the air, *d* is the cloud depth from there to the sun, at most 11.5: the largest of the three numbers of `clouds.extinction` × the density of
[Clouds as a volume](#clouds-as-a-volume) × the way. *T* = exp(−*d*), and *m* is the sine of the height of the sun, 0 to 1. Then, as in the game:

1. The sunlight that the air scatters one time, Rayleigh and Mie, is multiplied by *T*. The light of the night is not.
2. The light that is scattered many times gets sun × *m* × clamp(*F* − *T*, 0, 1) / 2π on top, with *F* = (2 + 3*m* + (2 − 3*m*) × exp(−0.75 *d*)) / (4 + 3 *d* *m*).

For each render sample the nodes pick one of the 12 steps at random, by the sunlight that it scatters, and go to the sun from a random place in it in 32 steps, with the noise at the level of 1 km of the game. Its change stands for that of all steps, so this
part has noise. From the middle of the step the clear sky had hard edges where low fog changes the length of a step (WOR-5108). Fewer steps jump over clouds at a low sun, and the air in their shadow is then too bright: 8 steps gave twice the light of the game at 6 degrees (WOR-5077). What the air lets through does not change. A way to the sun in each step has no room in Cycles.
Each step of the air waits for the one before it (`Start After`). **Keep that if you change the nodes**: Cycles has room for 255 numbers in a material. With it an
area of microTech needs at most 113, and its clouds 109. Without it the ground and the clouds need more than 255: Cycles then draws nothing, and only the log says so ("out of SVM stack space").
The shadow follows `cloud_time`, the rotation of `<body> Clouds`, the lamp and the property `clouds_3d`: with 0 there is none. **With the check box of the collection the clouds go, but not their
shadow in the air:** set `clouds_3d` to 0 too. There is no shadow in EEVEE, where a camera in the air sees no clouds, for a camera outside the air, and in the air in front of placed objects.

**The low fog** (WOR-5030). 15 bodies have a fog near the ground (`groundFogParams`: `nyx1`, `pyro1`, `pyro3`, `pyro4`, `pyro5a`, `pyro5b`, `pyro5d`, `pyro5e`, `pyro5f`, `pyro6`, `stanton1`, `stanton1b`,
`stanton2b`, `stanton3`, `stanton4`). In the package of an area it is in the air of each step above, in the group `SB Ground Fog`. A map of the whole body (`air.ground_fog`) says how high its top is (red) and how much of it there is (green).
It has a Rayleigh and a Mie part. With *h* the depth under the top, *L* the `GradientLength` and *n* = `GradientScale` × *L* (at most 10), the density of a part is green × (2^(*n* × clamp(*h* / *L*, 0, 1)) − 1) / (2^*n* − 1). Heights are
real kilometres, and the coefficients are per kilometre of the planet of 6360 km, as for the air. As in the game:

1. The fog scatters and absorbs light as the air does: its Rayleigh part with the same phase, and its Mie part with its own `G`. It does not scatter the light of the night.
2. The light that is scattered many times gets weaker under the fog: × exp(−√(3*a*(*a* + *s*))) / (1 + 0.75 *s*). *a* is what the fog straight over the point absorbs, and *s* what it scatters, × (1 − `G`) for the Mie part.
3. On a body with clouds the fog is in the shadow of the clouds: the depth of the fog to the sun is added to *d* of the paragraph before this one. That depth is the fog straight over the point divided by the sine of the height of
   the sun, which counts as at least 0.05. So the sunlight on the ground and on all that stands there is dimmed too. On a body with no clouds (`pyro5a` to `pyro6` and `stanton2b` in the list) the fog takes nothing from the sun.
4. On `nyx1` the sun takes a part of the fog away by day: `Dissipation.Scale` × 2^−(2^(−`Slope` × (*e* + `Bias`))) less green. *e* is the cosine between up and the sun after a turn of `PhaseShift` × 360° around the axis of the body.

5. Where `atmoParams.ExtendedLightPass` is on (only `nyx1`), the fog changes the light of the sky on all that is under it (WOR-5092). For each colour, *s* is what the fog straight over the place scatters, *d* the same with × (1 − `G`) for the Mie part, and *a*
   what it absorbs. With *K* = √(3*a*(*a* + *d*)) and *x* = exp(−*K*) the sky gets through by *t* = 2*x* / (1 + *x*² + (0.75 *d* + 1.75 *a*) × (1 − *x*²) / *K*). On a body with clouds the sun that the fog scatters down comes on top:
   sun × *m* × clamp((*T* − *b*) × *t* × (1 + 0.75 *d*), 0, 1) × `InscatterTint`, with the sun over the fog, *m* the sine of its height (0 to 1), *b* = exp(−*s* / max(*m*, 0.05)) and *T* = (2 + 3*m* + (2 − 3*m*) × *b*) / (4 + 3 *d*).
   It is in the light of the sky wherever the package reads `air.sky`: with `clouds_3d` 0, in EEVEE, on water and in what a surface reflects. With the clouds on, the ray for the light from all around goes through the fog itself.

**The steps in the fog** (WOR-5092). On a body with low fog each of the 12 steps also has a most length. Step *j* (from 0) ends where the air and the fog in it have an optical depth of 0.15 × 1.4^*j*, and the last one goes to
the end of the way. Without that a step in thick fog is many optical depths long, and the light comes from its start and not from its middle, where the nodes look. At the start of the step *e* is the extinction there and *g* how much it
grows for each length of the way, and the most length is 2*c* / (*e* + √(*e*² + 2*gc*)) for the depth *c*, all in green. A step that starts over the fog goes at least to its top, and no step is longer than *c* by the air alone.
A step that leaves the fog ends at the top over its start, but it keeps at least a fifth of its length without a limit (1/(12 − *j*) where that is more), and the last one all of it: the top in the map can get higher along the way, and without that part all steps end
in the first kilometres. Where the limit is not reached, the steps are those of a body with no fog, whose nodes did not change. Here each step starts where the one before it ends (`Start After`), so **the chain must stay, with and without clouds**.

The fog follows the sun lamp, as the air does. A camera outside the air sees none of it. The materials of placed objects have it with the turn of the body that the package has: if you turn `<body>`, their fog does not follow.
If you turn `<body> Clouds`, the fog in the sky, in front of the ground and in front of the clouds turns with it, because that air has the axes of the clouds. The sun on the ground keeps the fog of the body.

**The glow around the sun** (WOR-5078). In the package of an area the sky has the glow that the air pass of the game adds to each pixel with nothing but sky in it: `SunDisc` of `atmoParams`,
`air.sun_glow` in the record. It is min(lamp × *through* × `intensity` × exp(−*h* / `height_scale`) × *phase*, 128) × the tint of the air. *phase* is that of Cornette and Shanks with the `g` of the glow,
*through* what the air lets through on that line, and *h* the height of the camera over `air.ground_radius`. That is the rule in the GPU frames of `stanton4` (0.9 to 32 km), `stanton2b` and `nyx1`.
At a height of some `height_scale` nothing is left of it, so the package of a whole body has none.

- The inner side of `<body> Air` has it (node `Sky With Glow`), so it follows the lamp and the camera, the clouds dim it and the ground hides it. Only what the camera sees directly has it.
- It ends at the edge of the disc, half of `sun.angular_diameter` from its centre: the star is an object for the game and not sky.

**The light on everything in an area** (WOR-4936). In the package of an area the shell `<body> Air` also lights what is inside the air, in Cycles: the ground,
the rocks, trees and plants, and a ship that you add. The game gives both lights to each pixel. A ray that starts at a surface in the air and meets the inner side of
the shell gets them for the place where it starts, with its height in the air (WOR-4995): a mountain has more sun and a darker sky than the land under it.

- A ray for the light from all around finds, on a body with no clouds, the light of the sky, `air.sky`, equal from all directions. What stands in the way blocks it, such as leaves.
- On a body with clouds, and while `clouds_3d` is 1, that ray finds **the sky as a camera sees it** (WOR-5073): the air of `air.inside` with the shadow of the clouds in it, and the clouds as a volume in front.
  So snow under clouds gets their white light and not the blue of a clear sky. With `clouds_3d` 0 it finds `air.sky`, as on a body with no clouds.
- A ray to the sun lamp loses what the air takes from the sun, the middle band of `air.inside`, and what the soft edge of the day takes, see below. So this shell casts a shadow; that of a whole body does not.
- On a body with clouds, and while `clouds_3d` is 1, that ray also loses **what the volume of the clouds takes on its way to the sun** (WOR-5082), in 32 steps with the noise at the level of 1 km of the game.
  `<body> Clouds`, the flat layer, lets such a ray through. It has no small holes, and let through only 0.66 and 0.77 of the sun of the game on the ground near the camera in two frames of microTech. With `clouds_3d` 0 it still gives the shadow.
- A ray that starts outside the air gets no light on its way out and loses nothing there.

Turn the lamp, and both follow. No other material needs a change: do not add the two to one. The materials of `<body>` and `<body> Area` have a second output for
Cycles without their own sky and their own loss of the sun. In EEVEE no ray meets the shell, so the ground keeps both there, from the same two images, and the objects have neither.
The two lower bands of `air.light` are for the package of a whole body: no material of an area reads them.

**The soft edge of the day** (WOR-5082). For the light on a surface the game takes the sun as a disc that the horizon covers in part (`ComputeSunDiscFraction`), with the angular radius `atmoParams.Shading.SunAngularRadius` of the
body, *R*. That is not the size of the sun that you see: it is 1 on `ellis3`, `pyro3`, `stanton2a`, `stanton3b` and `stanton4`, 0.15 on `stanton1b`, 0.1 on `pyro2` and 0.05 on all others. With the sine *h* of the height of the sun, a place at
*r* radii of `air.ground_radius` and *e* = 1 / *r*, the part of the sun is smoothstep(−*eR*, *eR*, *h* + √(1 − *e*²)). On the ground of microTech that is 0.5 at the horizon, 0.84 at 30 degrees and 1 only straight above.
On a body with 0.05 it is 1 from 3 degrees up. It is in the sun on the ground in `air.light`, in what the shell of an area lets through, in the ground in EEVEE, and in the lit ground of `planet.display.light_on_ground`.
It is not in `air.inside`: the sunlight in the air and on the clouds does not have it. Six GPU frames of microTech and one of Hurston have this factor within 1 %, two of them from space. The one exception is the ground under 2 km from the camera in one frame: 0.60 by this rule and 0.64 in the frame.

To water, and to what a surface reflects, comes the even light of the sky, `air.sky`, also on a body with clouds. That was not compared with the game.

The game does the same with a picture of all directions around the camera (a light probe), which takes the place of its sky light on the ground. It makes that picture from time to time, so
it can be older than the frame. In one frame of microTech the numbers fit a picture from before the shadow of the clouds was there (nobody saw the game make it): from above it was 1.35 (red), 1.23 (green)
and 1.08 (blue) times as bright as in a frame 7.5 minutes later. The package has no such delay.
The table for many times scattered light in `air.inside` has the clouds in the air, and that of `air.sky` has not. So also at a clear place of a body with clouds the light from all around is a little less blue than `air.sky`:
on flat ground 0.060, 0.097, 0.122 and not 0.061, 0.111, 0.179 on microTech.

`air.inside` is 128 × 192, three bands of 64 rows, from the top: the light for the Rayleigh part (the sun and the light of the night), that for the Mie part (the sun)
and the light that is scattered many times. A column is a height of the sun over the horizon and a row a height over `air.ground_radius`. `AirInsideLayout` in
`crates/starbreaker-nodes/src/planet_air_inside.rs` has the exact place of each texel. `air.sky` is 128 × 64, one band with the same columns and rows: the light
of the sky on flat ground, without the clouds in the air. Heights are in the air of the game, whose ground has a radius of 6360 km: on `nyx1` a place at 1741 m
is at 11.07 km there.

Light for a sun of 1 in front of the air, red, green and blue, on `nyx1` at 1741 m, in a GPU frame and in the package:

| | Sun | Sky |
| --- | --- | --- |
| Game | 0.741, 0.557, 0.365 | 0.120, 0.167, 0.322 |
| Package, at the height of the place | 0.743, 0.557, 0.366 | 0.121, 0.168, 0.325 |
| At height 0 | 0.659, 0.455, 0.265 | 0.165, 0.209, 0.359 |

**Limits**

- In the package of a whole body the camera must be outside the air. From the inside the shell shows nothing.
- The strength and colour of the lamp are also numbers in the two materials (`Air Light` and `Sky On Ground`), and in the package of an area in the
  node before `Sky On All` in that of the air. Change them there too when you change the lamp.
- An object between the shell and the ground gets the full air of the line of sight behind it. With the camera inside the air it gets no air at all: its
  own material needs the group `SB Air In Front`. The [objects of an area](#objects-of-an-area) have it, a ship that you add does not.
- EEVEE shows the air as Cycles does, but around a body with thin air the outline can have a line of one pixel that is
  too bright or too dark: it reads a smaller copy of the images there.

### Clouds

Eleven bodies with a package have clouds: `nyx1`, `pyro1` to `pyro5`, `stanton1`, `stanton1b`, `stanton2`, `stanton3` and `stanton4`. The game draws them as a volume
(`PlanetVolumetricClouds` shaders, `volCloudParams` of the container). The package has them as a volume for the camera in Cycles, see [Clouds as a volume](#clouds-as-a-volume),
and as one flat layer for all else, which the rest of this section is about. No pattern is made up: all of it
comes from the maps and the noise of the game.

**Use**

- The object `<body> Clouds` is a sphere around the air and a child of the body. **Its rotation around Z moves the clouds** over the ground. Their light and their shadow follow.
- It is in the collection `<body> Clouds`. **The check box of that collection** takes the clouds out of the view and the render.
- The air of a body with clouds is in the collection `<body> Air`, **which must stay above `<body> Clouds` in the outliner**. EEVEE draws objects with the same centre in that order,
  and with the air last the clouds of a gas giant are gone.
- Three empties, `<body> Clouds Sun X`, `Sun Y` and `Sun Z`, are its children and turn with the lamp. The material finds the way to the sun with them, as for the water.

**Which state it shows.** In the game the clouds of `nyx1`, `pyro1`, `pyro3`, `pyro4`, `stanton1`, `stanton1b`, `stanton3` and `stanton4` change while it runs: the wind moves the
property map, and a stencil map and a type map that stay at their place change it. The package shows the start: the maps of the game files with no drift.
No sun and no weather come into it: the wind map is empty on each body. `ellis3`, `pyro2`, `pyro5` and `stanton2` have clouds that do not change.

**The size of the property map.** For a body whose clouds change (`changes_in_game`) the game makes its own copy of the property map with 2048 x 1024 texels (`GlobalPropertyMapGenCS`). A file of
2048 x 2048 loses half of its rows: each pair becomes its mean. The package does the same before the stencil and the type offset, in `clouds.exr` and in `clouds.volume.property_map`.
This is seen in GPU frames of microTech and Hurston. ArcCorp and Pyro I have a file of 1024 x 1024 and no frame shows their copy: the package leaves such a file as it is.
Clouds that do not change, such as those of Crusader, use the file as it is.

**Cloud time.** The clouds at *t* seconds, where 0 is the start of the game (its engine clock, not the time of day), with *turn* = `clouds.wind.turns_per_second` × *t*:

1. Read the property map at `u` + its own shift + *turn*. The stencil map and the type offset map stay at their place. `clouds.exr` already has the stencil in it, so to turn that image is only close.
2. Read the shape noise at the point turned around the north axis by 360° × (the shift of the file + `clouds.wind.noise_ratio` × *turn*), counterclockwise seen from the north. The erosion noise does not turn with the time.

`turns_per_second` = −(`WindSpeed` / 3.6 / 6) / (2π × (`air.ground_radius` + `clouds.top_height`)), 8.33 metres per second for microTech. The shader gets the finished shift,
`GlobalPropertyMapUOffset`: the 6 is in no shader and in no setting of the clouds. It is measured in 5 GPU frames of microTech and Hurston, up to 574 seconds. Only Hurston has a shift in its file, 0.3.
A fixed wind also leans both noises. It does not depend on the time, see [Clouds as a volume](#clouds-as-a-volume), step 4.

In `scene.blend` the object `<body> Clouds` has the custom property `cloud_time`, in seconds and 0 at the start, if its clouds move. Drivers in the materials of the clouds read it: give it keyframes, and the clouds move.
The volume follows the two steps above. The flat layer turns as a whole, which is only close.
The add-on shows it in its panel, with buttons that move it and a button for a keyframe. It writes only this property.

**Flat or 3D.** Two custom properties of `<body> Clouds` say what a camera in Cycles sees:

| Property | For a camera | Start | 1 | 0 |
|---|---|---|---|---|
| `clouds_3d` | in the air | 1 | the volume | no clouds, no shadow of them in the air, and no light from them on the ground: the flat layer shows nothing from inside, but gives its shadow on the ground. Much faster |
| `clouds_3d_space` | outside the air | 1 | the volume | the flat layer. Faster |

**The layer.** For each texel of the property map the exporter goes straight down through the clouds in 32 steps:

1. The property map at (`u` + its own shift, `v`) gives a type, a place on the tint gradient and a cover. The type offset map is added to the type, and the stencil map is a factor on the cover.
2. The type map has a column for each type and a row for each depth: density, shape, kind of noise and occlusion.
3. The shape noise and the erosion noise cut into the density. They are read at the level that belongs to the size of a texel, where they are almost even.
4. `clouds.exr` has in red the sum of the density × the length of the step (*D*), in green that of the absorption at thin places (`EdgeAlbedoControl`, *G*), and in blue the mean occlusion (*AO*).
   The occlusion at a point is *o* / (*o* + (1 − *o*) × `Strength` × (1 + (*shaped* − 1) × `LocalInfluence`) × cover), where *o* is that of the type map and *shaped* the density before the erosion.
   `Strength` and `LocalInfluence` come from `Ao`. A file with no `Ao` has 5 and 0.5, the numbers that the game uses for microTech. With no cloud the occlusion is 1.
   Lengths are kilometres of the game, which makes each body a planet of 6360 km.

**The light.** A `way` is the length of a line through the layer in thicknesses *h* (in radii of the layer): (2 + *h*) / (√(*m*² + 2*h* + *h*²) + *m*), where *m* is the cosine between the line and up.

1. The depth to the viewer is *V* = (extinction × *D* + *G*) × way to the viewer, that to the sun *S* = the largest of the three extinctions × *D* × way to the sun: one number for the three colours, `BetaExShadow` of the game. The clouds let exp(−*V*) through.
2. With mean(*x*) = (1 − exp(−*x*)) / *x*, each octave *i* gives cⁱ × (*b* × mean(*V* + aⁱ*S*) × *T*^(aⁱ) + (*f* − *b*) × mean(*V* + (aⁱ + 1) *S*) × *N* × *T*^(aⁱ + 1)). *f* and *b* are the phases of Henyey and
   Greenstein for `FwdEccentricity` and `BwdEccentricity` times eⁱ. c and e are `OctaveContribution` and `OctaveEccentricityAttenuation`, a is the larger one of `OctaveAttenuation` and c. *T* is what the air lets
   through from the sun. With `UseSunlightOctaveAttenuation` off (`nyx1`) both powers of *T* are 1.
   *N* is `clouds.forward_through`: exp(−(extinction × density + edge absorption) × `LocalAsymmetryEstimateUnitLength`), a mean over the body.
3. The light is scatter × *D* × way × (sum of the octaves × `air.sun_color` × lamp + *AO* × mean(*V*) × even light) × tint × `clouds.light_tint`. *T* and the even light, which the air scatters many times, are those at `clouds.light_radius`.

The shell is around the air, so its light has the air in front of the clouds in it. The images `cloud_air_*` are made and read as those of the [air](#air), with the
ground at `clouds.light_radius`. The two lower bands of `cloud_air_light` are *T*, without `air.sun_color`, and the even light there, with it. The clouds give shadow: a ray to the sun is
dimmed by exp(−the largest extinction × *D* × its way), the same in each colour and with no *G*, as in the shadow map of the game (`PlanetVolumetricCloudsShadowGen`).

**Limits**

- The camera must be outside the shell of the flat layer. From the inside it shows nothing. The volume works from each place.
- **microTech** next to a GPU frame of the game (Cycles, same camera and sun): the clouds are at the same places. The light of the package against that of the game, red, green and blue:
  in the thickest clouds (the game lets less than 2 % through) 1.14, 1.12, 1.06; at 2 to 10 % 1.01, 1.03, 1.05; at 10 to 30 % 1.05, 1.02, 1.02. Nothing in the rule is fitted to that frame.
  In the thickest clouds the flat layer is the cause: the same rule in a volume, with the even light of air with no clouds, gave 0.96, 0.97 and 1.03 for the light of the clouds.
- **Hurston** next to a GPU frame, in the same way: in the thickest clouds 0.98, 1.01, 1.02; at 2 to 10 % 0.87, 0.91, 0.94; at 10 to 30 % 0.85, 0.88, 0.90; the whole lit disc 0.95, 0.99, 1.00.
- **Crusader** next to a GPU frame, in the same way: the bands are at the same places, and the whole lit disc has 1.06, 1.02 and 1.03 of the light of the game. Nearly all of that disc is thick cloud.
  With the sun low (cosine 0.1 to 0.3) it is 1.00, 1.09 and 1.05, with the sun high (over 0.6) 1.07, 1.01 and 1.02. The game has more small detail.
  Before `air.sun_color` (WOR-4880) and the 4 orders of scattered light (WOR-4881, see [Air](#air)) it was 0.91, 0.65 and 0.79, with the colour alone 0.89, 0.80 and 1.00: too red, with too little green.
  The flat layer explains the rest: by calculation it has about 1.11, 1.04 and 1.03 of the light of a volume there (WOR-4878).
  An older screenshot has blue-green clouds. That is not their colour: the screen still had the display table and the exposure of deep space (WOR-4761).
- `BetaEx` and `BetaExShadow` were read from GPU frames of three bodies (WOR-4761). `BetaEx` is `Beta` / 0.9 for each colour: 0.333, 1 and 1 on `stanton2`, 0.667, 0.778 and 0.889 on `stanton1`.
  `BetaExShadow` is the largest of the three: 1 and 0.889. On `stanton4` all are 0.556. It counts only where the clouds have a colour (`stanton1`, `stanton2`, `pyro5`).
- The rule for a is seen on one body: for microTech, with an `OctaveAttenuation` of 0.25 and an `OctaveContribution` of 1, the game uses 1. `nyx1` has the same two numbers. On all other bodies both are 0.5, so the rule changes nothing there.
- That the two powers of *T* are 1 with `UseSunlightOctaveAttenuation` off is not seen in a frame. Only `nyx1` has it off.
- *N* is one number for the body. On microTech one number for each texel changes the light by less than 0.5 %. The spread is largest on `pyro4`: 0.59 to 0.93 around 0.71.
- `stanton2`, `pyro2`, `pyro5` and `ellis3` have no `Albedo` in their data. The package takes 0.9, the value in each file that has it, for each colour.
  A GPU frame of `stanton2` has it too; the other three were not seen in a frame.
- The stencil and the type offset turn with the shell. In the game they stay at their place while the wind moves the property map.
- Not in the package: relief and shadow of one cloud on another, and the factors that the game has only for the shadow (`OpticalDepthControl` and `Strength`).
- The strength and colour of the lamp are numbers in this material too (`Air Light` and `Cloud Light`).

### Clouds as a volume

`clouds.volume` of `scene.json` has what a material needs to go through the clouds step by step, as the game does. The rule is that of `crates/starbreaker-3d/src/planet/clouds.rs`.
The images are PNG files with 8 bits. Each channel is a linear number, **alpha too: it is not an opacity**. Rows count from the top.

| Key | What it is |
|---|---|
| `property_map` | By longitude and latitude, it repeats. Red: type, green: place on the tint gradient, blue: cover. The stencil is not in it. Its size is that of "The size of the property map" above. |
| `still_map` | By longitude and latitude, it repeats. Red: type offset, green: stencil. `null`: 0 and 1. |
| `type_map` | The type across, the depth in the layer down, held at its edges. Red: density, green: shape, blue: kind of noise, alpha: occlusion. |
| `tint_gradient` | EXR, linear: its first row is the colour by the place on the gradient. `null` for a body with no tint. |
| `shape_noise`, `erosion_noise` | `image`, `size` (width and height), `slices_across`, `levels` (`side`, and `top`: its first row), `tiles` (repeats for each kilometre of the game), `level_bias`, `range` (what 0 and 1 stand for). |
| `game_kilometres` | Kilometres of the game in one metre of the body: 6360 / `air.ground_radius`. |
| `shift` | The shift of the file: `GlobalPropertyMapUOffset`, a part of a turn. |
| `improved_shaping` | `UseImprovedCloudShaping`. If it is off, the cover is 1 and only red of the shape noise counts. |
| `shape_control`, `erosion`, `detail` | `ShapeFactorControl`, `ErosionScale`, and `DetailedDensityBlendInScale` and `…Bias`. |
| `lean` | `turns`: the turn of both noises at the top, a part of a turn. `scale`, `bias`: `ShapeImpactScale` and `ShapeImpactBias`. |
| `edge`, `occlusion` | `EdgeAlbedoControl` and `Ao`, for each kilometre of the game. |
| `extinction_to_sun` | The largest of the three numbers of `clouds.extinction`. |
| `sun_map` | How the game keeps the sunlight in the clouds, see "The depth to the sun" below. `weight`: `OpticalDensityWeight`. `deepest`: −ln(`FullShadowTransmittanceThreshold`). `to_ground`: the body has a low fog. `near`: `LocalShadows` with its `steps`, its `length` in metres and its `growth` (`Nonlinearity`), or `null` where it is off. |
| `local_length` | `LocalAsymmetryEstimateUnitLength`, in metres. |
| `phases` | The numbers of the octaves as the package uses them. `air_octaves` is `UseSunlightOctaveAttenuation`. |

Scatter, extinction, heights and the tint of the light are in `clouds` itself, for every body, also those with a coloured extinction (`stanton1`, `stanton2`, `pyro5`).

**The image of a noise.** Each level is a cube with `side` texels. Its slices are in cells of `side` + 2 texels, `slices_across` in a row, from the row `top`. The cell of slice *z* has that slice in red and green and slice
*z* + 1 in blue and alpha; the slice after the last is the first. Around each cell is a border of one texel from its other side, so a linear filter repeats.
To read the noise at (*x*, *y*, *z*), each from 0 to 1 for one repeat: with *d* = *z* × `side` − 0.5, read the cell of slice ⌊*d*⌋ modulo `side` at 1 + *x* × `side` across and 1 + *y* × `side` down, in texels from its corner,
and mix red and green with blue and alpha by *d* − ⌊*d*⌋. A noise with one channel has it two times.

**The density** at the point *p*, in kilometres of the game from the centre, with the depth *d* from 0 at the top of the layer to 1 at the bottom:

1. Read `property_map` at `u` + `shift` + *turn*, see "Cloud time" above, and `still_map` at `u`. The type is red + type offset, the cover is blue × stencil.
2. Read `type_map` at (type, *d*): density × cover = *g*, *shape*, *kind*, *o*.
3. *low* = 1 − clamp(*g* × `shape_control` × (1 − *shape*)). With *low* = 1 there is no cloud.
4. **The lean.** *q* = *p* turned around the north axis by 360° × `lean.turns`. *e* = the direction of the mix of *p* and *q*, with the length of *p*. The part of *q* is clamp(`lean.bias` + `lean.scale` × *shape*) × (1 − *d*).
5. Read the shape noise at `tiles` × (*e* turned by 360° × (`shift` + `clouds.wind.noise_ratio` × *turn*)). Put each channel into `range`, clamp it, and mix them by *kind*: *n*. *shaped* = clamp((*n* − *low*) / (1 − *low*)).
6. Read the erosion noise at `tiles` × *e*, in red: *w*. *cut* = `erosion` × mix(1 − *w*, *w*, *kind*). The density is clamp((*shaped* − *cut*) / (1 − *cut*)) × mix(*g*, 1, clamp(`detail.bias` + `detail.scale` × *shape*)).

The level of a noise for a length *l* between two pixels, in kilometres of the game, is log₂(*l* × `tiles` × `side` of the first level) + `level_bias`. The occlusion is that of "The layer", step 4.

`lean.turns` = −`MaxOffset` / (2π × (`air.ground_radius` + `clouds.top_height`)). The game binds this turn in GPU frames of microTech (−10 / 1012 radians), Hurston (−5 / 1015) and Crusader (−35 / 7618), which has no wind.
It was not seen for a wind under 0, which only ArcCorp has.
On microTech it moves nothing: its part is over 0 only for a shape value under 0.2, and each cloud of its type map has more. Pyro I and Pyro IV have the `MaxOffset` 0.

**The depth to the sun** of a point in the clouds (WOR-5097, WOR-5100). The game keeps the sunlight along each ray of the sun in a map, as only 4 cosine waves. So the light is smeared along the ray, and a cloud **behind** a point darkens that point too.
The exact depth gives the clouds themselves 1.2 to 1.4 times the light of the game with the sun 6 degrees over the horizon. Lengths are kilometres of the game, along the ray of the sun that goes through the point:

1. The waves start at the first cloud of the ray. They end at the ground if the ray meets it and `to_ground` is on, because the low fog counts as cloud there. If not they end at the last cloud of the ray. The case of a body with no low fog (`stanton2`, `pyro2`, `pyro5`, `ellis3`) is not
   compared with the game.
2. *t*(*x*) = exp(−*depth* / `weight`), with the depth from the sun to the part *x* of the way from that start to that end: the largest of the three numbers of `clouds.extinction` × the density × the way.
3. *c*ₖ = 2 × the mean of (*t*(*x*) − 1) × cos(*k*π*x*) over that way, for *k* = 0 to 3. The value at *n* is *v* = 1 + (*c*₀ / 2 + Σ *c*ₖ cos(*k*π*n*)) × clamp(*n* / 0.01).
4. *n* is the place that is `near.length` nearer to the sun than the point, held from 0 to 1. The depth of the map is −`weight` × ln(*v*), from 0 to `deepest`. With no cloud, or with *n* = 0, it is 0.
5. On top comes the real depth of the last `near.length`, in `near.steps` steps. Their edges are at (2^(`near.growth` × part) − 1) / (2^`near.growth` − 1) of it, and each reads the density in its middle.

`near.length` in kilometres of the game is that in the file × `game_kilometres`: GPU frames of `stanton1`, `stanton2` and `stanton4` have it. `pyro2` also has a running mean of the density along the ray
(`OpticalDensityMovingExponentialAverageWeight` 0.3), which the package does not have.

**In `scene.blend`** (`crates/starbreaker-nodes`, `planet_clouds_way.rs`, `planet_clouds_volume.rs`, `planet_clouds_sun.rs`, `planet_clouds_camera.rs` and `planet_clouds_density.rs`). `<body> Clouds` has five children for the volume.
The first surface that a camera ray meets draws the clouds from the camera to the first object on the line, which a Raycast node finds. So **a mountain or a ship in the layer has cloud in front of it**.
Where that surface is depends on the camera, so there are four, and the fifth draws what is behind a hole in the object. Only Cycles shows them, for rays from the camera, also through the glass of a ship, and for the rays that bring the light from all around to a surface in the air.
Reflections and EEVEE have the flat layer, and so has the shadow in the package of a whole body. In an area the volume gives the shadow on surfaces in the air, see [Air](#air).

| Object | What it is | Pass index | Material | It draws for a camera |
|---|---|---|---|---|
| `<body> Clouds Inner` | a sphere at the bottom of the layer | 1 | `<body> Clouds First` | under the layer, with its back faces |
| `<body> Clouds Dome` | a ball around the active camera: 20 m, or two times its clip start if that is more | 2 | `<body> Clouds First` | in the layer, with its back faces |
| `<body> Clouds Top` | a sphere around the layer | 3 | `<body> Clouds First` | over the layer and in the air, with its front faces |
| `<body> Clouds Rest` | the same, 3 m further out | 3 | `<body> Clouds Rest` | at any place, with its back faces: the clouds behind the last object |
| `<body> Clouds Space` | a sphere around the air | 4 | `<body> Clouds First` | outside the air, with its front faces, if `clouds_3d_space` is 1 |

- The materials tell the meshes apart by the **pass index** of the object: do not change it.
- All five are off for shadow and glossy rays, `Clouds Dome` and `Clouds Space` also for diffuse rays, and all five **for Raycast** (`visible_raycast`), and so are `<body> Clouds` and `<body> Air`: the clouds would end at them. **A shell of your own around the camera needs that switch off too.**
  Ground, plants, rocks and ships stay on.
  Blender 5.2.6 and 5.3.1 have that switch and 5.1.2 does not, so these clouds need Blender 5.2 or newer.
- **The dome follows the active camera with no add-on**, also with keyframes and camera markers: a Geometry Nodes modifier makes it (`StarBreaker Cloud Dome`). Another one (`StarBreaker Cloud Camera`) stores the place of that camera on
  `Clouds Rest` as the instance attribute `starbreaker_cloud_camera`, and the radius of the dome as `starbreaker_cloud_dome`. A ray that starts in the layer at another place has no dome, and `Clouds Rest` draws all of its clouds.
- A camera within the gap between a flat face and the exact sphere has the dome, so no height is without clouds.
- There are 32 steps, which get longer with the distance. All edges move by one random part of a step for each render sample. Each step waits for all
  that the one before it keeps (`Edge After Step`). **Keep that if you change the nodes**: without it Cycles has no room for the numbers of 32 steps, draws no clouds, and only the log says so ("out of SVM stack space").
- Two of the steps, picked at random by what they add to the picture, get the light of the sun. For the depth to the sun the group `SB Cloud To Sun` makes the 4 waves for that point, with no map: 32 steps from the top of the layer to
  the point and 8 behind it, with the noise at the level of 2 km of the game, and then the steps near the point. Each of these steps waits for the one before it too (`Starts After`).
- The light is the rule of "The light" above with sums over the points in place of mean(*x*), and *N* for each point. What comes through has three values, so clouds with a coloured extinction need nothing else.
  The air in front of the clouds ends at the mean place of what you see of them. *T* and the even light are those at that place.
- A noise is read at the level that belongs to the length between two pixels. Drivers work it out from the lens, the sensor and the picture size of the scene camera at each point, so each camera works. A panoramic camera has no such length
  in Blender's settings: it reads the sharpest level, which needs more samples.
- Limits: an object that is nearer than the dome has no cloud in front of it. The camera of an area of 4 km has a clip start of 55 m, so there that is 110 m: set a smaller clip start for a flight through the clouds. Far glass or a far leaf in the layer: the ground behind it has only the cloud up to the glass. In a view that is not through the camera, from in the layer,
  objects and ground have no cloud in front of them; the sky is right.

### Placed objects

`planet export` writes them for an area with `--objects`, see [Objects of an area](#objects-of-an-area). A package without them is as above.

- Each kind is one object: `<body> Rocks`, `<body> Trees`, `<body> Plants` and `<body> Other Objects` (icebergs, piles of snow, junk). Its mesh has one point for each placed object and
  no face. A kind with no object is not in the file.
- The points are in metres from the location of that object, which stands near them, in the axes of the body: `starbreaker_rotation` too.
  The object has the turn from these axes to those of the scene, and the scale 0.001. So the
  points keep single precision over an area, not over the body.
- Three point attributes: `starbreaker_rotation` (quaternion), `starbreaker_size` (a factor) and `starbreaker_model` (the number
  of the model, from 0). A material can read them with the type `Instancer` of the Attribute node.
- A point also has each value of the table "Values of the object" in `docs/shader-graph-contract.md`, as `starbreaker_<name>`:
  the colour and the gloss of the soil and of the bedrock, the up direction in the axes of the scene, and how the cover lies on
  the object (WOR-4758). The game takes them from the climate at the point that spawned the object, so all objects of a point
  have the same. A place with no cover has 0 for the values of the cover, and its material does not read them.
  `starbreaker_object_number` is the number of the object itself, 1 to 255, as the game makes it (WOR-4780): a plant takes its
  tint by it, so two plants of a model can have different colours. `starbreaker_season_offset` (127 / 255) and
  `starbreaker_health` (1 for the ground cover, 0 for all other objects) move the season of a plant and mix in the colours of a
  dying one, as the game writes them on microTech (WOR-4833).
- On a body of tech `V5` a point has the same names, but the game makes the values by another rule (WOR-4877), and there are two more:
  - `starbreaker_bedrock_color` is the tint of the point: a mix of the soil and the rock colour of the global maps, by the kind of rock
    and the random number of the point. Only a point that spawned a rock has one, and then its plants have it too. Else it is white.
    `starbreaker_ground_color_srgb` is the same tint. `starbreaker_ground_color` is the colour of the soil at the object. Both gloss
    values are 0.5.
  - The cover is that of the image that the ground has at the point. An object that bends to the ground has the cover of bare rock.
  - `starbreaker_object_number` is from 0 to 255 and not a whole number: 255 times a random part from the place of the object.
  - `starbreaker_health` is from 0 to 1, 1 is healthy. A rock has none and gets 0 (WOR-4896).
  - `starbreaker_place_season` is how far the season of the place is from that of the calendar, in years. `starbreaker_season_offset`
    is that number plus 0.5, the form that the material of a plant reads.
  - `starbreaker_ground_height` is the height of the ground at the point, in metres over the radius of the body.
- The modifier `StarBreaker Placed Objects` puts the models on the points. It has no random node and no `Distribute Points` node.
  An object far from the camera gets a simpler model, see [Simpler models far away](#simpler-models-far-away).
- What covers a rock (soil, sand, snow) has textures, so it is not a value: the same rock on two of them is two models. They have
  one mesh, and each has its own material sidecar, `<material>_cover_<digest>_TEX<mip>.materials.json`, where the digest is
  that of the textures of the cover. A model whose materials take no cover is one model everywhere.
- The models are objects of the `scene.blend` of another package, linked from there, so each is stored one time. The collection
  `<body> Models` has a child collection for each model and is not in the scene. `Collection Info` sorts by name, so the name of
  a child starts with the number of its model.
- The viewport shows the box of each model, the render shows the model. To see the models in the viewport, mute the node
  `Is Viewport`.
- Such a scene has the see-through limit of every package, 1024 (`transparent_max_bounces` of Cycles). With a low limit, such
  as the 32 of older packages, thick grass has black patches when the camera is low (WOR-4971).

#### Simpler models far away

The game has up to 5 simpler models for a model (`<model>_lod1.cgf` and on) and shows one of them from a distance on. The package has them, and
the modifier picks one for each object while Blender runs (WOR-4924). It reads the active camera of the scene, so the models follow a camera that
moves, turns its lens or has an animation. The points have no distance in them. The choice is the same in the viewport and in the render.

- **Switch.** The input `Simpler Models Far Away` of the modifier is on in a new package. Off: each object shows its full model at every distance. Each of
  the kinds has its own modifier, so its own switch.
- **Rule** (WOR-4923). Level n starts at `from[n] × size × zoom` metres, with zoom = 1 / tan(half of the vertical angle of view). An object has the last level
  that has started. `from[n]` = the number of the game's file (chunk `LODDistance` of the full model) × the ratio of the preset
  (`nLodRatio`, tech `V5`: `LODRatio`) / 100 × `w_Scattering_LODRatioScale` × 1080 / (2 × `e_LodFaceAreaTargetSize`). The two settings are those of
  the highest quality in the files `sys_spec_*.cfg` of the game. The 1080 is the height of the picture that the game counts with, not that of the render.
- **Distance.** From the camera to the nearest point of a box for `V4` rocks and trees (the box around the turned model, in the axes of the body), to the
  place of the object for `V4` ground cover, and to the sphere around the box of the model for all objects of tech `V5`.
- The change is sudden. The game blends the two models for a moment.
- **Pictures.** The last level of some trees is one face that turns to the camera, with a picture of the tree for each direction (shader flag
  `%OCTAHEDRAL_HEMI`). In the package it is the box of the tree, and its material finds the picture for each ray, see
  [Box of pictures](#box-of-pictures-shader-graph-contract-version-18). A shadow shows the picture that the light sees.
- **Cards.** The last levels of other trees are some flat cards that stand across each other, each with a picture of the tree. In the game a card
  nearer to a point than the bias of the shadow map gives no shadow there. The material of such a card lets a shadow ray through that is shorter than
  `texel × (tan 18° + 1.5 × tan(angle between the normal of the card and the sun))` (WOR-5057, WOR-5060; node `Shadow Gap`). A texel is
  `e_ShadowTexelWidthInPixels` (`[default]` of `sys_spec_ShadowMaps.cfg`: 3) pixels of the picture at that distance, so the gap grows with the
  distance and is 0 with no camera. 1.5 and 18° are start values in the program. The mesh says what a card is (`starbreaker-3d/src/picture_cards.rs`),
  and the placeholder material of its slot in the mesh file has the property `starbreaker_picture_cards`. Leaves, grass and small plants have exact shadows.
- **Light on cards** (WOR-5061). The game lights a card by the normal in its texture, `max(0, N·L)`, also when the sun is behind the flat card. The material
  has the two shaders of grass, but their shares of the colour follow the sun (`starbreaker_to_sun`). When the sun and the normal are on two sides of the
  card, the shader on the side of the sun, with the normal `M`, has the share `max(0, N·L) / (M·L)`, which is at most 1. The other one has the rest of the
  light of an even sky, a share from 0.75 to 2. Else, and with no attribute, the shares are those of grass. `use_bump_map_correction` is off. The light
  that comes through a card (`translucency`) still comes only from the side from which the normal leans away.
  Limit: the shares know only the sun. The light of a lamp that you add is right on the side of the cards that the camera sees. When the lamp is
  behind the cards, some leaves are about 3 times too bright and others stay dark (WOR-5057).
  Limit: the mirrored sunlight (WOR-5095). The game gives it to every leaf with `N·L > 0`, but Cycles only to a card whose sunny side the camera sees,
  and there about 1.5 times as strong. The game then dims sunlit leaves with a shadow that it looks up in the depth image
  (`ScreenSpaceShadowsPS`, 0.25 for each hit on a plant), which a material cannot do. So where the cards of a tree cross against the sun, a card with
  its sunny side to the camera has a line that is too strong. Both halves of the rule belong together: the mirrored light on both sides without that
  shadow makes the line too strong on all trees. No mirrored light at all puts the line near the game's (a render of the microTech forest frame:
  from 3.6 to 1.7 times the leaves beside it, game 1.8), but it is not a rule of the game, and all cards of that render get 6 to 9 % darker.
- A scene with no camera, an orthographic camera or a panorama shows the full models: the rule needs an angle of view.
- `starbreaker_model` is the number of the full model. The simpler models follow after all full ones in the collection `<body> Models`, each one time. They
  have their own materials. The same model under two rules (another ratio or distance) has two numbers and one mesh.
- The table is the mesh of the object `<body> Model Levels`, which is not in the scene. It has one point for each full model, in the order of the numbers:

| Attribute | Meaning |
| --- | --- |
| `starbreaker_first_level` | The number of the first simpler model. The next ones follow it. |
| `starbreaker_level_1_from` to `starbreaker_level_5_from` | `from[n]` in the unit of the points (metres). Infinity: there is no such level. |
| `starbreaker_box_center`, `starbreaker_box_half` | The box of the model in its own axes. Half of 0: the distance is to a point. |
| `starbreaker_radius` | The radius of the sphere, for size 1. 0: no sphere. |

A package from before has no table and no switch, and opens as before.

#### Smaller textures far away

The game reads smaller sizes of a texture far from the camera. Blender reads the full image at any distance. Snow, sand and soil lie on a rock by
the slope of its small bumps, so each far pixel was a mix of snow and rock: grey, where the rock of the game is white (WOR-4925).

- **Which materials.** Each material of the package with the models that takes a cover (`cover` in the table of its shader family), with or without one.
  All others, and all materials of other packages, read the full image.
- **Which textures.** Each one that the first UV set moves over an area. Its node is the group `SB Mip <image>` with an image node for each size, not an Image
  Texture node. The smaller sizes are packed PNG files in the `scene.blend` of the models (`starbreaker-nodes/src/mip_chain.rs`). A
  texture whose file cannot be read this way stays full, and the export says so.
- **Rule** (`starbreaker-nodes/src/far_texture.rs`). `level = log2(size × pixel × √density × repeats)`, not below 0: one texel is as large as one pixel.
  `size` is the width of the exported image, `pixel` the length of one pixel of the picture on the surface in the metres of the model, `density` the
  [UV density](#uv-density) and `repeats` how often the material repeats the texture. The game's graphics card does this: the shader reads with no
  bias and with 16 times anisotropic filtering, which takes the short side of the pixel. The game loads one size more than that (WOR-4923), so
  what it loads does not limit the picture.
- **Repeats** come from the graph and the values of the material. Where the graph multiplies them by a value of the object, as the layers of a rock by
  its `size`, the level follows that value of each object. A texture whose repeats change with the object in another way stays full, and the export says so.
- The group `SB Texture Level` has the part that is the same for all textures. Drivers read the active camera, its lens and the size of the picture, so
  the sizes follow a camera that moves. Between two levels the images mix, where the game has whole levels.
- **Order of the nodes in `SB Mip <image>`.** The smallest size first, and each image just before its mix, which is one of colours. Cycles runs the nodes in this
  order and has 255 places for the results that wait. With all images first, a rock with full images needs more, and Cycles draws it black (WOR-5028).
- **Distance.** That of each point. The game takes one distance for the object.
- `planet export` writes the full image (`_TEX0`), so the sizes start with that of the game. In a package from before WOR-5028 (`_TEX2`) they start at a quarter of it.
- A scene with no camera, and a panorama, read the full images.

### Sun, world and camera

- The light is one sun lamp with the direction, colour, strength and angular diameter of the record. The
  brightness comes from the curve of the star, see
  [System skybox index](#system-skybox-index-dataskyboxesjson). The game's diffuse light is albedo × light with no division by π;
  Blender divides by π, so the lamp has π × `brightness`. Where the lamp stands has no effect.
- On a body with `SunIntensityByAltitude` on (`nyx1` only) the sun gets brighter on the way down. With `S` the luminance of the light of the star
  (weights 0.2126729, 0.7151522, 0.072175), the luminance is `Intensity × (S / Intensity)^t`, with
  `t = clamp((height − LowAltitude) / (HighAltitude − LowAltitude), 0, 1)` and the height of the camera over the sphere in kilometres. The colour stays.
  `sun.altitude_factor` is that luminance divided by `S`. The lamp, the air and the clouds all have it. It agrees with 13 heights in the game to 0.01 % (WOR-5001).
  The package has the sun for its own camera: it does not change when you move the camera in Blender.
- The world is the sky of the star system, with the strength of the `world` record.
- The camera is a choice, not game data: a 50 mm lens on a 36 mm sensor, 1920 × 1080, the disc on 80 % of the
  height, as far north as the sun and 45° to the east of it, so that day and night both show. It sees from
  1 % of its height above the ground to twice the distance to the far side of the body.

### Display

`scene.blend` shows the scene as the game shows it (WOR-5002): a compositor tree with the light meter, the exposure, the local exposure, the colour chart
and the curve of the game, and the view transform `Standard` for the sRGB scale of the screen. `docs/game-tone-map-and-exposure.md` has the rules. The compositor is on for
renders and for the 3D views in the rendered mode.

- **The scene around it.** Renders go through the compositor (`use_compositing` is on). The scene has the render views `left` and `right` of a new Blender file: without them
  Blender 5.3 crashes when a 3D view reads the image of the chart.
- **One switch.** The compositor tree `Display` has a Switch node `Game Display or AgX`. On, the default, is the display of the game. Off is the AgX view of a new Blender
  file, equal to it within 0.01 of 255. No other setting changes: with the switch off the scene keeps the view transform `Standard`, because the tree takes its effect back.
- **Meter.** Half of it is the picture: the mean log2 luminance of all pixels within 10 stops of the brightest. So the exposure follows the camera, also in a 3D view. The other half is
  `display.light_on_ground`, the input `Light On Ground` of the node `Game Display`. In the scene it follows the lamp `Sun` when you turn it or change its
  strength (WOR-5079). It does **not** follow the colour of the lamp, and it stays the number for the camera of the package when you move or turn the camera.
- **How it follows the lamp.** A driver gives `(a + b * x + c * y + d * (x * x - y * y) + e * 2 * x * y) * strength`, where `(x, y, z)` is the way to the sun. `a` to `e` are the
  custom properties `meter_light`, `meter_light_x`, `meter_light_y`, `meter_light_xx_yy` and `meter_light_xy` of `Sun`; each has a driver with a curve over `z`, the sine of the
  height of the sun. It has no Python call, so it needs no add-on and works with scripts turned off. At the sun of the package it gives `display.light_on_ground`; at another sun it is within 1 % of the rule below.
  `Sun` must keep the scale 1. A package from before WOR-5079 has the fixed number. To type in a number of your own, delete the driver of the input first.
- **Light on the ground** (WOR-5032, `crates/starbreaker-3d/src/planet/light_meter.rs`). The game measures a small ball in the scene, and the side to the camera counts more.
  Of a light from the direction `l` it takes the part `1/4 + c·l / 6`, where `c` is the way from the scene to the camera: 1/12 to 5/12. For an area the lights are the sun
  through the air at the height of the camera, and the ground and the sky on all sides of the camera. The ground has its hills and its far colours, in the
  sun and the light of the sky. For a whole body it is only the sun: the body itself is less than 1 % of the light there. A package from before WOR-5032 has
  sun / 4 + the light of the sky, and sun / 4 for a whole body.
- **The 3D view.** Through the camera a 3D view shows the display only inside the camera frame. The 3D view shows plants as plain white boxes (WOR-4696), and these boxes also
  change the exposure there.
- **The Auto Exposure button of the add-on** reads `Light On Ground` from this tree for its own meter. It turns the display on and sets the exposure of the view to 0, so
  that the scene has one exposure (WOR-5018). The add-on finds the tree by the input `Light On Ground` and the label `Game Display or AgX`: a change of these names changes `runtime/view_exposure.py` too.
- **Chart.** The entities of the game with a `ColorGradientComponentParams` name the charts, each with a `priority` and a `radius` in metres around its container. The package has the one of the
  highest priority whose radius holds the camera: first those in the container of the body, then those in the container of the star. When no chart holds the camera it is the
  one that the program of the game names, `default_hcc.dds`. Stanton has no chart for the system, so the whole bodies there have that one.
- **Image of the chart.** 32 slices of 32 × 32 side by side. Red goes to the right in a slice, green goes down, and blue goes from slice to slice. The place of a light `c` (0 to 25) is
  `31 × (1 + log2(c / 25 + 2^−13.5) / 13.5)`. A chart of the newer kind (`_hcc`) is that image in the game data. One of the older kind (`_cch`, 16 × 16 × 16, sRGB) is made into it by
  the rule of the game's shader `GradingLutGenCS`.
- The package of a star has no such display: it is shown through AgX, as before.
- **Tested in Blender 5.3.1 only.** The data of the nodes was recorded in Blender 5.3. Blender 5.1, the oldest that the add-on supports, was not tested.

Not as in the game, or not known:

- The meter of the game also drops the darkest and the brightest 1 % of its samples. The tree does not. So the disc of the sun in an area can be its brightest pixel.
  With a light of 16 added to pictures of microTech, the sun at 30, 6 and 1 degrees in a view of 70 degrees, the picture half of the meter moves by 0, 0 and 0.14 stops.
- The game measures the light on the ground at 128 places in view (shader `ExposureIncident`). Places in the shade of a hill get no sun, which makes its mean 2 to 5 % smaller.
  The package has the value of a place in the sun, with no objects, no shadows and no air in front of the ground. With the camera and the sun of three frames, package and game:
  `nyx1` 7.19 and 7.21, `stanton4` 0.450 and 0.427, `stanton2b` 0.501 and 0.514.
- The game takes a picture of the ground and the sky (a light probe) when you arrive at a place, and it can do that before the ground has its colours. Then the picture of the
  game is darker than that of the package: in one frame of Nyx I the light is 11.8, and about 9 by our rule (WOR-5048). The package has the light after the ground has loaded.
- The exposure of the game moves slowly to a new value. The tree has the end value at once.
- Bloom, lens flares and grain are not there.
- `stanton1b` has two charts of one priority. The package takes the one with the smaller radius there; what the game does is not known.
- The exposure from space and on the night side was not compared with a frame.

### Area of the ground

`starbreaker planet export <body> <output> --at <place> --width <km> [--detail <m>]` writes a package with the real height and
colour of one square area of the ground (WOR-4737). It has the ground only: no buildings, and rocks, trees and plants only with
`--objects`. A package with no area is as above: nothing in it changes. A body of tech `V5` gives the same package after its own rules, for the
ground and for the objects.

- `--at` is the name of a place on the star map, such as `"New Babbage"`, or `latitude,longitude` in degrees, such as
  `36.21,-146.98`. North and east are positive. The longitude 0 is at +X of the body and 90 at +Y.
- `--width` is the width of the square in kilometres.
- `--detail` is the distance from one point to the next in metres. Without it the command takes the finest that fits: the larger of
  the detail of the game's ground tiles and width / 4000. A finer number than that of the tiles is raised to it, for there is nothing more to show.
  On a body of tech `V5` the images of the rock are the finest: 0.06 to 0.13 m.
- `--season` is the part of the year in the middle of the area, from 0 to 1. Without it the season is 0. The scene has it as `starbreaker_season`, and the plants of the
  ground far away have the colours of it (bodies of tech `V5`). It is the season that the game has at the camera: the year of the calendar plus 0 at the north pole to 0.5 at
  the south pole (`0.25 * (1 - sin(latitude))`). So a place in the area north or south of the middle has a little less or more of it.

The command first prints the points, the memory that Blender needs and the size of the file. `plan_area` in
`crates/starbreaker-3d/src/planet/ground/area.rs` works them out, and the app can call it too. The command stops, says why and writes nothing when:

- the area has more than 4000 points on a side (16 million points);
- it is wider than π/4 of the radius of the body;
- the body is a star or a gas giant, or its ground tiles are not known;
- the body has no place of that name.

**Package.** `Packages/<body>_<latitude>_<longitude>_<width>km/`, for example `stanton4_36.21_-146.98_10km`, next to the package of the body.
The images in `Data/` are the same files. The colours of the ground are in the mesh and need no image. The folder also has the three images
of the ground textures, see "Ground textures".

**Scene**

- The origin is the ground at the centre of the area, or the sea where the ground is under it. +X is east, +Y north and +Z up. One unit is 1000 m as in each planet package.
- `<body> Area` is the ground: the square, and rings around it. `<body>` is the smooth rest of the sphere, with its centre far under the origin. The
  two share the points of their border, so there is no gap. Both have the same rotation. The air, the clouds and the empties are children of `<body>`, as above.
  This package always has the three empties `<body> Sun X`, `Y` and `Z`: the haze over the ground finds the way to the sun with them.
- `Sun Disc` is the sun in the sky: the sphere and the material of the [star package](#star-packages). The glow around it is in the [air](#air). The soft ring
  around it in the [display](#display) of the game is the local exposure: a dark pixel gets some of the light around it.
  Cycles does not show a lamp to the camera. The disc stands 3 radii of the body from the origin, behind the air and the clouds, and has the `angular_diameter` of the record there. So the
  materials of the air and the clouds dim and colour it, and the ground hides it. Only the camera sees it: the lamp is the one light of the sun. Its parent,
  the hidden empty `Sun Disc Turn`, has the rotation of the lamp. A camera whose clip end is nearer than the disc does not show it. It has the light of the star, without `sun.altitude_factor`:
  what the game does with the disc on such a body (`nyx1`) was not compared with a frame.
- Each ring has steps two times as wide as the ring inside it. Where two rings meet, the wide faces are cut so that they use all the points of the fine side.
- The material of `<body> Area` has the Cycles setting `emission_sampling` `NONE`. It gives the light of the haze, and without the setting
  Cycles takes each face for a lamp: 10.6 GB of memory and 21 s for a render, in place of 3.1 GB and 7 s (6.2 million points).
- Up to 22.5° from the centre the ground has its full height and its own colours. From there to 45° both go smoothly over to the flat sphere and its
  colours from space.
- The sea is flat, at its own height. The ground under it is not in the mesh.

**Height.** The rule of the game for its ground tiles: the global height map and the local tiles that the climate selects. `ground.rs` has all steps.
A wide step reads a smaller level of the maps. On a body of tech `V5` more layers come on top (`ground/v5.rs`): the beaches, a middle layer with a
pattern of some metres, and rock that stands out of the soil by the relief of its images.

**Colour.** The colour tables of the game, with bedrock on steep ground. The colours are in the mesh. Where a step is wider than the pattern of the ground, a
point has the mean of up to 4 × 4 colours. The game changes the colour with the distance from the camera (WOR-4847), so a point has three colours, and the
material mixes them with the view distance:

- `Ground Colour Close`: the near table under the ground texture, with only what the texture does to the mean colour. Moss makes the ground
  green, most other textures change it by less than 10 of 255.
- `Ground Colour Middle`: the same with the middle table mixed in, which has the colours of plants and stones. It comes in from `MidLUTDist` of the terrain material on
  (55 m on microTech), and is there in full at 1.5 times that.
- `Ground Colour`: the near and the middle table with no texture. The texture goes away from 50 to 300 m.

The shares of the middle table and of the texture are means: the game has noise and a pattern there that are finer than the points. A package from before WOR-4847 has
`Ground Colour` only, with the near table, and stays valid: its material reads that layer.

**Ground textures** (WOR-4946, WOR-4947, bodies of tech `V4`). Nearer than 300 m the ground shows the textures of the game: moss, needles, stones, with their bumps and gloss. The rule was
measured in WOR-4945:

- All textures lie in one flat mapping from the pole: with `n` as the direction from the centre of the body, the place is `(0.5 + 0.5 * n.xy / (1 + |n.z|)) * repeats`, and
  the whole numbers do not count. A texture repeats every 2.7 m at the equator and 5.3 m at the poles. As the game does, the material does not hide the repeats.
- The climate of a point (`Ground Climate`) is a place in the table of the types. The material takes one entry and mixes none. In the last tenth of an entry a random part of the
  render samples takes the next one. Bedrock has a type of its own.
- The texture is an overlay on `Ground Colour Bare`, or from `close_to_middle` on on `Ground Colour`, and fades out from 50 to 300 m. `Ground Colour Close` and `Ground Colour Middle`
  have the mean of the texture already, so the material uses them only for a type that is not in the package: a ring can have one that the area has not.
- The gloss of the ground is that of `Ground Gloss`: red, and from `close_to_middle` on green. The texture is a detail on it: with `a = (1 - gloss)²`, the bumps have the strength
  `s = sqrt(part) * a_ground / 0.25`, and the result is `a = sqrt((1 - part) * a_ground² + (s * a_texture)²)`. `part` is 1 to 50 m and 0 from 300 m on. So past 300 m the ground has the gloss
  of its table and no bumps. Before WOR-4947 it had no gloss at any distance.
- The normal of the texture lies on the normal of the ground, with its two axes along `u` and `v` of the mapping above. Ice of a sea has no bumps.
- The material reads the level of the texture whose texel is as large as a pixel of the picture of the active camera.

`ground_textures.png` has the types that the points of the area have, and no others, each at 1024 x 1024 with its smaller levels. That is the size that the game has in
memory. `ground_bumps.png` has the normal and the gloss of the same textures at the same places: red is the normal along `u` and green that along `v`, as `128 + 127 * n`, and blue is the gloss.
The height images are not in the package: the game moves the ground by them, by about 1 cm and only nearer than 25 m, and the mesh has a point every few metres. A package from before
WOR-4946 has none of this and stays valid: its material shows the mean colours. One from before WOR-4947 has the colours and no `bumps`.

A body of tech `V5` has no such tables: its colour comes from its global maps of the soil and of the rock, with the bands of the bare rock, snow and beaches, as the game
has it from 512 m on. `Ground Colour Close` and `Ground Colour Middle` have that colour. `Ground Colour` also has the plants and the rocks.

**Plants and rocks far away** (WOR-4996, bodies of tech `V5`). Far away the game does not draw the plants and the rocks: the colour of the ground has them in it. The exporter has the rule of
the game (`objects/v5/far_cover.rs`):

- The colour is that of the plants, the scattered rocks and the loose stones, each times the part of the ground that it covers, and the bare ground in the rest. They lie in four layers by
  their width: 8 m and more, 2 to 8 m, 0.5 to 2 m, and less. A higher layer hides the lower ones.
- What grows or lies at a point and how much of it comes from the rule that places the objects, so the far ground has the species of the objects near the camera. Each level of points has its
  mean, not its single plants. Loose stones have the colour of the bare ground.
- The colours of a species are those of its `farLUTPath`, or of its `farLUTPathGroundCover` for its ground cover if it has one. The image has two years of 32 colours, row by row: the first is
  that of a healthy plant and the second that of an ill one. Far away the health comes from the temperature, and from the rain only where it is too dry.
- Where snow lies or the layer of bare rock shows, there is nothing on the ground.
- From 160 to 200 m (`to_far`) the material lays them over the ground with its textures. The alpha of `Ground Colour Close` is the part of the ground that one sees between them.
- The season of these colours is that of the export and is part of the points. A change of `starbreaker_season` in Blender changes the plants that are objects, and not the ground: for another
  season of the ground, export the area again with `--season`. A material cannot do it: a point would need the cover and the colours of each of its species.
- A package from before WOR-4996 has the bare ground at every distance and stays valid.

Compared with the game on Nyx I, as the mean colour in 255 steps: the plants on four tiles of 488 m, 0.8 to 2 km from the camera, and the whole colour of the ground from 6 to 12 km and from
12 to 30 km in two seasons are within 5 of 255. **Not proven:** the ground from 160 to 800 m and from 2 to 6 km, for which there was no good picture of the game, and other bodies.

Not in it: the picture with the small plants that the game puts on the ground from 50 to 200 m from the camera. It depends on how far the game draws each
species, and the rule for that is not known. So without `--objects` the ground nearer than 160 m has no plants.

**Ground textures of tech `V5`** (WOR-4955). The images of the ground that the game adds nearer: stones, sand, soil, rock and snow, with their bumps and gloss. The rule was measured in
WOR-4949. It is not that of `V4`:

- The ground has cells of about 2 m (`cells.width`: `radius * 2^-round(log2(radius / 2))`) on the six sides of the cube around the body. On the side with the axis `a`, a place is the two
  other coordinates divided by `|a|`, times `radius / cells.width`. On the sides -x, +y and -z the first of the two counts the other way (`mirrored`). The middle of a cell gives
  its image: snow, bare rock, loose rock or soil, by the same rule as the colour.
- An image lies in the flat mapping of tech `V4`, with `repeats` for the whole. The number of the cell gives two random numbers: they move the image, and turn it by 0, 90, 180 or 270 degrees.
  Images of the class `sand` are not turned. Where the ground of a cell looks to the side, its image lies on the side, one repeat for each `side_repeat` metres of height.
- A point is a mix of the four cells around it. The material takes one of them for each sample of the render, with the parts of the mix.
- An image has no colour of its own. Its blue is the part of rock, which mixes `Ground Colour Stone`, or for the class `rock` `Ground Colour Rock`, into `Ground Colour Bare`. Its green is an
  overlay on the lightness, and its red changes the hue and the saturation (`hue_shift`, `saturation_shift`). Snow has one colour.
- Where the alpha of `Ground Colour Rock` is over 0.5, the layer of bare rock shows. If none of the four cells has rock there, the point has the image of rough rock.
- The images fade out where a pixel of the active camera is from 0.25 to 0.5 of a repeat (`fade`). Farther away, and outside the square of the area, the ground has its plain colour, as in a package
  from before WOR-4955, which has none of this and stays valid.

`ground_textures.png` and `ground_bumps.png` have the form of those of tech `V4`, with the images that the cells of the area have, and no others. They are in the order of their classes: `sand`, `loose`
(soil and loose rock), `rock`, `snow`. The images of the class `rock` have the blue 255, and those of `snow` are black. The blue of the bumps is the smoothness of the ground, with the
roughness of the material in it. `ground_cells.png` has a texel for each cell. Red is the image, or `none` outside the area. Green is the side from which the game looks at the cell: 0 from above, 1
along `v` of the flat mapping, 2 along `u`. Blue is the image that bare rock has for the four cells from this one on, or `none` when one of them has rock. Not in the package: the height of the images (about
1 cm), the fringe of the snow, and the bumps of the layer of bare rock.

| Layer of the points | Content |
| --- | --- |
| `Ground Colour` | Byte colour, sRGB. Alpha is the share of the colours of the area over that of the body from space: 1 in the area, 0 at the end of the rings. |
| `Ground Colour Close`, `Ground Colour Middle` | The same for ground closer to the camera. Tech `V5`: the alpha of `Ground Colour Close` is the part of the ground that one sees between the plants and the rocks of `Ground Colour`. |
| `Ground Colour Bare` | With ground textures only. The near table alone, under the texture. Tech `V5`: the ground without the rock in its images, and without snow. |
| `Ground Colour Stone` | Ground textures of tech `V5` only. The colour of loose rock. |
| `Ground Colour Rock` | Ground textures of tech `V5` only. The colour of bare rock. Alpha is how much of the ground around the point is the layer of bare rock. |
| `Ground Gloss` | With ground textures of tech `V4` only. Byte colour, sRGB, not a colour: red is the gloss of the near table, green the same with the middle table mixed in, which has none. |
| `Ground Climate` | With ground textures of tech `V4` only. Three numbers: the humidity and the temperature, 0 to 1, and how far the ground is over the edge of bedrock. It is bedrock from 0 on. |
| `Ground Height` | Bodies with a sea only. The height in the values of the height map, to compare with `surface.sea.level`. |

**Light and camera.** The system file has the body at one hour of its day, and most places are then in the dark. The package turns the body around
its north axis until it is morning in the area: the sun is 45° of longitude to the east. The sky turns with it. The camera looks at the
area from the south, 25° down, or steeper where a hill is in the way. Both are choices, not game data.

**The record `area`.** Lengths are in metres.

| Field | Meaning |
| --- | --- |
| `object` | Name of the object with the ground. Its mesh is in the body's own axes, from `origin`. The object has the turn to the axes of the scene. |
| `latitude`, `longitude` | Of the centre, in degrees. |
| `width`, `step` | Width of the square, and the distance from one point to the next. |
| `points` | Points of the ground, with those of the rings. |
| `origin` | Origin of the scene, from the centre of the body in the body's own axes. |
| `height` | Height of the origin over `radius`. |
| `axes` | `east`, `north` and `up` of the scene as unit vectors in the body's own axes. |
| `full_relief_to`, `relief_ends_at` | The two angles from the centre between which the ground goes over to the sphere, in degrees. |
| `day_turn` | Degrees around the north axis that the body has turned since the hour of the system file. |
| `sun_direction` | To the sun, in the axes of the scene. |
| `season` | Not in a package from before WOR-4996. The season of the export, 0 to 1. |
| `layers` | Names of the layers of the points. |
| `colors` | Not in a package from before WOR-4847. `close`, `middle` and `far` are the names of the three colour layers. `close_to_middle` and `to_far` are the distances from the camera between which the material goes from `close` to `middle`, and from both to `far`. On a body of tech `V5` `far` has the plants and the rocks, and the alpha of `close` is the ground between them. |
| `textures` | Only with ground textures. `image` is the file with the colours of all of them, `bumps` that with their normals and gloss, `size` and `levels` are those of each. `types` has for each texture its `source` and `bumps` in the game data and `places`, the first texel of each level from the top left. `table` is the grey image with the number of the type for each climate (`size` entries on a side, humidity to the right, temperature down; `none` is a type that is not in the package), and `bedrock` the number of the one on bedrock, or null. `repeats`: see the mapping above. `fade` is the distance from the camera, in metres, between which they fade out. `layers` has the names of the layers of the colour (`under`) and of the gloss (`gloss`) under them, and of the climate. On a body of tech `V5` `table`, `bedrock` and `gloss` are not there. `cells` is the image with the cells: its `size`, the `width` of a cell in metres, `none`, and its `faces`, the sides of the cube that the area is on. Each has its `axis`, `negative` for its other end, `mirrored`, the number of its `first` cell, its `size` in cells and the `row` of the image where they start. Each of `types` also has its `class`. `side_repeat`, `hue_shift` and `saturation_shift`: see above. `fade` is in repeats, and `layers` also has `stone` and `rock`. |

In this package `camera` has metres from the origin of the scene, in its axes. `position`, `rotation` and `sun.direction` are as in the system
file, with no `day_turn`.

**Limits**

- The shell of the clouds shows only its outer side. So a camera inside the air sees the haze and the sky, but no clouds.
- Near a pole a turn around the axis does not make it day: the sun can stay low or under the horizon there.
- `planet_package_check.py` checks the packages of whole bodies only.

**Compared with the game** (WOR-4737). Two areas 10 km wide with a point each 5 m: Daymar at -5.18, -5.67 and microTech at 36.21, -146.98. Method: a Cycles render with the camera and
the sun of a GPU frame 1 km above the ground, against the depth and the colour buffer of that frame, on the pixels that are ground in both.

| Distance from the camera | Distance error, median of the absolute value: Daymar / microTech | Colour error, median, of 255: Daymar / microTech |
| --- | --- | --- |
| under 1.5 km | 0.21 / 0.25 m | 1.7 / 0.9 |
| 1.5 to 3 km | 0.4 to 1.1 / 0.4 to 0.8 m | 1.3 to 1.7 / 0.9 to 1.0 |
| 3 to 10 km | 2.2 to 6.1 / 1.9 to 4.0 m | 1.2 to 1.6 / 1.2 to 1.8 |
| over 10 km | 18 / 35 to 53 m | 1.1 / 1.0 |

- The colour is the square root of the linear value, as in the buffer of the game. The mean colour of each distance is equal within 0.013 (linear).
- At the edges of the bedrock the colour can be that of the other side. So the mean error on microTech is 5 to 17 of 255.
- The lit ground of microTech is 15 to 25 % too bright near the camera. The game has shadows of trees and rocks there and air in front of it; how much comes from what is not measured. On Daymar it is 0 to 11 % off.
- In views from 1 km, 10 km, a quarter of the radius and 1.5 radii above the ground no edge of the area, of a ring or of the smooth rest shows.

### Objects of an area

`--objects rocks,trees,plants` adds the objects of the game to the package of an area (WOR-4760). It takes one or more of the three words.
Without it, the package is the one of the chapter above. A body whose ground or object rules are not known is an error.

- `rocks` also has the kind that is no rock and does not grow: icebergs, piles of snow and junk. They are an object of their own in the scene.
- Each object stands where the game has it, with its size and turn. There is no random scatter and no setting for the density.
- The game stops drawing small plants and stones far from the camera. The package keeps them at every distance, far away as
  the simplest model that the game has for them ([Simpler models far away](#simpler-models-far-away)).
- `--ground-cover-width <km>` is the width of the square in the middle of the area that has ground cover: grass, small stones and saplings. This layer
  is by far the densest. Without the option it is as wide as the area, and 0 leaves the layer out. The switches count for both layers.
- **Limits.** At most 5 million objects, and the ground cover at most 50 km wide. Over the limit the command writes nothing. It says
  the largest width that fits, and the largest ground cover that fits in the area as it is, unless the large objects alone seem too many. The count stops at the limit, so it does not say how many objects there are. It never leaves out a part of the objects.
  `plan_objects` in `crates/starbreaker-3d/src/planet/objects/plan.rs` counts them and has the limits. The app has the same three switches and the same width, and shows what this function says.

**Package.** The models and their simpler levels are a package of their own in the folder of the area: `Packages/<area>/models_LOD0_TEX0/`, with each texture at the full size of the game: the shader cuts the leaves of a plant at the alpha of a texture, and a smaller one makes a far tree a smooth blob (WOR-5028; before, a quarter of the size, in `models_LOD0_TEX2`). Its files in `Data/` are those of
each static object. `scene.blend` links the models from there ([Placed objects](#placed-objects)). The points are in metres from the origin of the scene,
and the object has the turn from the axes of the body to `area.axes`.

**Haze** (WOR-4804). With the camera inside the air, an object has the same air in front of it as the ground at that place. The haze is in the materials of the
models, because they are in another file. The modifier gives each instance two attributes, in the axes of the scene, from the object `<body> Air`:

| Attribute of the instance | Meaning |
| --- | --- |
| `starbreaker_air_center` | The centre of the body, in Blender units. |
| `starbreaker_to_sun` | The direction to the sun. It follows the sun lamp. |

The group `SB Air In Front Of Object` reads them. A camera ray sees a second copy of the surface (`Behind Air`): what it gives back times what the air lets
through, plus the light of the air. All other rays see the surface as it was. Without the attributes, as when you open the file of the models itself, there is no
haze. A copy of a model that you place by hand has none either.

- The light of the sky and the sunlight that the air has dimmed are not in these materials: the shell gives both, see [From inside the air](#air).
- Each material with haze has the Cycles setting `emission_sampling` `NONE`, as the ground. So an object that gives light itself is no lamp for Cycles.
- The light through a leaf is a shader beside that surface. It has a second copy for the camera too (`Light Behind Air`), dimmed by the same air.
- Grass (a graph with the output `grass`) is lit by its normal alone, as in the game. Cycles gives a shader only the light from the side of the face to which its
  normal leans. So the surface takes the light on the side of the viewer, and a Translucent BSDF (`Light On The Other Side`) the light on the other side (WOR-4993).
  The one to which the normal does not lean has the normal along the blade and the share `1 - |cos|` of the colour (`cos`: between the normal and the face). Under an
  even sky that is all the light of the game. From the sun a blade can differ, but the mean over all directions is right. The Cycles setting
  `use_bump_map_correction` is off. Of the other materials, only the boxes with pictures of far trees have both, and the cards of far trees, with other shares.
- A material that needs its distance from the camera, such as a leaf whose crevices get darker over the first 10 m, multiplies the distance in Blender by
  `blender_meters_per_unit` (node `Metres`, WOR-4914). So it is right in `scene.blend`, but not when you open the file of the models itself, which is in metres.
- A glass pane only gets darker: the light from behind it has the haze already. A material that the exporter cannot translate has no haze.

**The record `objects`** (in `planet`; only with `--objects`)

| Field | Meaning |
| --- | --- |
| `kinds` | The number of objects for each chosen kind: `Rocks`, `Trees`, `Plants`, `Other Objects`. The object in the scene is `<body> <kind>`, and a kind with 0 has none. |
| `ground_cover_width` | Width of the square with ground cover, in metres. `null`: there is no ground cover. |
| `models_file` | The `.blend` with the models, from the export root. `null`: no object stands in the area. |
| `models` | For each model, in the order of the numbers `starbreaker_model`: `geometry` and `material` as the game's preset has them, `cover` (the material that lies on it), `objects`, how many show it, and `levels`: its simpler models, each with `geometry` and `from`, where it starts in metres for size 1 and zoom 1. |

**Not in the package**

- Objects along rivers, and on cliffs and river banks: they need the rivers in the ground.
- Plants and minerals that players harvest, creatures, and decals.

**Not compared with the game:** coasts, the areas that keep objects away (around outposts) and ice, on bodies of tech `V4` also models with a random lean, and on those of tech `V5` also rocks in snow. They follow the
game's program. The objects of one forest and of one steep snow slope on microTech were compared one by one (WOR-4746, WOR-4831),
and so were those of one place on Nyx I (WOR-4841, WOR-4844).

### Refused bodies

The command writes nothing and says why when:

- the body is a gas giant that names no cloud map or no tint gradient;
- its sea has another shader than the two in [Sea](#sea), or water with the shader flag `%ALLOW_NON_WATER_OPTICS`: that rule is not known;
- the folder of its star system has no sky, or not exactly one star, or does not place the body one time
  (`ellis3` in LIVE 4.x: its folder has the body only). The exporter makes up no light.

### Known differences from the game

Compared in WOR-4651 (Daymar, microTech) and WOR-4666 (Crusader) with the game's far view, same camera and same light.

- microTech: the snow has no grey pattern and is about 6 % too bright (linear). The game's table at run time has
  two flat greys that are not in the near table; their source is not known. With the game's own table the
  mean colour of the disc is equal to 0.1 %.
- The lit surface is 2 to 5 % brighter than in the game, most in blue: Blender and the game treat the reflection of a fully
  rough surface in another way. Without the reflection the light in Blender is equal to albedo × sun × cosine within 0.1 % where the cosine is above 0.4.
  The game itself is up to 2 % away from that product, also above 0.4: red is a little lower and blue a little higher.
- At the edge of night the game is darker than the cosine rule in a band of about 5°: 0.66 of it at a cosine of 0.04, 0.94 at 0.15.
  The cause is not known.
- Crusader: the mean colour of the disc is equal within 0.3 %. The pattern is up to 1.3 pixels off near the rim of a disc of 690 pixels,
  because the game's sphere has 2112 flat triangles and ours is rounder.
- The clouds of a gas giant are a layer of their own, see [Clouds](#clouds). They were not in this comparison.
  `pyro5` has the same rule but was not compared with a capture.
- Some bodies are nearer to their star than the first point of its curve (`nyx1`, `pyro1`, `pyro2`). They get the brightness of that
  point. The game does that too on `nyx1`, 90 km over the ground (WOR-5001); `pyro1` and `pyro2` were not captured. `sun.curve_covers_distance` is `false`.
- The lights of the cities on the night side are in the near view of the game only, and are not exported.

The low fog, by the shaders and buffers of the game (WOR-5027, WOR-5030):

- The 12 steps against a fine sum (WOR-5092), calculated by the same rule outside Blender, in red, green and blue, with the sun 30° high. Each cell is the mean, the worst view, and the share of the views that are more than 5 % off:

  | Fog | Body | Before the steps had a limit | Now |
  |---|---|---|---|
  | Flat, full amount | `stanton1` | 7.2 %, 78 %, 17 % | 0.5 %, 3.1 %, 0 % |
  | Flat, full amount | the other 13 without `nyx1` | 0.3 to 4.1 %, 39 %, 0 to 25 % | 0.1 to 0.8 %, 8.9 %, 0 to 3.2 % |
  | Flat, the most that the sun leaves by day | `nyx1` | 18 %, 89 %, 48 % | 0.2 %, 5.2 %, 0.4 % |
  | Map, full amount | `stanton1`, `stanton1b`, `stanton3`, `stanton4`, `pyro1`, `pyro4` | 0.5 to 2.6 %, 120 %, 0.9 to 12 % | 0.4 to 1.4 %, 12 %, 0.1 to 2.6 % |
  | Map, by day | `nyx1` | 1.3 %, 140 %, 3.6 % | 0.4 %, 7.4 %, 0.1 % |
  | Map, full amount (only at night) | `nyx1` | 8.1 %, 191 %, 29 % | 0.4 %, 36 %, 0.4 % |

  Flat: 83 views from the ground to 300 m over the fog, 33 of them near the horizon of the body. Map: about 1300 views (300 on `nyx1` by day) from random places, 10° down to straight up, from the ground to 300 m over the fog. Most views that are still
  more than 5 % off look steeply up. Just under the top, 0.3 to 20° up, where the slope of the top counts most, at most 0.3 % of the views are more than 5 % off on any body. With its full fog as flat fog, three views in red along the ground of `nyx1` are up to
  83 % too bright. Their light is less than 1/5000 of the brightest. The nodes themselves were compared with the sum for `nyx1` and `stanton1` in 40 views each, and in 18 views each
  with a top that slopes up all along the way, as steep as the steepest place in the map: 0.46 for `nyx1`, 0.21 for `stanton4` and 0.16 for `stanton1`. All are within 5 %. With 0.2, which its map does not have, `stanton1` is up to 10 % off.
- Against a frame of microTech 500 m over its ground air, on the ground 10 km away and more: the fog changes the light × 0.910 / 0.894 / 0.906 (red, green, blue), and in the game × 0.917 / 0.900 / 0.919.
  That ground is 4 to 8 % too bright with the fog, and 17 to 19 % without it. The sky 1 to 4° over the horizon is 1 to 5 % too bright, and 4 to 13 % without it.
- `stanton3` can have no package of an area yet, because its ground has the hemisphere mapping. So no package has its fog.
- On `nyx1` the game has another rule for the light of the sky on the ground (`ExtendedLightPass`). The package has its part for the fog. A frame of the game gives the same light for a clear place: 0.995 to 0.997 of it. No frame has a place under fog, so that part is
  the shader of the game and not proven by a picture. The parts for the clouds and the rain are not in the package: with the clouds on, the rays see them.
- `planet.display.light_on_ground` does not have the fog, nor the shadow of the clouds.

The sea of ice, compared in WOR-4665 with the colour buffer of a GPU frame of microTech near the planet, same camera. All colours are linear:

- 97.0 % of the pixels of the disc are sea or land as in the game. The others are at the shores: the game adds the height of its local ground tiles,
  and the package does not have them.
- On the sea the mean difference to the game is 0.028 for each colour channel, and 0.160 without the sea. The bare ice covers 4.1 % of the sea, in the game 4.7 %.
- The land in that frame has more colours than the far view that the package shows. The sea does not change it.
- The other three frozen seas have the same rule and were not compared with a capture.
- It is not known at which distance the game streams a larger level of the mask in. With it the sea has more bare ice than the package shows.

The sea of water, compared in WOR-4697 and WOR-4724 with one GPU frame of Hurston (`stanton1`), 2,000 km above the ground, same camera and same sun.
All values are linear. Each number has its method:

- The rule. Method: the rule in numpy, with the sun and the air of the frame, against the colour buffer of the game before and after its sea.
  The mean error is at most 0.000022 for each channel; the water itself gives 0.0001 to 0.0007 there after the air, the air about 0.1.
  The sun is behind the camera there: phase / 0.3 is only 0.07 to 0.11.
- The colour of the water. Method: the colour fitted to the frame against the rule, by depth. With the depth of the game's own tiles it is right within 0.001
  for each channel from 10 m down. The package has the height map only, which is 25 m deeper (median). So its red is up to 0.004 too high in water 10 to 300 m
  deep: at 150 to 200 m it is 0.0468, in the game 0.0430.
- The place. Method: the exported height map at each sea pixel of the frame. 97.6 % of them are sea in the package. The others are at the shores, as for the ice.
- The light of the water. Method: Blender render (Cycles, 64 samples) of the package with no air and no sky, against the rule in numpy with the sun of the frame.
  The mean is 0.1 to 0.3 % too bright for each channel, on the 26,988 pixels in clear sun that are more than two pixels from the shore. Both sides use the
  exported height map, so this shows that the nodes follow the rule. It does not show the error of the colour from the depth, above. Without the
  water the ground of the sea was there, 30 times too bright in red and 80 times in blue. At the shore a pixel mixes water and bright land, so there the package depends on the exact shore.
- The picture with air. Method: Blender render of the package against the colour buffer, same pixels. The mean difference is 0.035, 0.027 and 0.018 in red, green and blue, and
  0.051, 0.033 and 0.022 without the water. The clouds of the game are in it: they shade 41 % of the lit sea in that frame, and the package had none when this was measured.
- The glint. **Not** compared with the game: the mirror point is not in the frame, and the glint is under 0.00001 there. Method: Blender render of a body that is all
  water, with no air, against the rule in numpy. The light of the whole glint is right within 3 % with the sun 0 to 100 degrees from the viewer, and 15 % too bright at 130 degrees. Its
  middle is up to 1.8 times brighter and its edge smaller: the game makes the lobe wider for the size of the sun, and in Blender the lamp has that size.
- The water seen nearer to the sun. **Not** compared with the game. Method: the same renders against the rule in numpy, where the glint is under 2 % of the water. The
  package is 0.2 to 0.4 % too dark with the sun 0, 60 and 100 degrees from the viewer (phase / 0.3 from 0.07 to 0.31). At 130 degrees (0.53 to 0.67), where the
  glint is under 10 %, it is 0.8 to 2.3 % too dark. At 150 degrees the glint covers all the water, so there is no number.
- EEVEE. Method: both engines, same package and camera. The dark parts, most of them water, are 3 % darker than in Cycles without the air and 2 % brighter with it.

Not proven for a sea of water:

- The water seen against the sun. The frame proves the phase / 0.3 from 0.07 to 0.11, with the sun behind the camera. The rest, up to 1.06, comes from the shader
  source only (`WaterOptics`, `INSCATTERING_K` = 0.6). The renders above prove that the nodes follow the rule there, not that the game does.
- The second colour. The shader can mix in `WaterSecondaryColor` and `WaterSecondaryShorelineTintColor` with a weight from the ocean tiles. The weight was 0 on
  Hurston. Only `nyx1` sets these colours; the package does not use them.
- Water under about 10 m, where the ground shows through. The package shows the colour of the shore there. On Hurston 1 % of the sea is less than 5 m deep.
- The density of the water, which sets that limit of 10 m. The package leaves it out. The shader takes the larger of `WaterFogDensityOverride` of the material and the
  density of the ocean tile. Hurston has the override 25. It is 0 on `stanton4b`, `pyro2`, `pyro3`, `pyro4`, `pyro5d`, `pyro5e` and `ellis3`: there the density of the
  tile decides, and nobody has read it. So the 10 m are an assumption for these seven, and the ground can show through deeper water.
- The other bodies have the same rule and were not compared with a capture.

The air, compared in WOR-4664 with the game's near view of microTech, same camera and same light:

- The game's frame has clouds, which shade the ground and the air; the package had none when this was measured. With the sun high (cosine above 0.8)
  the disc is 3 % too bright in red and green and 8 % in blue, with the differences of the surface above in it. With the sun
  lower (cosine 0.2 to 0.8) it is 10 to 27 % too bright, most in blue.
- The rim on the sun side is up to 21 % too dark in red and up to 8 % too bright in blue, of which up to 9 % comes from an
  offset of a tenth of a pixel between the two cameras. Clouds explain most of it: with
  three free numbers for their shade the error of the rule in blue goes from 25 % to 9 %.
- The scale 6360 km / radius was read from the buffers of microTech and Hurston, and both have a radius of 1000 km. The rim of
  Crusader (7450 km) in a screenshot gets dark with the height as this scale says; a fixed factor of 6.36 is refuted there. Daymar was
  compared with a screenshot of unknown exposure, which cannot tell the scale.
- Crusader's disc is too pale with its clouds switched off.
- The numbers above were measured when light rays from the ground still met the shell of the air, which gave the ground a part of the light of the sky two
  times. WOR-4802 ended that. Method: Cycles renders (64 samples, half size) of the same view before and after. On the lit disc (cosine of the sun above 0.1, of the
  viewer above 0.2) the light goes down by 3.6, 4.0 and 2.2 % on microTech, 2.6, 3.0 and 3.1 % on Daymar and 1.0, 0.4 and 0.2 % on Hurston (red, green, blue).
- After that change and with the cloud layer in the light that the air scatters many times (WOR-4803), with the clouds in the package, the mean light of the lit disc against that of a
  GPU frame, same camera and same sun, is 1.07, 1.03 and 0.98 on microTech and 0.96, 1.00 and 1.01 on Hurston. Without that layer it was 1.06, 1.04 and 1.11, and 1.21, 1.14 and 1.08.
  The sea of Hurston alone is 1.03, 1.04 and 1.05 with it, before 1.18, 1.14 and 1.13 (WOR-4830). The frame of Daymar has no air. Against a screenshot with air, with the exposure that fits
  the mean, the mean error of its disc is 6.1 of 255, as before.
- EEVEE has no such rays: its picture did not change.
- Some bodies have switches whose effect is in the program of the game and is not known; the exporter does not apply them:
  `Radiometry.UseRadianceToLuminanceConversion` (`pyro2`).

Check a package with `blender_addon/scripts/planet_package_check.py`: move the export root, then open
`scene.blend` with `--factory-startup`. It compares the camera, the lamp and the images with `scene.json`, and
the ground colour of each pixel with the rule above.

## Star packages

`starbreaker planet export <star> <output> [--p4k <Data.p4k>]` writes the package of the star of a system
(WOR-4670). `<star>` is the id of the star in `starbreaker planet list`, for example `stantonstar`. The files,
the units, the frame of `scene.json`, the world and the lens and clip range of the camera are as in
[Planet packages](#planet-packages), with these differences:

- `assembly_kind` is `"star"`, and the record is `star`, not `planet`.
- `scene.blend` has the star and a camera. There is no lamp: the surface of the star gives the light.
- The camera looks at the star from the −Y side of the system. That is a choice: a star has no day side.
- The only image beside the sky is that of the material, when it names one: `Data/<image>.exr`, linear.

| Field | Meaning |
| --- | --- |
| `id`, `system`, `container` | Name of the star, name of its system, path of its container. |
| `entity` | Name of the entity with the `SunLightComponentParams`. |
| `radius`, `blender_meters_per_unit` | Radius in metres; metres in one unit of `scene.blend` (1000). |
| `position`, `rotation` | Centre and rotation (quaternion `w, x, y, z`) in the star system. |
| `surface.material`, `surface.shader` | The material of the disc and its shader. |
| `surface.diffuse` | `Diffuse` of the material, linear as written. |
| `surface.surface_color`, `surface.surface_intensity` | `surfaceColor` as linear RGB, and `surfaceIntensity`. |
| `surface.glow_factor` | 1, or 2 when the material has an image: the engine's rule for each `Illum` material. |
| `surface.light` | The product of the four values above: the light of the disc without the image. |
| `surface.image` | `null`, or `source`, `image` (the exported file), `matrix` and `moves_in_game`. |
| `camera` | As for a planet. |

### Light of the disc

The game draws the disc as one sphere that only gives light, the same in each direction, so the edge is not darker:

`light = diffuse × image × surface_color × surface_intensity × glow_factor`

A direction `n` from the centre, in the axes of the star, reads the image at `u = 0.5 + atan2(n.y, n.x) / π` and
`v = 0.5 - asin(n.z) / π`, with `v` from the top row: the image goes round the star two times. The place on the image is
then `u × matrix[0] + v × matrix[1] + matrix[2]`. The image repeats and has linear filtering.

- Stanton (GPU frame): 18 × (1, 0.905, 0.807), equal to the frame to the precision of its render target. No image.
- Nyx (GPU frame): 36 × the noise image. Rendered from the camera of the frame, the mean colour is equal within 1.1 %,
  and the pattern has the same place, size and direction (correlation 0.99 when both are blurred by 4 pixels; the
  render target of the game has steps of 0.5 to 1 there).
- The discs of both have the same outline as in the game to one pixel of a radius of 325.
- Pyro has no image and follows the same rule. It was not compared with a capture.
- `surfaceColor` is white on all three stars, so no frame shows its effect.

This light is what a camera sees on the disc. It is not the light that a planet gets: that is the curve
`intensity1` … `intensity4` of the star, which a planet package has in its lamp.

### Known differences from the game

- There is no glow around the disc for a camera in space. No pass of the game draws one there: next to the disc its picture has only the sky. What
  a player sees there is the bloom and the lens flare that the game's camera adds at the end. Use the Glare node of the
  compositor for such a look. In the air of a body there is a glow, see [Air](#air).
- The containers of the stars also place `large_solar_haze` particles. The frames, taken 2.2e9 m and 1.2e10 m from
  Stanton and 1.16e9 m from Nyx, do not draw them, so they are not exported.
- The game moves the image of Nyx slowly with time. The package has it as at the game time 0; `moves_in_game` is `true`.
- The default display of Blender shows the disc white or almost white, because its light is 6 to 36 times white. The
  game darkens its picture by its automatic exposure; lower the exposure of the scene to see the colour.

The command writes nothing and says why when the material of the star is not such a material (another shader, a flag, a
`Glow` value, another texture slot, or no linked glow): no capture shows how the game draws it.

Check a package with `blender_addon/scripts/planet_package_check.py`, as for a planet.

## Character build

`starbreaker character build <export root> --package <name> [--chf <file> | --gender male|female] [--wear <class>...] [--outfit] [--attach <port>=<class>...] [--choices file|selected|all] [--style <id>...] [--texture-mip N] [--p4k <path>] [--json]`
makes a character package, dressed in armour pieces and carrying items on
its carry ports, in an export root that other programs share
(`character/build.rs`, `character/catalogue.rs`, `character/carry.rs`,
`character/carry_build.rs`, `character/item_catalogue.rs`, `cli/src/character.rs`).

**Export.** Always a Blender package at LOD0 with shader graphs
(`character::build::build_options`); there are no options to turn these
off, so later steps (face and body controls) find each material translated
and the head at the level its shape data has. The source is the `.chf`, or
with `--gender` the game's default file of that gender
(`Data\Libs\CharacterCustomizer\masculinedefault.chf` / `femininedefault.chf`).
The package is `Packages/<name>_LOD0_TEX<mip>/`, with each `_` of `<name>`
as a space (the rule of every decomposed package: `--package=default_female`
gives `Packages/default female_LOD0_TEX0/`); its own meshes and materials
are in `Data/Characters/<id>/`, where `<id>` is the name in lower case with
each character outside `[a-z0-9_-]` as `_`. A package name may use ASCII
letters, digits, `_` and `-` only.

**Files.**
- One lock for each export root: the file `.starbreaker-export.lock` at the
  root, held with an OS file lock while a call reads the build records and
  writes files. A second call waits for it. A call that makes a package holds
  it for the whole call. A call for a package that exists (an outfit swap,
  `--wear` / `--attach` / `--outfit`) releases it while it exports, and takes it
  again to check the records once more and write its missing files: outfit
  swaps of one export root export in parallel (WOR-1918), and give the files
  that the same swaps one after the other give.
- A file that exists is never written again, except a material sidecar
  (`*.materials.json`) whose JSON differs from the one this export makes: it
  names the graph files of the exporter that wrote it, and a reader refuses
  a graph of another contract (WOR-2100). The sidecar also names its
  package's `palettes.json` (`palette_contract.shared_manifest`), so an
  export of another package to the same root rewrites each shared sidecar it
  touches and the last writer's package wins; the add-on does not read that
  field. A missing file is written to a
  temporary name (`.<name>.<pid>.<n>.tmp`) in its folder and then renamed.
- The character folder's `character_build.json` is written first: it claims
  the folder before its meshes. Then the assets, then the package manifests,
  `scene.json` last. A package with a `scene.json` is complete; a call for a
  package without one writes the files that are missing.

**Build record.** `root_entity.character.build` in `scene.json`, and the
same object in `Data/Characters/<id>/character_build.json`:

| Field | Meaning |
|---|---|
| `version` | Record version (1). A step that changes what a build exports raises it. |
| `source.kind` | `chf` (a user's file, or a file the app changed) or `default` (the game's default file of a gender, unchanged) |
| `source.file` | The file as given: a path on disk, or the path inside `Data.p4k`. The app's "Export to Blender" of an edited face writes the edited bytes as `Data/Characters/<id>/source.chf` (absolute path, kind `chf`), so `character build --chf <source.file>` builds the same character (WOR-1717). |
| `source.sha256` | SHA-256 of the file bytes. This, not `file`, identifies the character. |
| `gender` | `Male` or `Female`, from the file |
| `shader_graphs`, `lod_level`, `texture_mip` | The export options |
| `archive_build_id` | The game build of `Data.p4k` (`build_manifest.id`, or a hash of the archive directory) |
| `choices` | The choice set: `{"set": "file"}` (the default), `{"set": "selected", "styles": [...]}` or `{"set": "all"}`. A record with no `choices` (made before WOR-1671) reads as the default. |
| `shader_graph_build` | The graph versions of the exporter (contract, variant, translator, select; one opaque string). A record with none (made before WOR-2117) reads as empty. |
| `exporter_source` | The exporter's source digest, the same value as the export stamp's `exporter.source_sha256`. It changes with every exporter source change, so a fix that changes a mesh or a material without a graph version raise still makes old packages stale. A record with none (made before WOR-2412) reads as empty. |

A call for a package whose `scene.json` exists compares the records. Equal
(the source path may differ), no `--wear` and no `--attach`: the call exports nothing and
writes nothing.
Different only in `shader_graph_build`, `exporter_source` and/or
`archive_build_id` (an exporter of another shader graph contract or of other
source made it, so its materials may name graph files that a reader refuses, or
its meshes and sidecars may be out of date; or it was made from another game
build, WOR-2625): the package is stale. The call exports it again as a new build does (`created`
is true; `character serve` answers `needs_export`), writes the missing
assets and sidecars that differ, and writes the package manifests and both
records over the old ones (WOR-2117, WOR-2412). The outfit fast path
(`--wear` on a package that exists) applies to a current package only; a
stale package gets this full export instead.
The `Data/` sidecars are shared by every package and swap of an export root,
and a full export rewrites only the sidecars of the items in its request. So
`character build` writes each material sidecar with a top-level
`exporter_source` (the same value as the record's). The outfit fast path
counts a sidecar with no `exporter_source`, or another one, as missing and
takes the full export, which writes the sidecar again (WOR-2417). The same
rule makes a package whose `scene.json` names such a sidecar stale. Other
readers ignore the field.
Equal, but a file that `scene.json` names is not on disk (a `mesh_asset` or
`material_sidecar` at any depth, or a shader graph or texture a sidecar names;
a graph of another `contract_version` counts as missing): the package is stale
too and is exported again the same way. A graph file that exists is kept only
if it is of the exporter's contract (WOR-2117).
Not equal otherwise, or a `scene.json` with no record: the error `package_conflict`.
Packages whose names give one `<id>` (another texture mip, other letter
case) share the character folder, so the folder's record must be equal
too, `texture_mip`, `shader_graph_build`, `exporter_source` and `archive_build_id` aside (mesh files carry no mip; texture files do).
A character folder that exists with no `character_build.json` (an older
`chf` export made it) is a `package_conflict` too; a folder that a stopped
build left has its record, so the next call finishes it. The record covers the
package and the character folder only: shared `Data/` files that an export
from an older game build wrote are kept as they are.

**Face choices (`--choices`, `--style`).** The options of the face choices
(see `character.choices`) that the package holds besides the file's: `file`
(none, the default), `selected` (the option ids of `--style`, any case;
`hair_33`, `makeup_lips_02`) or `all` (each option of the character's sex).
The set is part of the build record: another set for an existing package is
a `package_conflict` (use another `--package`). An outfit swap of a package
exports its set again.

`starbreaker character choices [--chf <file> | --gender male|female] [--choices ...] [--style <id>...] [--p4k <path>]`
exports nothing: it prints the count and an estimate of the size of a set,
for a consumer to show before the export:
```json
{"schema": "starbreaker.character_choices", "version": 1, "ok": true,
 "estimate": {"set": {"set": "all"}, "written": 167, "bytes": 2435500000,
              "slots": [{"id": "HairSelect", "label": "Hair", "kind": "item", "options": 74, "written": 73, "bytes": 1273600000}]},
 "errors": []}
```
`written` counts the options besides the file's; `bytes` is their source size
in `Data.p4k` (item meshes with their head wear cuts, the images of their
`.mtl`, pattern images, DDS at full size), an estimate of the order of size:
the package writes PNG at the export's mip. On an error `ok` is false and
`errors` has `{code, message}` (exit 1).

**Armour (`--wear`).** Each class must be a piece of the catalogue (below);
another name is not worn (`not_worn`). The pieces go on the ports that accept
them, as `armour export --wear` places them (`character::wear`): an arms piece
needs an undersuit with an arms port, in the same request. The outfit is the
request's, not stored: the record does not name it.
- The package does not exist: it is made wearing the outfit.
- The package exists: the character is exported again in the outfit, and only
  its missing reusable assets (meshes, material sidecars, textures and shader
  graph files `Data/ShaderGraphs/<variant_key>.json` under `Data/`) are written.
  The package's own files (`scene.json`, `scene.blend`, ...) are not written
  again, so `scene.json` keeps the outfit it was made with. One exception: the
  tint palettes of new pieces are added to the package's `palettes.json`
  (records already there stay as they are), as the pieces' `palette_id` names
  them (WOR-1915). The other files that a swap adds to the package are the
  finished materials of its items (`item_<mesh>_<hash>.blend`, "Finished
  materials of an outfit" below, WOR-3856).
  The add-on applies the `outfit` of the result (`character/armour_scene.py`:
  items by `mesh_asset`, new bones, zones, covered objects). A swap to a piece that is not
  in the export root adds files only; no file that exists changes but
  `palettes.json`.
  When every asset of the new outfit is in the export root already (each
  mesh, material sidecar and the shader graphs and textures each sidecar
  names), the swap skips the export pass and computes only the `outfit` block,
  from the rig's skeleton and the existing files (`character::outfit_change`,
  WOR-1984), with the finished materials of its items: the same result, in about 8 s against 15 s for a swap that
  exports (WOR-3856, dev-profile CLI, `--texture-mip 4`, LIVE data). The block then names each file by
  its path on disk.
- `--outfit`: the `--wear` list is the whole outfit. An existing package is
  exported again in it (missing assets only, as above) also when there is no
  `--wear` (all armour taken off), so the result has its `outfit` block. Without
  it, a call with no `--wear` for an existing package exports nothing.

**Carry ports and items (`--attach`).** Every result lists the carry ports of
the dressed character (`ports[]`, below): the rows of the builder's section 5
(weapons and gear). All rules come from the port definitions in DataCore
(`character::carry`); no port name is in the code (C0 spike, WOR-1436, section 2):
- A port is a carry port when it hangs its item on a bone
  (`SItemPortDefAttachmentImplementationBone`) and either is a hand (flag
  `usegripdata`) or has no flag `invisible` / `uneditable` and accepts no
  armour or clothing type of the catalogue (a port that takes one, the backpack
  port, the helmet hook or a clothes port, is a slot of `slots[]`).
- A port with the flag `transferable` gives way to the port of the same name on
  an item worn below its owner, at any depth: with a backpack, the backpack's
  back ports and gadget port replace the core's; the core's and the legs'
  ports replace the undersuit's.
- The ports of a carried item (a rifle's sight) are not carry ports.
- A port whose bone the outfit does not have has a `reason`. The armature is
  the actor skeleton (the hands' weapon bones) with the bones of each skin; the
  port bones of a rigid owner (a backpack) are nodes of its own mesh.

`--attach <port>=<class>` puts an item on a carry port: `<port>` is the port's
`key` in `ports[]` (its `port_path` joined with `/`) or its port name when
one carry port has it; `<class>` is an entity class name (the item catalogue
lists them). The item goes on the port when the port has no `reason` and no
item, and the item fits: its `AttachDef.Type` with a sub-type the port lists
(an empty list takes any), its `AttachDef.Size` in `min_size`..`max_size`,
each `RequiredPortTags` tag on the item (`$tag` matches `tag`), and a
geometry. On a hand port (`hand`) the item also needs a grip for that hand, and
its mesh needs the grip's helper (see `rigid[]`: `hand`). Else the request is in `not_attached[]` with the cause. A carried
item is a rigid item of the outfit (`outfit.rigid[]`, see "Character
pieces"): one shared mesh, placed on the port bone. A request for an existing
package exports again, as `--wear` does. The item's own default loadout (a
rifle's magazine and sight) comes with it (`rigid[]`: `loadout`).

**Item catalogue.** Each call also makes sure that the export root has
`character_items.json` (same rules as the armour and clothes catalogue):

| Field | Meaning |
|---|---|
| `schema`, `version` | `starbreaker.character_items`, 3 (2: the carry ports of the clothes too; 3: `grips`) |
| `archive_build_id` | The game build |
| `types[]` | `{type, sub_types}`: each item type that a carry port of a catalogue piece (armour or clothes) accepts (hands left out: they accept almost any type), with the sub-types the ports list (empty: any) |
| `items[]` | `{class, record, display_name, type, sub_type, size, tags, grips}`: each main `EntityClassDefinition` of one of the `types`, with an English display name and a geometry; sorted by type and class. `grips`: the hands (`EHandMode`: `RightHand`, `LeftHand`) the item has a grip for (`SEntityComponentCarryableParams.gripData`); a hand port (`ports[]`: `hand_mode`) takes only an item with its hand here |

**Character catalogue.** Each call makes sure that the export root has
`character_catalogue.json` (under the lock, atomic write): kept when it has
the game build and version of the call, else made again from the game data.

| Field | Meaning |
|---|---|
| `schema`, `version` | `starbreaker.character_catalogue`, 4 (2: `mesh_assets`; 3: clothes, `category`; 4: shared display names take the class; a set needs two types) |
| `archive_build_id` | The game build (as in the build record) |
| `slot_words` | Type to its slot word (`Char_Armor_Arms`: `arms`) |
| `pieces[]` | `{class, record, display_name, type, category, sub_type, sexes, mesh_assets, rigid, set}`, sorted by type and class |

- A piece is a main `EntityClassDefinition` whose `AttachDef.Type` starts with
  `Char_Armor_` (the armour types of the game's item type enum; `category`
  `armour`) or `Char_Clothing_` (the clothing types; `category` `clothes`), with an
  English display name (`AttachDef.Localization.Name` in `global.ini`; the
  engine's reserved `@LOC_*` keys, such as `@LOC_PLACEHOLDER`, are no name, nor
  is a text with the item's own class name in it, such as
  "PLACEHOLDER - dmc_frontier_gloves_01_02_11") and a mesh for one sex or more.
- `sexes`: `Male`, `Female`, the sexes with a `.skin` for the piece. A piece
  with no `.skin` at all (most backpacks) is `rigid` and has the sexes for which
  it has a geometry (its gender node's or its root's: both, in practice).
- `slot_words`: for each type, of the words in more than half of the type's
  display names, the one whose share of the type's names less its share of the
  names of the other types of its category is largest. A type with no such word
  (the hats) has its type name less the category prefix (`hat`), for the slot
  label only. No word list is in the code.
- `set`: the display name less its first slot word ("FBL-8a Arms Righteous" is
  in set "FBL-8a Righteous"), when pieces of two types or more have that key
  (pieces of one type only, such as same-name undersuit copies, are no set,
  version 4); else
  `null`. Mostly helmets and undersuits have none: they have names of their
  own. Clothes have no set. Rule from the C0 spike (WOR-1436, section 3).
- `display_name`: when two pieces or more have one English name, each has its
  class name after it in brackets ("Beacon Undersuit (mannequin_undersuit)",
  "Beacon Undersuit (rsi_deckcrew_undersuit_01_01_01)"), so a menu tells them
  apart. A shop display's copy of an item, a no-draw or an AI-only variant has
  the item's own name. No DataCore field was found that marks such a copy
  (WOR-2372); whether to drop it is an open product decision (WOR-2369).
- `mesh_assets`: each sex of `sexes` to the export-root path of the mesh asset
  a `character build` writes for the piece (the `mesh_asset` of its `outfit`
  object), named by the same steps as the build: a garment at its shared piece
  path, a rigid item at its geometry file, the Blender LOD0 name. The case of a
  folder can differ from the file on disk: the writer gives a new file the case
  of the first file it stored in that folder. Compare paths in any case.
- The catalogue does not say which pieces are in the export root: a piece
  whose `mesh_assets` file for the character's sex is missing is not exported
  yet (the add-on marks it; wearing it writes the file).

**Result (`--json`).** One object on stdout, also for an error. The exit
code is 0 when `ok` is true, else 1. Logs go to stderr. Errors of the
argument parser itself (an unknown option, no `--package`) are not JSON:
they are usage errors with exit code 2.

| Field | Meaning |
|---|---|
| `schema` | `starbreaker.character_build` |
| `version` | Result form version (2: `outfit`, `worn` and `not_worn` filled; 3: `slots`; 4: `ports`, `attached`, `not_attached`; 5: `slots[].hidden_by`, clothes in the catalogue; `ports[].hand_mode` came later in 5 with no new version, WOR-1658: a result with no `hand_mode` is from an older program) |
| `ok` | No error |
| `export_root`, `package` | As given |
| `scene` | Export-root-relative path of `scene.json` (`null` on error) |
| `created` | This call made the package (false: it existed) |
| `build` | The build record (`null` on error) |
| `files.written`, `files.kept` | Export-root-relative paths written by this call, and those that existed (the catalogue included) |
| `outfit` | The `root_entity.character.outfit` block of this call's export (see Character pieces): each worn piece with its class, record, port, material and `covered_zones` (the zones that other pieces hide), the body's covered zones, the covered CHF ports, `head_covered` and `covered_objects` (the head items that are hidden). `null` when the call exported nothing. |
| `worn` | The classes of `outfit.pieces` and `outfit.rigid` |
| `attached[]` | `{port_path, class, name}`: each `--attach` item on its port (`name`: its display name) |
| `not_attached[]` | `{port, class, cause}`: each `--attach` request that is not met: no such carry port, a port with a reason or an item, an item that does not fit, or an item that did not load |
| `not_worn[]` | `{class, cause}` for each `--wear` piece that is not worn: not in the catalogue, no mesh for the sex, no free port that accepts it, or the piece did not load |
| `slots[]` | Each wear port of the dressed character, filled or empty, in tree order (the body's first): `{port_path, owner, types, display_name, hidden_by}`. `port_path` is as an outfit piece's (from the body down); `owner` the class of the item that has the port (empty: an item the `.chf` keeps, the body); `types` the item types it accepts (`AttachDef.Type`); `display_name` the English text of the port's `DisplayName` (`null`: none, or a reserved `@LOC_*` key such as the helmet hook's `@LOC_EMPTY`); `hidden_by` the class of a worn item whose `SCItemClothingParams.HiddenParts` names the port or a port above it (`null`: none). Nothing is worn on a hidden port: a `--wear` piece placed there is in `not_worn` ("its port is hidden by <class>"). An undersuit hides the body's clothes ports but the hat port (on the head); a helmet hides the hat port; some jackets hide the shirt port or the hat port. Also with no export (`outfit` `null`). The add-on's slot rows are the slots that accept a type of the catalogue; the piece whose `port_path` equals a slot's is on it. Empty on error. |
| `ports[]` | Each carry port of the dressed character (with the `--attach` items), in tree order: `{port, port_path, label, owner, owner_name, bone, owner_rigid, hand, hand_mode, types, min_size, max_size, required_tags, item, reason, pendulum}`. `label`: the port's `DisplayName` in `global.ini`, else the port name. `owner` / `owner_name`: the class and display name of the item with the port (empty: the body). `bone`: the port's bone (the hotspot anchor), a node of the owner's mesh when `owner_rigid`. `hand`: flag `usegripdata`. `hand_mode`: the hand of a hand port with no `reason` (`RightHand` / `LeftHand`, by its bone's side in the actor skeleton), else empty. `types`: `{type, sub_types}`. `item`: `{class, name}` or `null`. `reason`: why the port cannot be used, empty when it can. `pendulum`: the port helper's `SimulationParams` (a slung item's swing: mass, damping, cone angle, ...) or `null`. Also with no export. Empty on error. |
| `ports_given_back[]` | `{port_path, ports[]}` for each worn rigid item (not a carried one) that gives rows back when it comes off, in tree order: `port_path` the item's (as in `outfit.rigid[]`), `ports[]` the rows (in the form of `ports[]`, plus `index`) that the port list of the outfit without the item has and `ports[]` has not: the ports of the same name that its ports took over (`transferable`; a backpack's back ports give the core's back). Its own rows go. `index` is the row's place in the port list without the item: `ports[]` less the item's rows, with each given-back row inserted at its `index` in order, is that list. A rigid item is not in the armature, so no other row changes. The add-on takes such an item off with no call (WOR-1983). Added in version 5 with no new version: a result with no `ports_given_back` is from an older program, and the add-on then takes a row-owning item off with a call. Empty on error. |
| `errors[]` | `{code, message}`. Codes: `invalid_input`, `game_data`, `package_conflict`, `export_failed`, `io` |

The add-on accepts only the result version it was made for
(`character/cli_result.py`, `RESULT_VERSION`). A result of another version
is an error: use an add-on and a program of the same release.

### Character serve

`starbreaker character serve [--p4k <Data.p4k>]` (WOR-2002) keeps
`Data.p4k` and DataCore loaded (about 2 s of each `character build` call)
and answers `build` requests until its stdin ends. It runs them one at a
time (`cli/src/character_serve.rs`).

- **Request:** one JSON object per stdin line, `{"id": <any>, "args": [...]}`.
  `args` is a `character build` argument list from `build` on (no program
  name, no `character`), parsed by the same rules. A `--p4k` in it must name
  the file the process loaded.
- **Answer:** one JSON line per request on stdout: the `character build
  --json` result above (same `schema` and `version`), with the request's `id`.
  A line that is not a request is answered `invalid_input` (`id` null when it
  has none). The log goes to stderr.
- **Fast outfit changes only:** the answer is computed with no export
  (`CharacterRequest::fast_only`): an existing package with the same
  options, or an outfit change whose assets are all in the export root (the
  fast path above). Any other request (a new package, a piece whose files
  are not there yet) fails with the code `needs_export` and writes no package
  file. An outfit change that it answers writes what a swap adds to the package
  (the materials files of the items, new rows of `palettes.json`), under the
  lock of the export root and after the record is checked again. On
  `needs_export` the caller runs `character build` with the same arguments. An export
  in the `serve` process could not be cancelled, and a `character build`
  process can be.

The add-on sends each `character build` call (an outfit change, and since
WOR-2045 a new character: "New male", "New female", "Load .chf") to one kept
`serve` process and runs
`character build` on `needs_export`, or when the process does not start or
ends (`character/cli_server.py`). The process ends when Blender closes its
stdin. Time of one outfit change whose assets exist (dev-profile CLI,
`--texture-mip 4`, LIVE data, the take-off above): 0.97 s from `serve`
against 3.18 s from `character build`, the same result; the process starts
once in about 2 s. A `needs_export` answer takes about 0.1 s. A new
character whose package the root already holds (release CLI, LIVE data,
`default_male`, WOR-2045): 0.23 s from `serve` against 2.95 s from
`character build`; neither exports (`created: false`).

**App link (`app_link.json`, WOR-1674).** Not an export file. When the app
installs the add-on, it writes `app_link.json` into the add-on folder
(`app/src-tauri/src/addon_link.rs`): one JSON object with
`starbreaker_program` (the `starbreaker` CLI that the installer ships
beside the app as the Tauri sidecar `starbreaker-cli`, WOR-1748; from an
AppImage, a copy in the app's local data folder, because the AppImage's
own mount goes away when the app closes) and
`data_p4k` (the `Data.p4k` the app has open). A path
the app does not know is left out. The add-on copies each path into its
preference of the same name when that preference is empty and the path
names a file (`character/app_link.py`). A path the user set is never
replaced. A missing or unreadable file is ignored.

## Character clips

`starbreaker character clips --root <export root> --gender male|female [--clip <id>...] [--p4k <path>] [--json]`
(WOR-2076) writes the list of the player skeleton's body clips (poses and
animations) of a sex into an export root, and the clip asset of each `--clip`
(`character/clip_catalogue.rs`, `character/clip_asset.rs`,
`cli/src/character_clips.rs`). It exports no package: the add-on plays an asset on
the armature of a character package.

**Files.** Under the export root lock of `character build`, with the same
rules: a missing file is written to a temporary name and renamed.
- `character_clips_<gender>.json`, the catalogue (below): kept when it has the
  game build and version of the call, else made again from the game data (it
  is an index of the game data, as the armour catalogue).
- `Data/<id without extension>.clip.json` for each `--clip` (the `id` of a
  catalogue clip, any case; the path has the catalogue's lower-case id): a
  shared asset, written when missing and never again. An id the catalogue
  lacks is the error `invalid_input` naming it, and no asset is written.
  The asset does not record the game build: after a game patch an asset
  already on disk is used as it is, like the rest of `Data/`. Delete it (or
  use a new export root) to take the patched clip.

**Catalogue.** The list is the engine's own: the skeleton is the one the
player actor (`Player`) spawns on for the sex (its geometry's gender node,
`bhm_skeleton_v7.chr` / `bhf_skeleton_v2.chr`), and its `.chrparams` is the
file beside it with the same stem (an error when missing). Its
`<AnimationList>` names the clips:
- each `$TracksDatabase` path, wildcards expanded over the archive, is a
  `.dba` whose metadata lists clips (read without decoding a keyframe);
- each wildcard entry (`<Animation name="*" path="*/*.caf"/>`, under the
  `#filepath` in effect) whose expansion names `.caf` files gives those
  loose clips (their `IvoAnimInfo` header is read). Rules for other kinds
  (`.aim`, `.bspace`, `.comb`) give nothing.
- Wildcards as the engine reads them: a path component that is `*` matches
  any number of folders, none included (`dir/*/*.dba` is each `.dba` under
  `dir` at any depth); elsewhere `*` is any run of characters and `?` one,
  within a component. Any case.

| Field | Meaning |
|---|---|
| `version` | Catalogue form version (1) |
| `gender` | `male` or `female` |
| `archive_build_id` | The game build (as in the build record); with `version`, what makes the file current |
| `skeleton`, `chrparams` | Engine paths of the skeleton `.chr` and its `.chrparams` |
| `clips[]` | `{id, name, group, source, fps, frames, additive}`, sorted by `group`, then `name` |

- `id`: the clip path as the `.dba` metadata names it, in lower case
  (`animations/characters/human/male_v7/emotes/emote_wave_x.caf`); for a loose
  `.caf`, its archive path in lower case, without `Data/`. Unique: a clip in two
  `.dba` files is the first (in path order), and a loose `.caf` whose id is a
  `.dba` clip is that clip.
- `name`: the file stem of `id`. `group`: the stem of the source `.dba`, or the
  folder of a loose `.caf`. `source`: the engine path of the `.dba` or `.caf`.
- `fps`, `frames`: from the clip header (`frames` = its end frame + 1).
- `additive`: bit 0 of the clip header's flags: the clip is a difference to
  layer on a pose, not a pose. Read from the data, never from the name (the
  animators' `_add` suffix mostly agrees; the evidence is in
  `animation/anim_info.rs`).

LIVE 4.x: 38 558 clips for male (106 `.dba` files, 33 221 loose `.caf`),
20 943 for female; about 10-15 s per catalogue with the dev-profile CLI
(the loose `.caf` headers are most of it); a call that keeps it and writes a
pose and an emote asset takes about 2.5 s.

**Clip asset** (`Data/<id without extension>.clip.json`):
```json
{"version": 1, "id": "...", "name": "...", "fps": 30, "frames": 61, "duration": 2.0,
 "additive": false,
 "bones": [{"bone": "Hips",
            "rotation": {"times": [0.0, 0.033], "values": [[1.0, 0.0, 0.0, 0.0], [1.0, 0.0, 0.0, 0.0]]},
            "translation": {"times": [0.0], "values": [[0.0, 0.0, 1.0]]}}]}
```
- `duration`: (`frames` - 1) / `fps`, seconds; `times` are seconds too.
- `bones[]`: one track per bone of the player skeleton that the clip
  animates, by the skeleton's bone name (`animation::shared_clip`). Values are
  bone-local (parent-relative) in the skeleton's frame, as the shared clip
  model holds them: `rotation` quaternions `[w, x, y, z]`, `translation`
  `[x, y, z]` metres. `rotation` or `translation` may be absent.
- The add-on converts a track to pose space with the armature's own rest:
  for a bone with rest local `R = parent.matrix_local^-1 @ bone.matrix_local`
  (identity parent for a root), `pose_rot = R_rot^-1 * L_rot`,
  `pose_loc = R_rot^-1 * (L_t - R_t)` (the math of
  `pipeline/blend_assembly/rig.rs::bone_curves`). The Blender frame of time
  `t` is `scene.frame_start + t * scene_fps`.

**Result (`--json`).** One object on stdout, also for an error (exit 1),
in the envelope of the other `character` commands:

| Field | Meaning |
|---|---|
| `schema`, `version` | `starbreaker.character_clips`, 1 |
| `ok` | No error |
| `catalogue` | Export-root-relative path of the catalogue (`null` on error) |
| `clips` | Catalogue `id` to the export-root-relative path of its asset (forward slashes), for each `--clip` |
| `files.written`, `files.kept` | Export-root-relative paths written by this call, and those that existed (the catalogue included) |
| `errors[]` | `{code, message}`. Codes: `invalid_input`, `game_data`, `export_failed`, `io` |

## Character pieces

A character package (`character/package.rs`; `armour export --kind package`,
`chf to-package` and `character build`) has `assembly_kind: "character"` (both
the `.blend` and the GLB form). Its Blender form is made so that the add-on can
change the outfit in an open scene without a new export (plan C.2, step C1):

- **The body and each garment are shared pieces.** Their mesh keeps the shape
  of its file for every character, so it is written once, at
  `Data/Characters/Pieces/<folder>/<file>_LOD0.blend` (`<folder>` is the last
  folder of the source `.skin`; folder and file name are unique over the
  character `.skin` files of the game). A later export to the same root reuses
  it. The material stays per record (the `.mtl` the item names; the body's is
  the character's own, as above). The head, the eyes, the teeth and the CHF
  head items (hair, brows, ...) are this character's own and stay at
  `Data/Characters/<name>/`.
- **All zones are written.** A piece keeps the submeshes that other worn
  items cover. Each face of a piece has the face-domain `INT` attribute
  `starbreaker_zone`: the clothing zone hash of its submesh (FNV-1a-32 of the
  upper-case `EMeshChunks` name with its NUL, `character::clothing::zone_hash`;
  the `u32` stored as the same bits), or 0 when the file names no zone. A mesh
  with no zone has no attribute.
- **The head is always written.** Also below a helmet that hides
  `Head_ItemPort`: the head mesh, its blendshapes, the eyes, the teeth and the
  head items. `character.outfit` says what is covered.

`root_entity.character.outfit`:

| Field | Meaning |
|---|---|
| `body` | `{object, record, port, material, source_geometry, geometry, covered_zones}` or `null` |
| `pieces[]` | One worn garment: `{object, class, record, port, port_path, type, material, source_geometry, geometry, covered_zones, head_tags, hidden_ports}` |
| `rigid[]` | One rigid item on a bone port (a backpack, a carried item): `{object, class, record, port, port_path, type, owner, owner_rigid, bone, item_helper, source_geometry, bone_to_item, pendulum, hand, carry_style, loadout, head_tags, hidden_ports}`, and its package child's placement `{parent_entity_name, parent_node_name, local_transform_sc, source_transform_basis}` (below) |
| `covered_ports` | CHF ports (lower case) that a garment hides (`HiddenParts`), with each port below them |
| `head_covered` | The head's port is covered |
| `covered_objects` | Object names (the root, its parts) that the covered ports hide, and the head item meshes that the worn head wear does not draw (below) |
| `bones[]` | Each bone the worn parts add to the character's skeleton (cloth, strap and port bones), parents first: `{name, parent, head, rotation, length}`, the rest that `scene.blend`'s armature has for it (bind pose, armature space, metres; `rotation` is three columns in Blender's layout, the bone points along the second; `parent` a bone name or `null`). When several worn parts have a bone of one name at different places (a port helper of the undersuit and of the core over it), the part deepest in the item tree gives it, as the engine finds a port's helper on the item that owns the port (WOR-2119). A swap writes no `scene.blend`, so the add-on adds the bones its armature lacks, and puts a bone it has at another rest at this one. |

**Finished materials of an outfit** (WOR-3856, `pipeline::blend_assembly::item_materials`).
A swap writes no `scene.blend`, so the materials of its items are in small files
of their own. Each `pieces[]`, `rigid[]` and `loadout[]` entry whose object is in
the package has `finished`:

| Field | Meaning |
|---|---|
| `materials_file` | `Packages/<package>/item_<mesh>_<hash>.blend`: finished materials, their node groups and images, and the meshes of `relief_meshes`, nothing else. It is next to `scene.blend`, so its image paths are the same. `<hash>` is the start of the SHA-256 of the file's bytes: a file never changes, and a swap that needs it writes it again when its bytes are others (a damaged file). `null`: no material of the item is finished |
| `material_slots` | For each mesh object of `mesh_asset`, by its name in that file: one material name for each slot, in slot order. A raised sheet has the name of its copy (see below). `null`: the exporter could not finish the slot |
| `relief_meshes` | The objects that a relief decal over another object changed (WOR-4058, see below): `{<object>: {mesh, added_slots}}`, by the same names as `material_slots`. `mesh`: the name of its new mesh in `materials_file`. `added_slots`: the material name of each slot after those of `material_slots`; `null` is an empty slot. An object that is not here shows the mesh of `mesh_asset` |
| `left` | What the exporter could not finish: `{object, slot, reason}`. The add-on refuses the outfit when an item that gets other materials has an entry. `not_written`: the material. `host_not_written`: the relief is there as a multiply, because the material of its host is not finished. `other_object`: the relief is there as a multiply, and its object has no host, so another object can have it. Only when `outfit.finished.passes` has no `pom_foreign_hosts` |
| `skin` | A material of the item scatters light by random walk (it is part of the skin medium). `null`: a slot in `left` can change the answer |

`outfit.finished` is `{schema, palette_scope, palette_scopes, passes}`: the version of
these fields (1), the scope that the materials of one palette share, as the
package root of `scene.blend` has them (`starbreaker_palette_scope`,
`starbreaker_palette_scope_map`), and the passes over the whole outfit that the
exporter did, as in `starbreaker_ready`. Without `outfit.finished` (an older exporter,
or a character whose materials the exporter cannot finish) the add-on refuses the change and changes nothing. The body has no `finished`: it never leaves the scene.

**Relief decals over another object** (WOR-4058). The host of such a decal can be in
another item (the magazine lies over the rifle), so the result belongs to one outfit.
With `"pom_foreign_hosts": 1` in `outfit.finished.passes` the exporter did this pass for
exactly this outfit, and `relief_meshes` has all of its results: the add-on looks for no
host. When the host goes, comes or moves, the `finished` of the decal's item is another one.
A new mesh in an item file is the one that `scene.blend` of a new package in that outfit has
(see "What a relief decal adds"), without what the scene has already:

- its slots for `material_slots` are empty. They get the materials of the mesh of
  `mesh_asset`, which is also what `starbreaker_source_mesh` must point at. The file does not have that property.
- `starbreaker_decal_foreign_host_slots` and `starbreaker_source_mesh_shape` are there.

`passes` is without the mark when a relief decal or its host is not finished. It is without the mark, and each
`relief_meshes` is empty, when a changed mesh is of no item (the body). The add-on then refuses the outfit.

The materials are planned for the whole character, by the rules of `scene.blend`,
and against the slots of the mesh files on disk. So a swap gives the files that a
new package in that outfit has. The name of a material can differ from the name
that the same surface has in `scene.blend` or in another outfit (a hash after it):
find it by its name in its own file. Files of earlier outfits stay in the package.
The add-on also refuses an outfit with no `"raised_sheets": 1` in `passes`: a sheet of a new item would cast its shadow.

**Raised sheets of an item** (WOR-4116). A slot that is a raised sheet (see "What a raised sheet changes") has the name
`<material>__raised_sheet` in `material_slots`, and the file has that copy. The original is in the
file only when another slot of the item shows it. With `"raised_sheets": 1` in `outfit.finished.passes` the exporter
looked at every item, so a slot with another name is no sheet. Without the mark no slot has a copy: the exporter could not
do the pass, or it could not do the one for `relief_meshes`.

A glow in these files has the emission sampling of the Realistic lighting mode, and the result does not
say when the exporter could not read the texture or the faces of one. So the add-on does the
`game_match` pass after each swap.

- `object` is the name of the part's object in the package (`children[].entity_name`).
  A rigid item that is not armour (a carried item) is `<class>@<port>`: the same
  rifle can be on two ports.
  `body`, `pieces[]` and `rigid[]` also carry that child's `mesh_asset`,
  `material_sidecar` and `palette_id`, so the add-on can put a piece of a swap
  into the scene. A worn piece's palette is the one of the sub-geometry node it
  wears (`SubGeometry[Tags = gender].Geometry.Palette`), else the item's own,
  as `armour export` takes it; `null` when the data has none.
- `class` and `record`: the entity class name and record GUID. `port`: the port it
  is worn on; `port_path`: the ports from the body down to it (the loadout tree,
  `["body_itemport", "Armor_Undersuit", "Armor_Torso"]`). `type`: `AttachDef.Type`.
- `material`: the `.mtl` the record names. `source_geometry`: the `.skin`
  (DataCore path); `geometry`: the package geometry path.
- `covered_zones`: the zone hashes of this piece that other worn items cover
  (`character::clothing::hidden_zones`, the engine's layer rule), sorted. The
  `scene.blend` hides the faces whose `starbreaker_zone` is in the list, and the add-on does so after a change.
- `head_tags` (`pieces[]` and `rigid[]`): the tags the item publishes to the head items
  (`character::clothing::Clothing::head_tags`): for head wear
  (`SCItemClothingParams.Type` = `ClothingTypeHeadWear`) its `HairTag`
  (`snoopy_cap`, `hatHair`, `any`) and `maskFacialHair` when that is set; for
  any item its `AttachDef.Tags` `$tag+` tokens (a mask's `hatHair_mask`).
  Information only: `covered_objects` already applies them.
- `hidden_ports` (`pieces[]` and `rigid[]`): the item ports the item hides
  (`SCItemClothingParams.HiddenParts`; an undersuit the body's clothes ports, a
  full helmet `Head_ItemPort`), as in the data. `covered_ports`, `covered_objects` and
  `slots[].hidden_by` already apply them. The add-on reads them to take an item
  off with no call (WOR-1917): a rigid item that hides no port, publishes no
  `head_tags` and owns no port changes nothing else in the outfit (rigid items
  are not in the zone rule), so the outfit without it is the outfit less its
  entry. A block with no `hidden_ports` (an older program) takes the call.
  A rigid item that owns ports (a backpack) is also taken off with no call
  when its rows are empty: the result's `ports_given_back[]` (Character build)
  names the rows that come back (WOR-1983).

**Head wear swaps head items (WOR-1601).** A head item's gender sub-geometry
(`Female`) has tagged children: the hair's `snoopy_cap` (the cap under a
helmet), `hatHair` (a short cut under a hat), `hatHair_mask`, the beard's
`maskFacialHair`. The engine draws the first child, in data order, whose tags
are all among the `head_tags` of the worn items; a child with an empty path
keeps the parent's mesh; with none, the parent's mesh
(`character::items::HeadItem::selected`). A child that is not wrap-deformed
(LIVE: one `Standard` `_prop.skin`) is not exported and also keeps the parent's mesh. The package has a head item object
for each child mesh too (`character::items::head_item_variants`: same port
and record; own `.skin`, wrapped like the base), so a swap of head
wear needs no new `scene.blend`. Each head item mesh that is not the one drawn
is in `covered_objects`; `scene.blend` hides it, and the add-on shows it again when a later
outfit draws it. Brows and lashes have no tagged children and never change. A
package made before this rule has no variant objects: under a hat its hair is
hidden, not swapped. The GLB form writes only the drawn mesh.
A child's material is the item's `materialVariants` tree resolved with the
child's tags added (a `hatHair` cut under `hairVar_Red` takes the red hair
`.mtl`; the tree's `snoopy_cap` branch names none), else the child's own
`Material.path`, empty meaning the `.skin`'s own `.mtl`. It is never the
parent's: female hair names its `.mtl` on the gender node, and the RSI cap is
not hair. A child whose material is not its base item's (the cap) is not part
of the item's CHF slot, so the hair dye does not apply to it.

A rigid item (`character::rigid`, plan section 3.3 point 7: the backpack now,
the items on ports later) is not skinned to the character. It
has no `.skin` for any sex, so its geometry (`source_geometry`: its gender node's
if it has one, else its root's, a `.cdf` or a `.cga`) fits both sexes. It goes
only on a bone port: a port of `SItemPortDefAttachmentImplementationBone` with the
flag `body_attach` (the hands have no such flag and are not worn on). A required
port tag `$tag` matches the item tag `tag`. Piercings are not rigid items: each
piercing with a mesh has a wrap-deformed `.skin` for each sex and exports as a
head item (census test `crates/starbreaker-3d/tests/head_piercings.rs`).

- `owner`: the class of the piece that owns the port (empty: the body). `bone`:
  the port's bone (`Helper.Name`); it is a bone of the owner piece's skin, or
  with `owner_rigid` a node of the owner's mesh (a rifle on a backpack). The
  helper is the port's own, or its first sub-helper whose `Tags` are all on the
  wearer (`Female`) or the item (`AttachDef.Tags`: `shouldered`); a sub-helper
  with no tags is never chosen.
- `pendulum`: that helper's `SimulationParams`, or `null`. Recorded only: the
  item stays fixed to its bone.
- `item_helper`: the item's own helper that the engine puts on the port place
  (`ItemOffsetHelperName`: a bone of the `.cdf`'s `.chr`, or a node of the
  `.cga`); empty when the item root goes there. On a hand port it is the
  helper of the item's grip instead (below).
- `hand` / `carry_style`: on a hand port (flag `usegripdata`, e.g.
  `RightWeaponBone`), the hand (`RightHand` / `LeftHand`, the game's
  `EHandMode`) and the grip's `carryStyleID`; `null` on any other port. The
  port does not name its hand: its bone does, by its side in the actor
  skeleton's rest pose (the engine's character axes: +X right, +Y forward,
  +Z up). The item's first grip for that hand
  (`SEntityComponentCarryableParams.gripData.grips[]`, `handMode`) places it:
  the grip's `optionalHelper` (empty: the item root) lands on the bone, moved
  by the grip's `offset` from that helper. The character stays in its rest
  pose: no hold pose, no left-hand IK target.
- `bone_to_item`: the item root in the bone's space, 16 floats column-major, in
  the game's joint space (metres, Z up): the port `Offset` times the inverse of
  the item helper (on a hand port: of the grip helper times the grip offset). The
  package child's `offset_position` / `offset_rotation` and `local_transform_sc`
  carry it; the add-on places the item from `local_transform_sc` (below).
- `loadout`: a carried item's default loadout
  (`SEntityComponentDefaultLoadoutParams`, every level, depth first), as
  `entity export <item>` gives it: a rifle's magazine and sight. Each entry is
  `{object, class, record, port, parent}`: `object` is `<class>@<carry port>`
  (`<class>@<carry port>/<port>` for a class twice in one item), `port` the
  port on the parent, `parent` the item it hangs on in the loadout (the carried
  item, or another entry). A port that the worn loadout already fills keeps that item.
  Empty for an armour piece (a backpack). An entry with geometry is a package
  child (`entity_name` = `object`) with its mesh at its shared path in `Data/`,
  on its port helper of the parent (`parent_node_name`, with the port's
  offset); on an FPS weapon the helper takes the weapon's anchor rule, as in
  the weapon export (`crates/starbreaker-3d/tests/character_carry.rs`,
  `a_carried_weapon_keeps_its_magazine_and_sight`). Its scene parent
  (`parent_entity_name`) is not always `parent`: the child loader moves the
  parts of a node with no geometry and no NMC onto that node's parent and its
  attachment helper. A node that the loader skips (a shield generator) and a node with no
  geometry have no package child: their entry has only the fields above.
  An entry with a child also has the child's `mesh_asset`, `material_sidecar`
  and placement (`parent_entity_name`, `parent_node_name`, `local_transform_sc`,
  `source_transform_basis`), as a rigid item has.
- Placement of a rigid item and a loadout part: a swap writes no `scene.json`,
  so these copy the package child's fields of the same name, and the add-on
  places them as the `scene.blend` writer does (`character/gear_scene.py`): the
  anchor on the node object `parent_node_name` of the object
  `parent_entity_name` (a backpack's port node, a rifle's magazine helper),
  else on the bone of that name of the package armature from its head, else on
  the entity root; its local matrix is `local_transform_sc` (four columns;
  `source_transform_basis` `gltf_y_up`, Blender's axes). A rigid item on a body
  or garment bone has the root entity as `parent_entity_name`. In `scene.blend`
  each object of a package child has the child's `entity_name` as
  `starbreaker_entity_name` (as the add-on's own import stamps it), so the
  add-on finds a carried item by its `object` name: the same rifle can be on
  two ports, so its mesh asset does not name it.

The rigid item is a package child (`children[]`, `entity_name` = `object`):
its own mesh (and the skeleton of a `.cdf`) at its source path, shared like any
item mesh. Its `parent_node_name` is the port bone (with `owner_rigid`, its
`parent_entity_name` is the owner's object), and its `offset_position` /
`offset_rotation` are `bone_to_item` (translation, then an XYZ Euler rotation in
degrees, as for a ship port offset). In `scene.blend` the writer parents the
child's anchor to that bone of the package armature (`PARBONE`, with
`parentinv` taking it from the bone's tail back to its head), when no node of
that name exists. So the item follows the pose with no add-on step.

What the outfit covers is hidden in `scene.blend` (WOR-4388), so a file that is opened with no add-on shows no skin
through the clothes. The file has the state that the add-on makes after a change:

- Each mesh object of an item with `covered_zones` has the modifier `StarBreaker Zones`, first in the stack. The meshes of
  an item share the node group `StarBreaker Zones of <object>`. The add-on makes a group of its own at a change.
- The mesh objects and the anchor of each name in `covered_objects`, and of each object that only options of an `item` slot
  of `choices` that are not `current` have, are hidden in the render (`hide_render`) and in the view layer (`hide_get()`). They have
  `starbreaker_hidden_by_outfit` = true: the add-on shows only objects with this mark again.

Hiding the zones in Blender: one Geometry Nodes modifier on each piece deletes
the faces of a boolean face attribute that the add-on sets from
`covered_zones` (`blender_addon/scripts/character_zone_modifier_probe.py`, measured in step C1 on the male body, 30 zones, and the CDS
undersuit, 3 zones: the visible face count equals the count from the
attribute; a swap takes about 4 ms. One object for each zone was correct too,
but its split costs 0.2 to 0.5 s for each piece at import and makes 30 objects
of the body).

The GLB form (`armour export --kind glb`) and `chf to-glb` leave out what is
covered, as before: no zone attribute and no `outfit` block.

## Player kits (WP-P2a)

`character::player::export_player` writes the GLB flavour of contract v2 with
`assembly_kind: "character"`. The default CHF of the requested gender supplies
identity and the body; the loadout XML supplies equipment. Visible skinned parts
carry the complete bind rig, including socket-only joints, and follow the root
rig by joint name. A visible skinned part becomes the root mesh when clothing
hides the head. No animation is baked into the bind pose. The CHF supplies head identity; the
loadout head subtree is excluded from the clothing pass to avoid duplicate heads.

`children[].port` (and the root part's `port`) describes its authored item port:
`{name, owner_entity, flags: string[], types: [{Type, SubTypes}], attachment:
"bone"|"skin", attach_bone, offset: {position: [x,y,z], rotation_degrees:
[x,y,z]}, item_offset_helper, select_tag}`. Offsets use native SC axes, metres and
Euler degrees. Skin attachments follow the leader pose, not the helper transform.
For bone attachments, align the item's named offset helper with the body joint
plus the port offset. Port flags, including `invis_p1` and `HeadWear`, are retained.
Logical items without geometry remain metadata-only children.

A personal weapon child nests its existing `fps_weapon` assembly: root asset
fields, `weapon_assembly`, `children`, and `animations`. Its `package_dir` resolves
its own animation sidecars; those are NOT body clips. Nested assets use `Data/PlayerItems/<child_id>/...` and nested manifests use
`Packages/PlayerItems/<child_id>/...`, all export-root-relative. This preserves
independent material/livery views of repeated items. References in their JSON
sidecars are rebased; original `geometry_path` and clip source paths stay intact.
Each nested provenance stamp lives under its own `package_dir`. `id` is instance-specific, even for duplicate items.

The additive top-level `player` object is:

```text
{
  gender, loadout, skeleton, camera_bone, root_motion_bone,
  hand_ports: [port],
  weapons: [{entity, child_id, stow_port: port, mannequin_tags: [string],
             grip_data: SGripContainer, size, subtype}],
  motion: {unavailable_tag_definitions: [string],
    states: [{weapon_child_id: string|null, stance, move_speed_tag: string|null, first_person, tags,
    fragments: [{fragment, guid, source, tags, frag_tags, query_frag_tags, scopes: [string],
      layers: [{clip OR blend_space, layer, additive: bool|null, missing?: true, loop, speed,
                blend_in, blend_out, exit_time, start_time, weight, joint_mask}]}]}]},
  blend_spaces: [{id, source, dimensions: [{name, min, max, authored_min,
    authored_max, cells}], examples: [{clip, alias, params, authored_params,
    playback_scale, direct_delta_motion, component?, missing?: true}], faces: [[example_index, ...]],
    components?: [id], selectors?: [{name, choose_blend_space, locked}]}],
  diagnostics: [{kind: "missing_clip", clip, fragment, tags, frag_tags, gender}]
}
```

The camera binding is the `HeadCam` literal in StarCitizen.exe; the Player entity's
DataCore audio-listener bones corroborate the joint but do not define a camera
binding. The exporter keeps this in one named constant and validates the joint.
Root motion uses the skeleton's parentless joint, not a copied bone name.

Body animation sidecars retain the existing `bones`, CRC keys, time arrays and
Blender-axis sample convention. New fields are `additive`, `cyclic`, `asset_flags`,
`duration` (seconds), `source_skeleton_path`, and `root_motion: {bone, space:
"sc_local", start, end}`, where each endpoint is `{position: [x,y,z], rotation:
[w,x,y,z]}` in native SC local axes/metres. Asset flags come from IvoAnimInfo (CAF)
or the embedded AnimInfo in DBA metadata: bit 0 additive, bit 1 cyclic. Controller
compression flags and clip filename suffixes are not additive signals.

The Mannequin resolver selects the first ordered fragment whose global and
fragment tags are subsets of the query, following ADB sub-database routing.
Fragment names come from imported FragmentDefs; locomotion/selection categories
come from their fragment-tag group schemas. Each resolved layer retains its source
layer index and sequencing times. Empty animation entries are omitted. A zero
speed or weight remains zero. `loop` is the Mannequin request; `cyclic` is the asset
flag, and the two are distinct.

Blend-space examples keep authored SetPara values; absent parameters come from
root displacement/duration and direction in the initial root frame, including
PlaybackScale for speed. Dimensions expose both authored grid bounds and bounds
expanded to include the actual samples. LIVE data has samples outside its grid
(e.g. ±pi samples with ±3.141 bounds); clamping them would corrupt interpolation.

Default selection is alphabetical among DefaultLoadouts that contain a personal
weapon on a bone stow port. In LIVE 4.10.2 this selects `Brightsky.xml`, not the P4-AR
PVE loadout named in the brief. Request the PVE loadout explicitly to verify that
weapon; no entity/loadout-name special case selects it.

All actor queries, unarmed and per weapon, include the untagged speed state and
every authored `moveSpeed` tag variant. Body locomotion
fragments must have their own motion schema and animate the actor root scope;
fragments requiring an external item's animation scope are excluded. Stow queries
use the port selection tag independently of the carry locomotion base. `scopes`
retains the controller's resolved scope binding, including first-person overrides.
Missing imports for unrelated tag definitions are reported in
`motion.unavailable_tag_definitions`; missing registered body clips are diagnosed as described below. Malformed assets
and decode errors remain fatal.
Combined `.comb` spaces retain component topology, component IDs and selector
dimensions; consumers must evaluate selectors before interpolating each component.

Missing clips do not alter fragment resolution. A selected layer retains its
authored `clip` and gets `missing: true`, `additive: null`; it has no sidecar or
root animation index entry. Each affected fragment contributes a deduplicated
`player.diagnostics` entry with its authored tags, fragment tags and gender.
For blend spaces, a missing example is marked `missing: true`; its unavailable
root-derived parameters remain null, and layers referencing that space are marked
missing. Authored sample parameters, faces and all fragment timing are retained.
Consumers must not attempt to play missing layers.

Source resolution follows recursive chrparams `$Include`, `#filepath` wildcard
chains and every registered `$TracksDatabase`, without filtering DBA clip names
by gender directory. This allows authored cross-rig source sharing. Inspection of
LIVE 4.10.2 female chrparams found no includes or male search roots; its registered
female DBAs contain no male_v7 entries. The shared selection ADB references
`pistol_alerted_stand_select_01_fp_add`, but only the male loose CAF exists and the
female remap list supplies no mapping. It is therefore reported as missing,
without borrowing a male clip or substituting another fragment. The verifier
prints this sidearm diagnostic; missing clips in required stand FP/3P unarmed or
stocked-rifle idle, movement, select or deselect states fail verification.

The motion base is shared actor state, inferred once across matching weapon-tagged
options in all participating fragment schemas with a `MotionBase` group. That
same base is included in every participating fragment query; a movement fragment
need not repeat a weapon tag to inherit the association authored by idle. Stow
selection remains independent. If the current stance has no weapon/base
association, the association lookup considers other authored stance tags while
retaining the weapon, speed, first-person and skeleton context. Actual fragment
resolution continues to use only the requested stance. This is needed because
LIVE rifle/base associations are authored for stand but reused by crouch.

No locomotion base name is hard-coded. The inspected weapon DataCore grip motion
bases describe carry poses, and its enslavement ADB has no motion-base mapping;
the shared player motion ADB supplies the locomotion association. The schema is
unchanged. Consumers should select `move_speed_tag` alongside stance and view mode.
The verifier requires every armed standing state to have looping movement queried
with the same base as its idle and validates all clip/blend-space references.

### Preserved authored projectors (WOR-1064)

Scene version 2 has an additive `interiors[].projectors[]` field. This is source
metadata. Existing consumers can ignore it. It creates no mesh. The shader graph
contract is unchanged.

Each entry contains `source_soc`, `source_chunk_id`,
`source_to_container_transform`, `authored`, and `refusals`. The source SOC and
chunk ID plus `authored.record_offset` identify a record within one container
instance. Array order retains source record order, **not a proven render order**.
Repeated container instances retain their own projector arrays and transforms.

`authored` decodes the 136-byte IncludedObjects type-16 layout:

| Byte range | Field | Representation |
| --- | --- | --- |
| 0..4 | record tag | little-endian u32, 16 |
| 4..52 | `authoring_bounds` | min/max, each XYZ f64 |
| 52..64 | `unknown_header` | 12 unchanged bytes |
| 64..96 | `rotation_xyzw` | four f64 values, no normalization |
| 96..120 | `position` | three f64 values |
| 120..128 | `source_size` | positive f64; the projection cube half extent where `projection_box` is set |
| 128..130 | `material_index` | u16 index into this chunk's material table |
| 130..136 | `unknown_tail` | six unchanged bytes |

`material_path` retains the exact referenced table string, including the absence
of an extension. It is a source reference, not a shared exported material asset.
An out-of-range or empty reference is an error, not a default material.

The position and quaternion use the SOC's local CryEngine basis. The container's
`container_transform` positions that frame in the assembly. The separately
retained `source_to_container_transform` carries the existing non-item-port
delta: apply it after the authored local placement and before the container
transform. The original f64 fields remain unchanged. The AABB is in the original
authoring frame and can have a different origin; do not use its centre as the
local projector position. No Blender axis conversion is baked into these fields.

`unknown_header` and `unknown_tail` are deliberately uninterpreted.

### Projector composition fields (WOR-1065)

Additive fields on each `interiors[].projectors[]` entry (scene version unchanged;
older readers ignore them):

- `projection_box`: `{ "half_extent": f64, "evidence": "direct" | "authoring_frame" }`
  or `null`. The game's Decal pass projects inside the local cube
  `[-half_extent, +half_extent]^3` placed by `position` and `rotation_xyzw`.
  It is set only when the record's stored AABB is exactly that rotated cube of
  `source_size`, in the record frame (`direct`) or in the chunk's fitted authoring
  frame (`authoring_frame`); 409,902 of 409,940 LIVE records. Projection rules
  (UV axes, depth falloff, angle fade, blend targets):
  `docs/retirement/projector-composition.md`.
- `material_sidecar`: export-root-relative path of the material sidecar written
  for `authored.material_path` (the same sidecar format as mesh materials), or
  `null`. With shader graphs on its submaterials also carry
  `declared_param_defaults` (see [Material Sidecars](#material-sidecars)); the
  exporter refuses a decal parameter that is neither authored nor declared
  (`projector_param_missing:<name>`).
- `refusals`: the inputs this record cannot supply. Always
  `projector_unknown_fields`, `projector_instance_opacity_unavailable` (the pass
  multiplies by a per-instance opacity no field carries) and
  `projector_draw_order_unproved` (overlaps blend in submission order; the array
  keeps source order, not a proved render order). Also `projector_box_unproved`
  when `projection_box` is `null`, and `projector_material_unavailable` when
  `material_sidecar` is `null`. The former `projector_receiver_composition_unavailable`
  code is no longer written.

Receivers are not listed: the pass affects any opaque surface inside the box,
so a consumer evaluates the box per surface point. `scene.blend` draws each
projector on decal meshes, which the scene setting `starbreaker_projected_decals` of the add-on
(on by default) shows or hides: the receiver faces inside the box, with a copy of the
receiver material that composes the decal before lighting (WOR-1630; it no
longer chains every projector into the shared receiver material). It supplies
the two runtime inputs above by the owner's compatibility rule (WOR-1078:
instance opacity 1, source order for overlaps), names them on each composed decal and
counts those decals apart from proved routes
(`docs/retirement/projector-composition.md`). The scene.json fields and their
refusals do not change. Bundled GLB does not render these records.

`interiors[].projector_refusals[]` records rejected source records or chunks.
Each entry has `source_soc`, `source_chunk_id`, and `refusal` with
`record_offset` (chunk-relative, or `null` for an unsupported whole chunk) and
`reason`. A `projector_record_invalid` reason rejects only that fixed-size
record. `projector_section_boundary_unknown` refuses all projectors from that
section. `projector_serialization_version_unsupported` and
`projector_chunk_layout_unsupported` refuse the corresponding source layout.
Geometry recovery and unrelated SOC chunks continue. Consumers must not
interpret a refusal offset as a decoded projector or draw-order value.

See `docs/retirement/projector-record-layout.md` for the scoped LIVE validation.
