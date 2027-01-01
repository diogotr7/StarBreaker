//! The haze of the air in front of a placed rock, tree or plant: [`Library::put_behind_air`].
//!
//! The ground has the haze in its own material ([`crate::planet`]), and a placed object needs it in its own too. That material
//! is in the file of the models, which knows neither the body nor the sun. So the modifier that places the objects gives
//! each instance two attributes with their place ([`crate::placed_objects_group`]), and the material reads these.
//!
//! The material keeps its surface for all rays that do not come from the camera. A camera ray gets a second one, dimmed by
//! what the air lets through and with the light of the air. Cycles leaves out the nodes of the side of a Mix Shader that
//! has no part, so the sum of the air costs nothing on the many shadow and bounce rays in a forest.
//!
//! The light through a leaf is a shader beside the lighting group (`translucent.rs`), so it gets a second one too.

use starbreaker_blend::node_tree::{NodeGroup, NodeTree, SocketRef, SocketValue};
use starbreaker_blend::PtrAlloc;
use starbreaker_shadergraph::LightingType;

use crate::builder::{group_node_name, Builder, Setting};
use crate::group_copy::Fed;
use crate::layout::arrange;
use crate::library::Library;
use crate::material::lighting_group_name;
use crate::planet_air_inside::AirInside;
use crate::relief::SURFACE_GROUP_PREFIX;
use crate::translucent::THROUGH_SHEET;

/// The attributes of an instance, both in the axes of the scene: the centre of the body, and the direction to the sun.
pub(crate) const AIR_CENTER: &str = "starbreaker_air_center";
pub(crate) const TO_SUN: &str = "starbreaker_to_sun";
/// The input of a lighting group that is the light of the surface itself.
const GLOW: &str = "Emission";
/// The inputs of a lighting group that say how much light the surface gives back. `Transmission` and `Refraction` are for the
/// light from behind the surface, which has the haze of its whole way already.
const GIVES_BACK: [&str; 5] = ["Albedo", "Reflectance", "Hair Colour", "Hair Colour Secondary", GLOW];

impl Library {
    /// Put the finished `tree` of a material behind the air of its planet. `false`: it has no lighting group, and does not
    /// change. The surface then has a glow for the camera: Cycles must not take its faces for lamps.
    pub fn put_behind_air(&mut self, ptrs: &mut PtrAlloc, tree: &mut NodeTree, air: &AirInside) -> bool {
        let surfaces = self.surfaces(tree);
        if surfaces.is_empty() {
            return false;
        }
        let sheets: Vec<usize> = (0..tree.nodes().len()).filter(|node| tree.node_ref(*node).idname() == THROUGH_SHEET).collect();
        let object_air = self.object_air(ptrs, air);
        let pane = lighting_group_name(LightingType::Glass, false);
        let mut builder = Builder { ptrs, tree };
        let seen = builder.tree.group_node(builder.ptrs, group_node_name(), &self.groups[object_air], [0.0; 2]);
        builder.tree.node_mut(seen).label = "Air In Front".into();
        let is_camera_ray = builder.camera_ray();
        for (surface, group) in surfaces {
            let group = &self.groups[group];
            let behind = builder.tree.group_node(builder.ptrs, group_node_name(), group, [0.0; 2]);
            builder.tree.node_mut(behind).label = "Behind Air".into();
            for (index, name) in group.inputs().map(|socket| &*socket.name).enumerate() {
                let fed = Fed::of(builder.tree, (surface, index));
                // The light from behind a pane has the light of the air in front of the pane already.
                let is_lit = name == GLOW && group.name() != pane;
                let is_black = matches!(fed, Fed::Value(SocketValue::Vector([0.0, 0.0, 0.0])));
                if !GIVES_BACK.contains(&name) || (is_black && !is_lit) {
                    builder.feed(fed, (behind, index));
                    continue;
                }
                let (operation, operands) = if is_lit { ("MULTIPLY_ADD", 3) } else { ("MULTIPLY", 2) };
                let seen_through = builder.vector_math(operation, operands, &format!("{name} Behind Air"));
                builder.feed(fed, (seen_through, 0));
                builder.link((seen, 1), (seen_through, 1));
                if is_lit {
                    builder.link((seen, 0), (seen_through, 2));
                }
                builder.link((seen_through, 0), (behind, index));
            }
            builder.for_the_camera(is_camera_ray, surface, behind);
        }
        for sheet in sheets {
            let behind = builder.labelled(THROUGH_SHEET, "Light Behind Air");
            let [colour, normal] = ["Color", "Normal"].map(|name| builder.input(sheet, name).1);
            let seen_through = builder.vector_math("MULTIPLY", 2, "Light Through The Sheet Behind Air");
            let light = Fed::of(builder.tree, (sheet, colour));
            builder.feed(light, (seen_through, 0));
            builder.link((seen, 1), (seen_through, 1));
            builder.link((seen_through, 0), (behind, colour));
            // With no link the node has the normal of the mesh.
            if let Fed::Link(from) = Fed::of(builder.tree, (sheet, normal)) {
                builder.link(from, (behind, normal));
            }
            builder.for_the_camera(is_camera_ray, sheet, behind);
        }
        arrange(tree);
        self.mark_used(tree);
        true
    }

