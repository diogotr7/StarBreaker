# Paired UI passes and forward screens (WOR-1006)

LIVE material-file census, 5 Dec 2026. Base: `306ce35ae` on
`feature/shader-graph`. Contract 8, translator `tidy-17`, selection version 12.

| Family | Graphs | Submaterials |
| --- | ---: | ---: |
| UIMesh | 409 | 600 |
| DisplayScreen | 2,273 | 2,686 |

These are graph-writer counts for both complete families. They do not prove
per-object RTT bindings, game parity, or builder retirement. The older full
inventory predates the static TexMod changes, so these totals are not a causal
delta against that inventory.

## Pass selection

`UIMesh` keeps its existing cached `UIMeshPS` equivalent when present. Its
missing default entry can use the compiled `UIMeshAlphaPS` and
`UIMeshAdditivePS` pair. The table records a premultiplied blend. Both module
hashes enter the identity. Each module has its own vertex bindings and probe
assumptions. Discard affects each pass separately. A flag-selected pass cannot
borrow the default pass fallback.

`DisplayScreen` uses `DisplayScreenPS` with `DisplayScreenVS` if its G-buffer
entry is absent. The decoded General technique disables blending and sets
`IgnoreMaterialState`. It calls `GlassShared` and `frag_basic`, so it uses the
same material roles as `GlassPBR`, with forced opacity one and no background
read. The no-fog view assumption follows the existing glass and UI rules.
The final zero radiance clamp is outside the material light cut; internal
clamps stay in the light model. Negative radiance experiments are not covered.

## The thirteen target rows

All four target screen rows now have graphs. All nine target UI rows pass
compiled-entry selection but still lack other sources:

| UI rows | Remaining source |
| ---: | --- |
| 5 | Instance/view transforms and geometry-stage inputs for wireframe/dots |
| 2 | Animated diffuse TexMod; no static `MatDiffuseTCMatrix` value |
| 1 | Empty `NoiseTexture` slot |
| 1 | Frame-generated `sceneDepthMap` |

No transform, texture, depth image or glow was invented for these rows. Their
hand ports stay. The fourteen non-main-view or mesh-free rows from WOR-964 are
outside this pass change. No family builder was removed.

## Validation

The regression tests first failed on the absent UI entry, the paired-table
shape, the lost diffuse/emission terms behind the terminal radiance clamp,
and the overly broad replacement of a cached single-module equivalent.
The fixed tests pass. The compiled pair also matches two independent SPIR-V
interpreter executions under the engine blend equations.

The debug workspace build and workspace tests pass on this base. The LIVE
regression covers the four target screens and retained single-module UI
selection. The add-on reads the shared contract 8 fixtures. Blender numerical
checks cover the release and LTS versions. Full logs, census rows and ship
smoke evidence are on the Paperclip task. This evidence does not approve
hand-port removal or full game parity.

The LOD0/TEX0 Hornet Tracker package imports and refreshes twice in Blender
5.3.0 and 5.2.2 LTS: the distinct used material data-blocks are 140 translated
and six hand ports on import, then 143 translated and six hand ports after
each refresh. These inventory counts differ from the builder log. Its active
HUD is an RTT `UIPlane`; the legacy `DisplayScreen` HUD has no assigned faces
in this package. The exported legacy graph passes 28 numerical output checks
on a probe plane in each version, with a finite complete-material render.
The package HUD smoke image therefore does not prove legacy-screen visibility.
The exporter also reports a missing vehicle modification XML in the archive.

The retained screen hand port's fixed emission gain remains an approximation
tracked by WOR-924. This change neither extends nor licenses that hard-coded
value. No builder can be removed on this evidence.
