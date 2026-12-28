# StarBreaker Blender Add-on

This add-on works with decomposed StarBreaker exports in Blender (5.1 or newer). The exporter writes a finished `scene.blend`, with every material. The add-on gives it controls: paint, lighting mode, light states, glow, wear, animations, and the character builder.

## What It Reads

- `Packages/<package>/scene.blend`: the assembled scene the exporter writes for Blender
- `Packages/<package>/scene.json`: scene graph, attachment relationships, interior placements, lights, animations, and character customization
- `Packages/<package>/paints.json`: the names of the paints
- `Packages/<package>/item_*.blend`: the finished materials of clothes and gear that a character changes to

The add-on makes no material. If a material is wrong, or the panel says that a file is from an old or unfinished export, export it again. The full contract is in `../docs/decomposed-export-contract.md`.

## Features

- paint switching from the paint table in the file
- two lighting modes: Realistic and Game match
- glow, wear, season and relief depth sliders
- character builder: outfits, gear, face and body controls
- light-state switching across the authored CryEngine states (default, auxiliary, emergency, cinematic)
- animation controls: snap a clip to its first or last frame, or insert it as an action
- **Flight Pose** button: gear up, VTOL off, mining or tractor arm in, wings and fins out, cargo tray in; **Bind Pose** puts the ship back

- metadata inspection and raw JSON dumping for imported objects and materials

## Blender Usage

Install the `starbreaker_addon` folder as a legacy add-on (copy it into Blender's user `scripts/addons/` folder, or zip it and use Install from Disk), enable it, then use the `StarBreaker` tab in the 3D View sidebar (N-panel).

Typical flow:

1. Export with `starbreaker entity export <name> <export root> --kind decomposed` (or `chf to-package` / `armour export --kind package`).
2. Open `Packages/<package>/scene.blend`. It is ready to use.
3. Select any object under the package root.
4. Use **Apply Paint** to switch the paint, the light-state buttons to switch lighting, and the animation list to pose or play clips.
5. Use **Dump Metadata** to inspect the scene-instance or material contract in Blender text datablocks.

Weapons and characters have no paint table. Each paint of a weapon or an armour part is a separate object in the game: export the object that has the paint. A character has no other paints.

## Rendering Interiors in Cycles

The add-on does not change your render settings. Blender's default keeps Cycles adaptive sampling on (Noise Threshold 0.01), and that can make interiors too dark. A cockpit or room often gets its light from one small lamp among hundreds in the ship. The light tree picks that lamp rarely, so a pixel can reach the noise threshold and stop sampling before it gets a hit. On the Hyun cockpit the ceiling rendered at 0.4× its brightness at 1024 samples.

For final renders of interiors, turn adaptive sampling off (Render Properties > Sampling > Render > Noise Threshold unchecked), or lower the Noise Threshold a lot (for example to 0.001) and raise Min Samples. Leave it on for viewport previews if you want them fast.

Keep denoise on, with the denoiser on the GPU (Render Properties > Sampling > Render > Denoise: OpenImageDenoise, Use GPU). An exported `scene.blend` already has these two settings. 64 samples is usually enough; do not go past 256. Speckle in a dim interior is sample noise, and the denoiser removes it. More samples do not. If a surface is still noisy at 256 samples with denoise, the cause is in the scene or the light sampling.

## Validation

The pure-Python suite under `tests/` stubs `bpy` and builds most of its inputs in the tests themselves (some manifest tests read a decomposed export at `../../ships/` and skip without it); run it with `python3 -m unittest discover -s tests -q` from this folder. Agent and deploy guidance is in [AGENTS.md](AGENTS.md).
