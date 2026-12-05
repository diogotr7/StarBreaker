# Extracted skin blemish constants

Classification: **EXTRACTED**, from LIVE Data.p4k on 5 December 2026.
Source: `Engine/ShaderCache_Vulkan.pak`, `HumanSkin_V2.cfxb`, cache version
`0x00b222be`, function `CalculateSkinBlemishes`. The resource contains only
the four named numerical constants. Decoded game source is not checked in.

The melanin endpoints and luminance limits in the retained hand port matched
the live declarations. They are shader algorithm data, not material public
parameters or CHF colours. `runtime/skin_data.py` reads this resource directly;
there is no second literal copy or invented fallback.

Live validation (the explicit path selects the intended game build):

```sh
SC_DATA_P4K="<absolute LIVE Data.p4k path>" cargo test -p starbreaker-shadercache --test skin_constants
```

The validator decodes the installed bin, checks its cache version and all
four named declarations before the function's first branch. It fails on
drift. It skips only when game data is absent. The offline guard in
`blender_addon/tests/test_skin_data.py` rejects module-level numerical data
in the skin builder.

Audit residue (WOR-1008): the rest of the retained hand port still embeds
shader algorithm values, including the blemish ID offset scale in
`SkinMixin._skin_blemishes`, the smoothness, micro-detail and tone-rebase
factors in `skin.py`, and material-default copies in `skin_utils.py`.
`hair_utils.py` also embeds shader absorption/lobe constants and material
defaults. These need a broader extracted-resource and live-validation pass
before retirement can claim complete hand-port provenance. They are flagged,
not licensed host fallbacks. Owner: the shader-graph workstream; sunset:
resolve their provenance before approving those retained builders for removal.
The DisplayScreen glow constant remains tracked by WOR-924.
