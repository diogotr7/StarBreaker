# Relief decals and parallax in Blender

The exporter makes these materials and meshes; the add-on makes none (WOR-3924). The parallax of a material comes from the game's
shader, as a graph that the exporter translates (`docs/shader-graph-contract.md`). When the scene
setting `starbreaker_translated_parallax` is off, the depth of that graph is 0: the material stays
the same (`blender_addon/docs/agents/importer-pipeline.md`).

## Code map

In `crates/starbreaker-nodes/src/`:

- `plan.rs`, `emit.rs`, `material.rs`: the material from the graph.
- `relief.rs`: a relief-only decal draws a clone of its host's material with the relief in it, in the decal's tangent
  frame from the game's tangents.

In `crates/starbreaker-3d/src/pipeline/blend_assembly/`:

- `decal_rules.rs`: which decals are relief-only.
- `decal_host.rs`: the host in the same mesh. `foreign_hosts.rs`, `foreign_meshes.rs`, with
  `crates/starbreaker-blend/src/relief_hosts.rs`: the host in another object.

The rules of each step: `blender_addon/docs/agents/material-pipeline.md`.

## Known faults and checks

- **Relief decal faces drawn as glass (jagged triangles at a lens edge).** A MeshDecal is a
  deferred decal: only opaque G-buffer surfaces get it, never a forward-drawn transparent one
  (glass, holograms). The host rules reject those families, so a decal frame around a lens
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
