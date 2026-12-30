# Material notes

What the add-on does with finished materials, and what each kind of material does in Cycles. The exporter makes them all
(`importer-pipeline.md`). Paths are relative to `blender_addon/` unless they start with `../`; `nodes/` is
`../crates/starbreaker-nodes/src/` and `assembly/` is `../crates/starbreaker-3d/src/pipeline/blend_assembly/`.

## The add-on

- **Old export** (`runtime/old_export.py`, `old_export_ui.py`, WOR-3922): a package root with no `material_version` in
  `starbreaker_ready`, or a lower one than `MATERIAL_WRITER_VERSION`. A character of the
  Character Builder, or a ship with an export stamp, is then exported again with no question (`character/export_again.py`,
  WOR-4574, WOR-4575: `character-builder.md`).
  For each other package the user gets one message on open and import and a box in the panel. The paint, item and glow controls are off for that package. A new file with an
  open step is a fault of the exporter and gets another text. A synthetic root in a test needs the version too.
- **The marks** (`runtime/material_handoff.py`, WOR-3217; format in its module doc). A finished material has
  `starbreaker_material_writer` = `exporter:<n>`. When a change of the exporter makes the materials of older files wrong, raise
  `MATERIAL_WRITER_VERSION` and the exporter's `WRITER_VERSION`: each older file is then an old export.
- **Paint table** (`runtime/paint_table.py`, WOR-3618; format in its module doc). The only paint switch: it sets object
  slots, meshes and hidden objects. A broken table, a slot with the number -2 or a table without the result of a pass is an
  error, and nothing changes. A package with no table (a weapon, a character) has no other paint. A mesh that the
  user edited keeps its shape (`runtime/source_mesh.py`): its own slots take the new paint, and the user gets a warning when the
  decals there differ. Code of the add-on that changes such a mesh must keep the mark, or the mesh counts as edited.
- **Node groups are shared** by the materials of every paint (`importer/shared_groups.py`, WOR-3626). Never change the inside of a
  group. A group can be named `<name>.001`: compare with `group_base_name`, never with the bare name.
- **Choice table** (WOR-3903): the materials that a hair, beard or brow option gives the scalp
  (`character/choice_table.py`). **Item files** (WOR-3920): the materials of an outfit (`character/finished_items.py`).
  Formats: `../docs/decomposed-export-contract.md`.
- **Purges** (`runtime/validators.py`) remove only what the exporter or the add-on marked, and only with no user.
- An image that the add-on loads for a pattern choice reads the stored values, with alpha as a channel of its own
  (`choices_scene._image`), as the images of the exporter do.
- **Emission sampling** (`importer/emission_gate.py`, WOR-1973): in Game match only camera rays, a view through glass and
  the camera's first reflection (the engine's SSR, WOR-2041; it also reflects glows off screen,
  which SSR cannot: a known overshoot) see a glow; it lights nothing, as in the
  engine. The gate in each glow reads the scene flag `starbreaker_game_match` (View Layer Attribute), kept in step
  by `lighting_mode.sync_game_match_flag`, which also turns emission sampling off on the gated
  materials in Game match (a light sample sees the gate at 0, so MIS would cut the reflection).
  In Realistic a textured glow that is lit on less than half of its faces' area samples
  (`importer/emission_evenness.py`) also gets emission sampling `NONE` (WOR-2459): Cycles picks a mesh-light point by area,
  not by texel, so a mostly dark mask made the Clipper cockpit panels blotchy (noise 0.95 -> 0.55 of the mean at
  64 spp). It still lights the scene through the rays that hit it. Every other glow keeps `AUTO`: with
  `NONE`, a lamp on the lit part of its texture put white specks on the paint next to it (Lynx,
  WOR-3542). A paint change sets only the materials that other slots or meshes show
  after it (`emission_evenness.shown_slots`, WOR-4074); a mode change sets all. Do not read
  `socket.links` in a loop over a tree: each read walks all links of the tree. Read `tree.links` once.
  Tests: `tests/test_emission_sampling.py`, `tests/test_emission_evenness.py`.

## In Cycles

- A driver in a shared node group reads scene values with a `CONTEXT_PROP` variable
  (`ACTIVE_SCENE`), not a `SINGLE_PROP` bound to one scene (WOR-1301). A headless probe of a
  node-tree driver needs an object using the material in the scene; read the value through
  `tree.evaluated_get(depsgraph)`.
- Translated graphs read the mesh colour attribute `Color` (RGB and alpha): a new mesh given a
  translated material without it renders near black (WOR-1348). Copy it from the source mesh.
