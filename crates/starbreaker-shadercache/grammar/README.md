# Shader keyword grammar

`cache-<version>.txt` maps `FXB1` keyword token ids to their text for shader bins
(`.cfxb` / `.cfib` in `Engine\ShaderCache_Vulkan.pak`) whose header carries that
cache version word. It is a format table — keyword spellings and their ids — not
game content. Decoded shader source is game content and is never written into the
repository.

## Why one per cache version

Keyword ids are positions in the engine's parser token list, so one inserted
keyword shifts every id after it. Across 95 client builds (3.0 to 4.10.2) there
were six distinct grammars. Every grammar change shifted dozens to hundreds of ids,
and every one coincided with a change of the cache version word. A stale grammar
still resolves almost every id, so it decodes into plausible but wrong text, and no
structural check reliably catches that. The crate therefore hands out a grammar only
for the exact cache version it was recorded for, and refuses any other version
(`ShaderCacheError::UnsupportedCacheVersion`).

It ships the grammars of the builds in use: LIVE and PTU
(`SUPPORTED_CACHE_VERSIONS` in `src/grammar.rs`). A PTU build becomes LIVE later,
and until then users export from both.

## Provenance

`cache-00b222be.txt`: Star Citizen 4.10.2 client, P4 change 12913470. It is the
table the client's shader parser registers at start-up (`CParserBin::Init`), id 1 =
`#include`. Id 416 is absent on purpose: it is the engine's technique-range end
marker, which is never registered.

`cache-00cc58ea.txt`: Star Citizen 5.0 PTU client (`sc-alpha-5.0.0`, version
5.0.204, P4 change 13405004). It is the 0x00B222BE table with three keywords
inserted: the shader flags `SupportsSlimInstancing` (id 346, after
`SupportsAttrInstancing`) and `ForcePixelMotionVectorsHighSpec` (id 372, after
`ForcePixelMotionVectors`), and the technique `TechniqueSSRMask` (id 418, after
`TechniqueVisibilityBuffer`). Every later id moves up by one per insertion, so the
end marker is id 419. Two independent checks give the same table:

- `cargo run -p starbreaker-shadercache --example grammar_align -- <4.10 Data.p4k> <5.0 Data.p4k>`.
  The 223 bins whose source CRC is the same in both builds map 273 keyword ids
  with no conflict, and only at the three insertion points does the offset grow.
  In the changed bins, each keyword near a cut has the same neighbours as in the
  4.10 source (`ShadowsDefaultDisabled` in GlassPBR, `InterferenceEnablesGlow;
  UsesDamageMap;` in Organic, `MassiveInstancing_HeightSamples` in Vegetation);
  the new id 418 is used once, as `TechniqueSSRMask = SSRMaskPass` in ScopePBR.
- The 5.0 client's string pool lists the parser keywords in table order, and has
  the three new names exactly between those neighbours. The 4.10 client has none.

With this table every one of the 401 shader bins of that build decodes.

Cache version 0x00CC82FA (5.0 PTU patch, `sc-alpha-5.0.0`, version 5.0.205,
P4 change 13461600) uses `cache-00cc58ea.txt` unchanged (`GRAMMAR_OF_VERSION` in
`src/grammar.rs`). The cache version word changed but the keyword table did not:

- `grammar_align` from the 4.10.2 LIVE build (0x00B222BE) to this build pairs 273
  keyword ids with no conflict, and the offset grows exactly at the three 5.0
  insertion points above (+1 from `ShadowsDefaultDisabled`, +2 after
  `ForcePixelMotionVectors`, +3 after `TechniqueVisibilityBuffer`), nowhere else.
- The client's parser keyword pool, diffed against the 4.10.2 client's, gains
  exactly `SupportsSlimInstancing`, `ForcePixelMotionVectorsHighSpec` and
  `TechniqueSSRMask` at the same neighbours; nothing else is added or reordered.
- With this table every one of the 401 shader bins of that build decodes.

An earlier 5.0 PTU build (P4 change 13392454, cache version 0x00C84D0C) had the
first two insertions only. It was shipped for one day and replaced when that PTU
build was patched; no build in use has it.

## Adding a new game build

When a new build's shader bins report a different cache version, the decoder
refuses them. To move forward:

1. recover that build's table: run `grammar_align` against the newest shipped
   build, and confirm each insertion against the new client's keyword order;
2. add `cache-<newversion>.txt` (same format, same header) and its version to
   `SUPPORTED_CACHE_VERSIONS`, `GRAMMAR_OF_VERSION` and `SHIPPED_TEXT` in
   `src/grammar.rs`; if step 1 shows the table unchanged, add only the version and
   point `GRAMMAR_OF_VERSION` at the existing file;
3. run `cargo test -p starbreaker-shadercache`, then decode every bin of the new
   build with `hlsl::decode` and confirm none is refused.

When the newer build goes LIVE, remove the grammar that no build in use has.