    /// The nodes of `tree` that are a lighting group, each with its group.
    pub(crate) fn surfaces(&self, tree: &NodeTree) -> Vec<(usize, usize)> {
        tree.nodes().iter().enumerate()
            .filter_map(|(node, data)| Some((node, self.with_ptr(data.id_ptr).filter(|_| data.id_ptr != 0)?)))
            .filter(|(_, group)| self.groups[*group].name().starts_with(SURFACE_GROUP_PREFIX))
            .collect()
    }

    /// The group with the air in front of the instance that is drawn. With no attributes, as in the file of the models, there is none.
    pub(crate) fn object_air(&mut self, ptrs: &mut PtrAlloc, air: &AirInside) -> usize {
        const NAME: &str = "SB Air In Front Of Object";
        if let Some(group) = self.group(NAME) {
            return group;
        }
        let vector = SocketValue::Vector([0.0; 3]);
        let mut group = NodeGroup::new(ptrs, NAME, &[], &[("Light", vector), ("Through", vector)]);
        let output = group.output_node(ptrs, [0.0; 2]);
        let mut builder = Builder { ptrs, tree: &mut group.tree };
        let [center, to_sun] = [AIR_CENTER, TO_SUN].map(|name| {
            let node = builder.labelled("ShaderNodeAttribute", name);
            builder.set(node, "attribute_type", Setting::Text("INSTANCER"));
            builder.set(node, "attribute_name", Setting::Text(name));
            node
        });
        let geometry = builder.add("ShaderNodeNewGeometry");
        let [place, to_viewer] = ["Position", "Incoming"].map(|name| builder.output(geometry, name));
        let position = builder.vector("SUBTRACT", &[place.into(), builder.output(center, "Vector").into()], "From Centre");
        // Alpha is 0 for an attribute that is not there. The camera is then outside the air, where the group gives no light.
        let is_there = builder.output(center, "Alpha");
        let is_absent = builder.number("SUBTRACT", &[1.0.into(), is_there.into()], "No Planet");
        let far = builder.scaled([2.0 * air.top * air.ground_radius, 0.0, 0.0].into(), is_absent.into(), "");
        let position = builder.vector("ADD", &[position.into(), far.into()], "Position");
        let sight = builder.scaled(to_viewer.into(), (-1.0).into(), "Sight");
        let to_sun = builder.output(to_sun, "Vector");
        // The map of the low fog has the axes of the body.
        let [position, sight, to_sun] = match air.fog {
            Some(fog) => [(position, "Position On Body"), (sight, "Sight On Body"), (to_sun, "Sun On Body")]
                .map(|(vector, label)| builder.from_shell(vector, fog.body_axes, label)),
            None => [position, sight, to_sun],
        };
        let seen = self.air_in_front(&mut builder, air, position, sight, to_sun.into(), None);
        builder.link(seen.light, (output, 0));
        builder.link(seen.through, (output, 1));
        arrange(&mut group.tree);
        self.insert(group, None)
    }
}

impl Builder<'_> {
    /// A camera ray sees the shader `behind` where the tree had `plain`. All other rays keep `plain`.
    fn for_the_camera(&mut self, is_camera_ray: SocketRef, plain: usize, behind: usize) {
        let mix = self.labelled("ShaderNodeMixShader", "Behind Air For The Camera");
        self.tree.redirect((plain, 0), (mix, 0));
        for (index, from) in [is_camera_ray, (plain, 0), (behind, 0)].into_iter().enumerate() {
            self.link(from, (mix, index));
        }
    }
}

#[cfg(test)]
mod tests;
