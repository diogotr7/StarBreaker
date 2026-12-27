# Relief decals and parallax in the add-on

The add-on has no parallax code of its own. The parallax of a material comes from the game's
shader, as a graph that the exporter translates (`docs/shader-graph-contract.md`). When the scene
setting `starbreaker_translated_parallax` is off, the depth of that graph is 0: the material stays
the same (`blender_addon/docs/agents/importer-pipeline.md`).

## Code map (`blender_addon/starbreaker_addon/runtime/importer/`)

- `translated.py`: builds the material from the graph and picks the variant.
- `relief_pom_kind.py`: which decals are relief-only.
- `relief_pom_host_binding.py`, `relief_pom_host_material.py`: a relief-only decal draws a clone
  of its host's material with the relief in it.
- `relief_pom_host_foreign.py`: the same for a host that is another object.
- `relief_pom_game_tangent.py`: the decal's tangent frame, from the game's tangents.

The rules of each step: `blender_addon/docs/agents/material-pipeline.md`.

## Known faults and checks

- **Relief decal faces drawn as glass (jagged triangles at a lens edge).** A MeshDecal is a
  deferred decal: only opaque G-buffer surfaces get it, never a forward-drawn transparent one
  (glass, holograms: `templates.FORWARD_TRANSPARENT_FAMILIES`).
  `_material_is_mesh_decal_host_candidate` rejects those families, so a decal frame around a lens
  binds to the hull, not the lens (WOR-2488).
- **Small decals need LOD0**: those on HUDs and weapons are culled at LOD1.
- **A wrong parallax direction does not show in a still.** Orbit the view, and compare the UV
  winding of the faces that look wrong with the others.

## The old node group

Until WOR-3992 the add-on also had a port of the StarFab `POM_Vector` group
(`resources/pom_library.blend`, `StarBreaker POM [<image>] [REPEAT]`). A file saved with an older
add-on can still have these groups. They work without add-on code: each node has its values, and
the mesh has the `starbreaker_bitangent_sign` attribute that they read. The add-on only removes
the unused ones (`validators.py`) and merges doubles after an append (`shared_groups.py`). For the
old code and its runbook, see the git history of this file.
