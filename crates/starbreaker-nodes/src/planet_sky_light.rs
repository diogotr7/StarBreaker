//! The light of the sky and of the sun for everything inside the air of a planet: the ground of an area, its rocks, trees and
//! plants, and a ship that the user adds.
//!
//! The game gives both to each pixel. Here the shell of the air does it, in Cycles only ([`Library::lights_inside`]): each ray
//! from a surface that finds the sky meets the inner side of the shell. The way back along the ray is the place of that surface,
//! and the two lower bands of the light image have the two lights for the height of the sun there. So
//!
//! - a ray for the light from all around gets the light of the sky, equal from all directions. What stands in the way blocks it;
//! - a ray to the sun lamp loses what the air takes from the sun.
//!
//! No material needs to know of it, and both follow the lamp, because the shell does. The ground then must not have the two in
//! its own material too. In EEVEE no ray meets the shell, so the ground keeps them there: each of the two materials has a
//! second output for Cycles ([`Library::cycles_output`]).

use std::f64::consts::PI;

use starbreaker_blend::node_tree::SocketRef;

use crate::builder::{Builder, Setting};
use crate::library::Library;
use crate::planet_air::{AirSeen, AirShell};

impl Library {
    /// The inner side of the shell for Cycles. `sky` is the shader that the camera sees. A ray that starts outside the air gets
    /// nothing. The two lights are those at the ground, at each height in the air.
    pub(crate) fn lights_inside(&mut self, builder: &mut Builder, shell: &AirShell, sky: SocketRef) -> SocketRef {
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
        let up = builder.vector("NORMALIZE", &[(in_shell, 0).into()], "Up At Start");
        let sun_height = builder.split("ShaderNodeSeparateXYZ", up)[2];
        let [sun, light] = self.light_at(builder, shell.light, sun_height, ["Sun Through Air", "Sky Light"]);

        let light = builder.vector("MULTIPLY", &[light.into(), shell.sun.map(|light| light / PI).into()], "");
        let light = builder.scaled(light.into(), starts_inside.into(), "Sky On All");
        let dims = builder.number("MULTIPLY", &[starts_inside.into(), is_shadow.into()], "");
        let through = builder.mixed([1.0; 3].into(), sun.into(), dims, "Sun On All");
        let lit = builder.shows_air(&AirSeen { through, light });
        builder.mix_shader(is_camera, lit, sky, "Light Or Sky")
    }

    /// An output that Cycles takes in place of the one for all engines.
    pub(crate) fn cycles_output(&mut self, builder: &mut Builder, surface: SocketRef) {
        let output = builder.add("ShaderNodeOutputMaterial");
        builder.set(output, "target", Setting::Text("CYCLES"));
        builder.link(surface, (output, 0));
    }
}

impl Builder<'_> {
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
mod tests;
