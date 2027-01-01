//! The bumps and the smoothness that the ground textures of an area give to the ground: [`Library::ground_bumps`].
//!
//! The rule of the game (`LayerAttribs_CombineLayerAsDetail` of the shader `layerDetail`, measured in WOR-4945): the texture is a detail on a ground that has a
//! smoothness of its own. The rougher that ground is, the stronger are the bumps and the roughness of the texture. Both fade out with the colour.
//!
//! [`Builder::bumped_normal`] puts a bump of any texture on the ground. [`Builder::along_ground`] is the way that the flat mapping from the pole has there.

use starbreaker_blend::node_tree::SocketRef;

use crate::builder::{Builder, Setting};
use crate::library::Library;
use crate::surface::TextureFile;

/// The layer of an area with the smoothness of the ground without its textures: that of the near colour table in red, and with the middle table in green.
pub const GROUND_GLOSS: &str = "Ground Gloss";
/// The smoothness of a texture that leaves the roughness of the ground as it is: a constant of the shader.
const PLAIN_GLOSS: f64 = 0.5;
/// The bump image has 128 for a normal that leans to no side, and 127 steps to each side.
const NO_LEAN: f64 = 128.0 / 127.0;
const LEAN: f64 = 255.0 / 127.0;

/// The ground that the bumps lie on.
pub(crate) struct UnderBumps {
    pub smoothness: SocketRef,
    /// How much of the texture is there, 0 to 1.
    pub part: SocketRef,
    /// The direction from the centre of the body, in the axes of the object.
    pub up: SocketRef,
}

/// What the ground is beside its colour.
#[derive(Debug, Clone, Copy)]
pub(crate) struct GroundFinish {
    /// In the axes of the scene.
    pub normal: SocketRef,
    pub smoothness: SocketRef,
}

impl Library {
    /// The texel of the bump image at `address`, on the ground. Red and green are the normal along `u` and `v` of the texture, and blue is its smoothness.
    pub(crate) fn ground_bumps(&mut self, builder: &mut Builder, image: &str, address: SocketRef, under: &UnderBumps) -> GroundFinish {
        let texel = self.one_texel(builder, &TextureFile::data(image.to_owned()), address, "Ground Bumps");
        let (lean, rise, gloss) = unpacked_bump(builder, texel);

        let ground = builder.roughness(under.smoothness, "Roughness Of The Ground");
        let strength = builder.number("SQRT", &[under.part.into()], "");
        let strength = builder.number("MULTIPLY", &[strength.into(), ground.into()], "");
        let strength = builder.number("DIVIDE", &[strength.into(), ((1.0 - PLAIN_GLOSS) * (1.0 - PLAIN_GLOSS)).into()], "Strength Of The Bumps");

        let lean = builder.scaled(lean.into(), strength.into(), "");
        let side = builder.along_ground(under.up, lean);
        let normal = builder.bumped_normal(under.up, side, rise);

        // The squares of the two roughnesses add up.
        let detail = builder.roughness(gloss, "Roughness Of The Texture");
        let detail = builder.number("MULTIPLY", &[detail.into(), strength.into()], "");
        let detail = builder.number("MULTIPLY", &[detail.into(), detail.into()], "");
        let ground = builder.number("MULTIPLY", &[ground.into(), ground.into()], "");
        let gone = builder.number("SUBTRACT", &[1.0.into(), under.part.into()], "");
        let both = builder.number("MULTIPLY_ADD", &[ground.into(), gone.into(), detail.into()], "");
        let root = builder.number("POWER", &[both.into(), 0.25.into()], "");
        let smoothness = builder.number("SUBTRACT", &[1.0.into(), root.into()], "");
        // On a rough ground the rule goes under 0, and the game has no such smoothness.
        let smoothness = builder.number("MAXIMUM", &[smoothness.into(), 0.0.into()], "Smoothness With Ground Texture");
        GroundFinish { normal, smoothness }
    }
}

