//! The light of the sky and of the sun for everything inside the air of a planet: the ground of an area, its rocks, trees and
//! plants, and a ship that the user adds.
//!
//! The game gives both to each pixel. Here the shell of the air does it, in Cycles only ([`Library::lights_inside`]): each ray
//! from a surface that finds the sky meets the inner side of the shell. The way back along the ray is the place of that surface,
//! and two images have the two lights for its height in the air and the height of the sun there ([`Library::light_at_height`]). So
//!
//! - a ray for the light from all around gets the light of the sky, equal from all directions. What stands in the way blocks it;
//! - a ray to the sun lamp loses what the air takes from the sun, and what the clouds take.
//!
//! On a body with clouds the first of the two is only for clouds that are off (`clouds_3d`). Else the ray sees what a camera at its start would see: the sky with the shadow of
//! the clouds in it, and the clouds ([`crate::planet_clouds_way`]). The game does so near the camera: a small picture of the surroundings, the planet
//! probe, lights the ground in place of the light of the sky (`MergedTiledShading`, WOR-5073). Without the clouds the ground under them is too blue.
//!
//! For the clouds on the way to the sun the shell goes through the volume ([`Library::sun_under_clouds`], WOR-5082). The flat layer ([`crate::planet_clouds`]) has no small holes, and let
//! only 0.6 to 0.8 of the sunlight of the game through on the ground under clouds. It still gives the shadow while the clouds are off, and in EEVEE.
//!
//! No material needs to know of it, and both follow the lamp, because the shell does. The ground then must not have the two in
//! its own material too. In EEVEE no ray meets the shell, so the ground keeps them there: each of the two materials has a
//! second output for Cycles ([`Library::cycles_output`]).

use std::f64::consts::PI;

use starbreaker_blend::node_tree::SocketRef;

use crate::builder::{Builder, Operand, Setting};
use crate::library::Library;
use crate::planet_air::{AirSeen, AirShell};
use crate::planet_air_inside::AirInside;
use crate::planet_air_shadow::CloudShade;

impl Library {
    /// The inner side of the shell for Cycles. `sky` is the shader that the camera sees. A ray that starts outside the air gets
    /// nothing. `shade`: the clouds of the body, and a socket that is 1 if they are on. `None` for a body with none.
    pub(crate) fn lights_inside(
        &mut self, builder: &mut Builder, shell: &AirShell, inside: &AirInside, sky: SocketRef, shade: Option<(&CloudShade, SocketRef)>,
    ) -> SocketRef {
        let geometry = builder.add("ShaderNodeNewGeometry");
        let [position, back] = ["Position", "Incoming"].map(|name| builder.output(geometry, name));
        let path = builder.add("ShaderNodeLightPath");
        let [length, is_shadow, is_camera] = ["Ray Length", "Is Shadow Ray", "Is Camera Ray"].map(|name| builder.output(path, name));
        let back = builder.scaled(back.into(), length.into(), "");
        let start = builder.vector("ADD", &[position.into(), back.into()], "Start Of Ray");
        let in_shell = builder.add("ShaderNodeVectorTransform");
        for (setting, value) in [("vector_type", "POINT"), ("convert_from", "WORLD"), ("convert_to", "OBJECT")] {
            builder.set(in_shell, setting, Setting::Text(value));
        }
        builder.link(start, (in_shell, 0));
        let radius = builder.measure("LENGTH", &[(in_shell, 0).into()], "");
        let starts_inside = builder.number("GREATER_THAN", &[(shell.top * shell.ground_radius).into(), radius.into()], "Starts In Air");
        // +Z of the shell points to the sun.
        let [sun, light] = self.light_at_height(builder, inside, (in_shell, 0), 0);

        let light = builder.vector("MULTIPLY", &[light.into(), shell.sun.map(|light| light / PI).into()], "");
        let light = builder.scaled(light.into(), starts_inside.into(), "Sky On All");
        let dims = builder.number("MULTIPLY", &[starts_inside.into(), is_shadow.into()], "");
        let through = builder.mixed([1.0; 3].into(), sun.into(), dims, "Sun On All");
        let mut lit = builder.shows_air(&AirSeen { through, light });
        let sees_sky = match shade {
            Some((clouds, is_on)) => {
                let under_clouds = self.sun_under_clouds(builder, clouds, is_on, (in_shell, 0), inside.ground_radius);
                let under_clouds = builder.scaled(through.into(), under_clouds.into(), "Sun Under Clouds");
                let shaded = builder.add("ShaderNodeBsdfTransparent");
                builder.link(under_clouds, (shaded, 0));
                // Cycles works out only the shader that it takes, so no other ray pays for the way through the clouds.
                let has_shade = builder.number("MULTIPLY", &[dims.into(), is_on.into()], "To Sun With Clouds");
                lit = builder.mix_shader(has_shade, lit, (shaded, 0), "Shadow Of Clouds");
                let bounces = builder.sees_all_around(is_on.into());
                builder.number("MAXIMUM", &[is_camera.into(), bounces.into()], "Sees Sky")
            }
            None => is_camera,
        };
        builder.mix_shader(sees_sky, lit, sky, "Light Or Sky")
    }

    /// An output that Cycles takes in place of the one for all engines.
    pub(crate) fn cycles_output(&mut self, builder: &mut Builder, surface: SocketRef) {
        let output = builder.add("ShaderNodeOutputMaterial");
        builder.set(output, "target", Setting::Text("CYCLES"));
        builder.link(surface, (output, 0));
    }
}

impl Builder<'_> {
    /// 1 for a ray that brings a surface the light from all around, where that light has the clouds in it: `is_on` is 1 if they are on.
    pub(crate) fn sees_all_around(&mut self, is_on: Operand) -> SocketRef {
        let path = self.add("ShaderNodeLightPath");
        let is_diffuse = self.output(path, "Is Diffuse Ray");
        self.number("MULTIPLY", &[is_diffuse.into(), is_on], "Sees All Around")
    }

    /// `shader` for all rays but those to a lamp, which it lets through.
    pub(crate) fn with_no_shadow(&mut self, shader: SocketRef) -> SocketRef {
        let path = self.add("ShaderNodeLightPath");
        let is_shadow = self.output(path, "Is Shadow Ray");
        let clear = (self.clear(""), 0);
        self.mix_shader(is_shadow, shader, clear, "No Shadow")
    }

    /// `first` where `part` is 0, `second` where it is 1.
    pub(crate) fn mix_shader(&mut self, part: SocketRef, first: SocketRef, second: SocketRef, label: &str) -> SocketRef {
        let mix = self.labelled("ShaderNodeMixShader", label);
        for (index, from) in [part, first, second].into_iter().enumerate() {
            self.link(from, (mix, index));
        }
        (mix, 0)
    }
}

#[cfg(test)]
pub(crate) mod tests;