- **Glass** uses a Light Path trick to stay visible through stacked interior and exterior panes.
- **Sidedness** follows the engine (`CullMode = Back` in the camera and shadow passes): a
  material whose sidecar has `alpha_config.cull_back = true` goes through
  `StarBreaker Runtime Backface Cull` (camera rays and the view through a refracting glass pass its back face, WOR-3470; shadow
  rays pass the face the light sees from behind; EEVEE's shadow pass is told apart by `Ray Depth` 0, WOR-2450). Do not read
  `two_sided` for this: some techniques draw with `CullMode = None` whatever the MTL says (HairPBR cards).
- **Decals past the hull edge**: a painted decal can float up to 0.1 m over a curved skin. A second Material Output with
  target `CYCLES` goes through `StarBreaker Runtime Decal Card Edge`: a Raycast node away from the viewer, clear when it hits
  nothing. EEVEE's ray never hits there and hides every decal, so it is not on the normal output (WOR-3353).
  Limit: any surface counts. With another ship part or a floor behind the card, it still shows past the edge. A relief
  decal has the test inside the camera-ray mix, so other rays cast no extra ray (WOR-3420, WOR-3745).
- **Hair**: the graph's `smoothness` is the hair roughness and `reflectance` half the lobe weight (the game's hair G-buffer),
  lit with F0 `0.045 * 2 * reflectance`; a standard reading made hair a white mirror (WOR-2101).
- **A full-reflection decal** (`Specular` 1,1,1 and no texture read in the graph's reflectance) uses the group
  `SB To Principled <type> Print` (WOR-3546): where F0 is full in every channel it adds the specular to the print in Realistic
  too. Layered, the reflection hid the print. A white specular texture is a metal and stays layered.
- **`SB_MissingData`** emits only for camera rays, so the marker lights nothing (WOR-1415). An inactive decal that does not
  translate is NoDraw (WOR-1395). A `$RenderToTexture` input with no UI image reads `SB Render Target No Image` (WOR-1416). A
  screen with no glow keeps its graph: dark glass, never the marker and never an invented glow (WOR-2761, WOR-3226).
- Imported meshes without authored normals get a **Weld** + **Weighted Normal modifier** (Face Area, Weight=50,
  Threshold=0.01) to smooth shading across flat faces. Meshes with authored normals carry
  them as the `custom_normal` corner attribute instead and get neither (both would override or misdecode them).

## Relief decals (the exporter)

- A decal with POM height inherits the host palette; a flat MeshDecal does not. A relief-only decal
  face draws a clone of its host face's material with the decal's diffuse and normal in it (WOR-1388). The decal faces
  hold the host's UVs and colour, their own in `starbreaker_decal_*`. With no translated
  host the face keeps the camera-ray multiply overlay (WOR-1378). Code: `nodes/relief.rs`, `assembly/decal_rules.rs`,
  `assembly/relief_hosts.rs`.
- A tint mask in `TexSlot6` makes a MeshDecal POM a visible decal, unless its `MtlFlags` has bit
  `0x20000000`: the gun gimbals' `component_master_01:Decal_POM` is relief-only (WOR-3325).
  The token `DISABLE_ALPHA_BLEND` makes it a visible decal too: the game writes the
  decal's own surface and does not blend it into the host (the metal caps of the Tyilui, WOR-3826).
- An Illum decal, with or without parallax (WOR-3320), is relief-only when its `MtlFlags`
  has bit `0x20000000` and it has no stencil / blend layer / tint signal (WOR-2435, WOR-3166). Without parallax an `Emissive`
  colour makes it a glow, not a relief decal. An opacity map does not change that. A clone is opaque, so a decal over a
  painted marking gets no host (WOR-3323, WOR-3528) and keeps the multiply overlay. An opaque Illum surface is a host
  (WOR-3174). The bit was found by comparing materials; no frame capture confirms it yet (WOR-2438).
- The clone's decal frame (normal map, POM UV frame) reads the game tangent layer
  `starbreaker_decal_tangent`, not MikkTSpace: half-float decal UVs give zero UV area, where
  MikkTSpace has no tangent (WOR-2618).
- The exporter binds each POM face to the host surface under it (WOR-1377, WOR-2500): it moves
  the faces over each host to a split slot, writes the host slot per slot in the mesh prop
  `starbreaker_decal_host_slots` (-1 for no host) and the host's corner values in
  `starbreaker_decal_host_uv` / `_uv2` / `_color`.
- A relief face over another object (a lens frame in a hole of the wing panel) goes to an added slot with the clone of
  that host (WOR-2528, `../crates/starbreaker-blend/src/relief_hosts.rs`). Only such an object gets its own mesh copy, and its
  mesh prop `starbreaker_decal_foreign_host_slots` lists the added slots. A stamp whose clone would hide a light or a painted
  marking takes no clone; so does each face that would close a hole with a copy of an item mounted more than 5 mm down
  in it (WOR-3529, WOR-3766). The overlay darkens glow too, so a face without a clone that lies mostly over a light draws nothing
  (`<decal>__host_over_light`, WOR-3689).
- **Shimmerscale paint** green channel is documented as engine-authored teal. Primary channel handling uses palette tint
  as the dominant colour.
- **Interior palette** routes through the exterior palette for specific ship parts (chairs) that DataCore marks as
  interior-paint targets.

See `../docs/blender-material-contract-naming-rules.md` for the in-repo material contract and
`../docs/blender-pom-parallax-occlusion.md` for relief decals and parallax. The proof of a change in the exporter's
materials is `scripts/ready_file_check.py` (`testing-and-probes.md`).
