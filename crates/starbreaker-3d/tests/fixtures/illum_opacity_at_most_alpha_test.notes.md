# illum_opacity_at_most_alpha_test.tsv

WOR-2645 regenerated this fixture from LIVE `Data.p4k` on 19 Dec 2026
(version `5.0.205.33738`, build `d3a8a3b1-7ae2-45b7-a0e7-771fe5ae2de2`).
The scan parsed all 26,607 `.mtl` files and found 130 qualifying rows.
The female `f_fp_visor.mtl` disappeared from the archive. The only
`fp_visor` material in this build is the male `m_fp_visor.mtl`, which
already had a row. The census found no new qualifying rows. The export
test expects 126 exports and four jitter refusals.

Scan for `Shader="Illum"` with no `DECAL` in `StringGenMask` and authored
`Opacity` and `AlphaTest` values where `Opacity < 1` and
`Opacity <= AlphaTest`. Write the file path, submaterial name (`None` for
a single unnamed material), `Opacity`, and `AlphaTest`. Format the numbers
as 32-bit floats and sort the rows.

The engine draws these materials in the transparent forward pass of
`Illum` (`IlluminationPS`). With the alpha test, `frag_basic` clips
`diffuseMap.a * opacity * MatDifColor.a (* vertex alpha) - AlphaTest`, so
the pass discards each pixel (each pixel with a diffuse alpha below 1 when
`Opacity == AlphaTest`).

Validators: `tests/illum_transparent.rs` and
`src/shader_graph/illum_transparent_tests.rs` re-read each row from the data at
hand (the installed `Data.p4k`, found by `find_p4k`; it runs in a plain
`cargo test`) and fail if a row is no longer an `Illum`
submaterial with `Opacity < 1` and `Opacity <= AlphaTest`. To regenerate, apply the
filter above to a new build and replace the rows.


## Pixel clipping and static export are separate contracts (WOR-1018)

Rechecked the original 4 Dec 2026 fixture against LIVE on 5 Dec after
WOR-987. All 131 rows still fit. Of these, 82 have static diffuse UVs and
export. The other 49 have an animated `TexSlot1` modifier: 39 scroll (movement mode 2), four
jitter (movement mode 3), five rotate continuously (rotation mode 2), and one
oscillates its rotation (rotation mode 3). Five scrolling rows animate both
axes. These counts describe this extracted fixture, not production rules.

The matrix is frame state, not an absent material default.
`MaterialHelpers::SetTexModFromXml` reads the authored modes, rates,
phases and amplitudes. `SEfResTexture::UpdateWithModifier` reads real time
for continuous/oscillating rotation and both movement axes. The numeric modes are defined in the
[CryEngine shader enums](https://www.cryengine.com/docs/static/engines/cryengine-3/categories/17399809/pages/17075227)
(`ETexModMoveType`, `ETexModRotateType`). See
[MaterialHelpers.cpp](https://github.com/aws/lumberyard/blob/master/dev/Code/CryEngine/Cry3DEngine/MaterialHelpers.cpp#L208)
and [ShaderCore.cpp](https://github.com/aws/lumberyard/blob/master/dev/Code/CryEngine/RenderDll/Common/Shaders/ShaderCore.cpp#L2532).
LIVE `vertexLib` multiplies diffuse UVs by `MatDiffuseTCMatrix`;
`ModificatorTC` uses the matrix's last diagonal cell to guard the transform.
A matrix with no static value cannot inherit the probe's identity.

Clipping at the current opacity does not prove a complete static graph.
The shader still reads the animated UV, and opacity and alpha-test values
remain live graph inputs. Changing them can expose the texture. No
production rule proves a texture alpha bound and removes all these reads.
The correct exporter result for these 49 rows is therefore the named
missing diffuse-matrix refusal. Accepting arbitrary graph errors would hide
other regressions, so the integration test checks the authored animation
mode, unavailable matrix, exact refusal, and the 82/49 partition.

`src/shader_graph/illum_transparent_tests.rs` keeps the numerical clipping
checks for every fixture row, including refused exports, and the two
console layers. It specializes the selected pixel shader with arbitrary
pixel-stage inputs and unorm texture reads. It does not bind the vertex
stage, alter a material/TexMod, or supply a matrix. The independent pixel
contract tests clipping at each material's own values. The integration
contract tests actual exportability. All three console layers, including
`Screen Effects` with no alpha test, have animated diffuse UVs and refuse.
The pixel-stage tests retain its blend check. They also show that changing
the live opacity and alpha-test inputs in the same clipped console graphs
can expose a texture read. Both contracts run in the full LIVE workspace suite.

No production shader rule, binding table, cache version, or graph schema
changes in this correction. The selection-version change for WOR-1008 stays separate; this correction
does not compete for its version 11.

## Moving UVs read the time (WOR-1111)

The animated `TexSlot1` matrices are now expressions of the game time, as
`SEfResTexture::UpdateWithModifier` computes them each frame: the graph
reads them from its `view` input `time` (`docs/shader-graph-contract.md`).
So 45 of the 49 rows above export, and each of their graphs reads `time`.
The four jitter rows still refuse: the engine picks a random offset
(`cry_random`) each period, which no expression of the time gives; the
refusal names that cause ("moves by a random offset"). The partition is
now 127/4. Rechecked against LIVE on 8 Dec 2026. The three console layers
scroll or rotate, so they export and read `time` too.
