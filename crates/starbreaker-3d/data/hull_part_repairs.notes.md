# hull_part_repairs.json: provenance notes

Hull parts that a vehicle file declares, that the hull mesh does not have, and
that another mesh of the same ship still ships. Code:
`src/pipeline/hull_parts.rs`. Values were read from LIVE 4.10.2 (WOR-3110).

- `min` and `max` are the box of the part in metres from the ship origin, at
  full detail (LOD 0). Every export level takes the part at full detail. They
  pick one loose part (triangles that share corners) of `node`, and prove that
  it is still the same part.
- Decals that lie on the part come with it. Other loose parts in the box do not:
  they belong to the old copy of the hull.
- Each material is found by its name in the hull's own material file, so the
  part takes the ship's paint.

**Before you add an entry**, look for a general rule. For the Javelin, "a
declared part without a node" says that a part is missing, but nothing in the
data says which loose part of the other hull it is: those parts have no name.

**When the game changes**, a part is skipped and logged if the hull has a node
of that name, or if no loose part fills the box. This live check then fails;
remove or correct the entry:

    cargo test -p starbreaker-3d --lib hull_parts -- --ignored
