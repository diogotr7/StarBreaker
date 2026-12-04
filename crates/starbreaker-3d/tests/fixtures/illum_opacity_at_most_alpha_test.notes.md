# illum_opacity_at_most_alpha_test.tsv

Provenance: extracted from the LIVE `Data.p4k` of 4 Dec 2026 (all `.mtl`
files). Filter: `Shader="Illum"`, no `DECAL` in `StringGenMask`,
`Opacity < 1`, `Opacity <= AlphaTest`. Columns: file, submaterial
(`None`: the file has one material with no `Name`), `Opacity`,
`AlphaTest`. 131 rows.

The engine draws these materials in the transparent forward pass of
`Illum` (`IlluminationPS`). With the alpha test, `frag_basic` clips
`diffuseMap.a * opacity * MatDifColor.a (* vertex alpha) - AlphaTest`, so
the pass discards each pixel (each pixel with a diffuse alpha below 1 when
`Opacity == AlphaTest`).

Validator: `tests/illum_transparent.rs` re-reads each row from the data at
hand (the installed `Data.p4k`, found by `find_p4k`; it runs in a plain
`cargo test`) and fails if a row is no longer an `Illum`
submaterial with `Opacity <= AlphaTest < 1`. To regenerate, apply the
filter above to a new build and replace the rows.
