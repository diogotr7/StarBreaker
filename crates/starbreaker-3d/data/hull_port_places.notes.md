# hull_port_places.json: provenance notes

Item ports that a ship fills and whose place the game files do not give. Code:
`src/pipeline/port_nodes.rs`. The hull's own node, then its `dmg/` copy, always
come first. Values were measured in LIVE 5.0.205 (WOR-3454).

- `place` is the port in ship space: three rows of rotation, then the position
  in metres.
- `same_shape_in` is a hull that has the same ports, in a recess of the same
  shape. The place was measured from it: the recess surface was fitted to the
  hull (flat faces only, skin left out), and the port was moved with it. Left
  and right were fitted as one mirror pair; alone they differ by 1.5 mm.

**Before you add an entry**, prove both of these and write it in `evidence`:

- The place is in none of these: the hull nodes, the `dmg/` copy, the vehicle
  XML, the DataCore item ports. If one of them has it, read it from there.
- The recess is on this hull, at this place. Do not copy the place from a sister
  ship: the Starlancer TAC has its recess 1.9 m further aft than the MAX, and
  launchers put there stick out of flat skin (WOR-3415).

**When the game changes**, this live check fails if the hull or its `dmg/` copy
now has the port, or if the recess is no longer at `place` (a move of 2 cm is
enough). Remove or correct the entry:

    STARBREAKER_TEST_P4K=<Data.p4k> cargo test -p starbreaker-3d --lib port_nodes -- --ignored --nocapture