/// The normal of a texel of a bump image: its part along `u` and `v` of the texture, and the part up. The third is the smoothness.
pub(crate) fn unpacked_bump(builder: &mut Builder, texel: SocketRef) -> (SocketRef, SocketRef, SocketRef) {
    let [_, _, gloss] = builder.split("ShaderNodeSeparateColor", texel);
    let lean = builder.vector("MULTIPLY_ADD", &[texel.into(), [LEAN, LEAN, 0.0].into(), [-NO_LEAN, -NO_LEAN, 0.0].into()], "Normal Along U And V");
    let flat = builder.measure("DOT_PRODUCT", &[lean.into(), lean.into()], "");
    let rise = builder.number("SUBTRACT", &[1.0.into(), flat.into()], "");
    // Blender's square root of a number under 0 is 0.
    let rise = builder.number("SQRT", &[rise.into()], "Normal Up");
    (lean, rise, gloss)
}

impl Builder<'_> {
    /// The square of what is missing to a smoothness of 1.
    fn roughness(&mut self, smoothness: SocketRef, label: &str) -> SocketRef {
        let rest = self.number("SUBTRACT", &[1.0.into(), smoothness.into()], "");
        self.number("MULTIPLY", &[rest.into(), rest.into()], label)
    }

    /// The way along the ground, at the direction `up` from the centre of the body, of a way on the flat mapping from the pole. `flat` has its `u` and `v`, and 0.
    pub(crate) fn along_ground(&mut self, up: SocketRef, flat: SocketRef) -> SocketRef {
        // The mapping keeps angles, so this is the turn from the nearer pole to `up`.
        let [_, _, z] = self.split("ShaderNodeSeparateXYZ", up);
        let pole = self.number("SIGN", &[z.into()], "");
        let pole = self.scaled([0.0, 0.0, 1.0].into(), pole.into(), "Nearer Pole");
        let middle = self.vector("ADD", &[up.into(), pole.into()], "");
        let along = self.measure("DOT_PRODUCT", &[flat.into(), up.into()], "");
        let height = self.number("ABSOLUTE", &[z.into()], "");
        let height = self.number("ADD", &[height.into(), 1.0.into()], "");
        let along = self.number("DIVIDE", &[along.into(), height.into()], "");
        let back = self.scaled(middle.into(), along.into(), "");
        self.vector("SUBTRACT", &[flat.into(), back.into()], "Along The Ground")
    }

    /// The normal of the ground with a bump on it, in the axes of the scene: `AddDetailNormals` of the shader. The bump is a normal for level ground: `side` is its
    /// part along the ground and `rise` that along `up`. `side` and `up` are in the axes of the object, and `up` has the length 1.
    pub(crate) fn bumped_normal(&mut self, up: SocketRef, side: SocketRef, rise: SocketRef) -> SocketRef {
        let geometry = self.add("ShaderNodeNewGeometry");
        let ground = self.output(geometry, "Normal");
        let ground = self.turned(ground, ["WORLD", "OBJECT"], "Normal Of The Ground");
        let both = self.vector("ADD", &[ground.into(), up.into()], "");
        // The bump, turned by half around `up`.
        let bump = self.scaled(up.into(), rise.into(), "");
        let bump = self.vector("SUBTRACT", &[bump.into(), side.into()], "");
        let first = self.measure("DOT_PRODUCT", &[both.into(), bump.into()], "");
        let second = self.measure("DOT_PRODUCT", &[both.into(), up.into()], "");
        let first = self.scaled(both.into(), first.into(), "");
        let second = self.scaled(bump.into(), second.into(), "");
        let normal = self.vector("SUBTRACT", &[first.into(), second.into()], "");
        let normal = self.turned(normal, ["OBJECT", "WORLD"], "");
        self.vector("NORMALIZE", &[normal.into()], "Bumped Normal")
    }

    /// A direction in other axes. The object has no scale, so a normal is a direction like any other.
    pub(crate) fn turned(&mut self, direction: SocketRef, [from, to]: [&str; 2], label: &str) -> SocketRef {
        let node = self.labelled("ShaderNodeVectorTransform", label);
        for (setting, value) in [("vector_type", "VECTOR"), ("convert_from", from), ("convert_to", to)] {
            self.set(node, setting, Setting::Text(value));
        }
        self.link(direction, (node, 0));
        (node, 0)
    }
}

#[cfg(test)]
mod tests;
