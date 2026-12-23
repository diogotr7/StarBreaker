# loadout_repairs.json: provenance notes

Ship parts that the game data asks for by a class that no longer exists, or
that the game shows on a hull port that no loadout names. Code:
`src/loadout_repairs.rs`. Each entry carries its own evidence.

**Before you add an entry**, look for a general rule. Two were tried for the
entries here on LIVE 4.10.2 and rejected (WOR-3195):

- *Drop the last word of a missing class name until a class exists.* It gives
  the wrong mesh for the middle and rear side turrets. On other names it
  attaches a whole ship: `RSI_Polaris_Dummy_Power_Checker` becomes
  `RSI_Polaris`, and `AEGS_Javelin_Engine_Cover_Left` becomes `AEGS_Javelin`.
- *Fill an empty hull port from the data.* Neither the Javelin loadout nor its
  vehicle file names the six `hardpoint_thruster_centre_*_upper` nodes, so
  nothing in the data says which item belongs there.

**Rotation of an addition.** `rotation` is optional: Euler degrees about the
port's own axes, the same as an item port offset. Use it only when the hull node
does not give the angle that the game shows. The six Javelin pods have
`[-52, 0, 0]` (WOR-3341, WOR-3342):

- *No angle in the data.* The rest rotations of the joints in the thruster mesh
  are zero, the thruster item names no joint, and the hull node only has the 20
  degree tilt of the panel.
- *Measured.* A camera was matched to 14 hull points of a game picture. The
  outlines of the three left pods fit best at 50 to 55 degrees; the error is
  +/- 5 degrees. The open grille then points 72 degrees above horizontal.
- *Not proven.* The picture shows only the left side. The right side uses the
  same turn about its own mirrored node.
- *Limit.* Above 55 degrees the pod starts to touch the lower edge of its opening.

If the game gives the port its own item port definition, the rotation of that
definition is used.

**When the game changes**, an entry is skipped and logged if its class exists
again, its port is filled, or its replacement or mesh is gone. No entry is tied
to one archive build. This live check fails when an entry is out of date; remove
or correct the entry then:

    cargo test -p starbreaker-3d --test pipeline_integration_test built_in_loadout_repairs -- --ignored

Known limit: `AEGS_Javelin_PU_AI_UEE_FleetWeek_2021` names other missing side
turret classes (`*_Invulnerable`). They have no entry, so it has no side turrets.
