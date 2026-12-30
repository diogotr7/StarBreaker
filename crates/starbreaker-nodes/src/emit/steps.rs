//! The mesh steps of a graph, which stand for its screen derivatives: [`Body::step`].
//!
//! The port of the `_attribute_*_step_*` functions in `importer/graph_emit.py` at the tag
//! `last-material-builder`, which has the reasons. The exporter writes the steps as point
//! attributes (`mesh_steps.rs`).

use starbreaker_blend::node_tree::SocketRef;
use starbreaker_shadergraph::MeshAttribute;

use super::{number, Body, GEOMETRY};

/// The name in the contract, and the attribute of the mesh.
fn names(step: MeshAttribute) -> (&'static str, &'static str) {
    match step {
        MeshAttribute::PositionStepX => ("position_step_x", "starbreaker_step_x"),
        MeshAttribute::PositionStepY => ("position_step_y", "starbreaker_step_y"),
        MeshAttribute::UvStepX => ("uv_step_x", "starbreaker_uv_step_x"),
        MeshAttribute::UvStepY => ("uv_step_y", "starbreaker_uv_step_y"),
        MeshAttribute::Uv2StepX => ("uv2_step_x", "starbreaker_uv2_step_x"),
        MeshAttribute::Uv2StepY => ("uv2_step_y", "starbreaker_uv2_step_y"),
        other => unreachable!("{other:?} is no mesh step"),
    }
}

impl Body<'_, '_> {
    pub(super) fn step(&mut self, step: MeshAttribute) -> SocketRef {
        match step {
            MeshAttribute::PositionStepX => self.world_step(step),
            MeshAttribute::PositionStepY => {
                let world = self.world_step(step);
                self.turned(world, "Position Step Y")
            }
            MeshAttribute::UvStepY => {
                let stored = self.stored_step(step);
                self.turned(stored, "UV Step Y")
            }
            MeshAttribute::Uv2StepY => {
                let stored = self.stored_step(step);
                self.turned(stored, "UV2 Step Y")
            }
            _ => self.stored_step(step),
        }
    }

    fn stored_step(&mut self, step: MeshAttribute) -> SocketRef {
        let (text, attribute) = names(step);
        let node = self.attribute_node(text, "GEOMETRY", attribute);
        self.builder.output(node, "Vector")
    }

    /// A step of the position in world axes, made one time in the group.
    fn world_step(&mut self, step: MeshAttribute) -> SocketRef {
        if let Some((_, socket)) = self.world_steps.iter().find(|(made, _)| *made == step) {
            return *socket;
        }
        let node = self.transform_node(&format!("{}, world", names(step).0), "OBJECT", "WORLD");
        let stored = self.stored_step(step);
        self.builder.link(stored, (node, 0));
        self.world_steps.push((step, (node, 0)));
        (node, 0)
    }

    /// A y step, negated where the stored pair does not turn as the screen does.
    fn turned(&mut self, vector: SocketRef, text: &str) -> SocketRef {
        let sign = self.step_sign.unwrap_or_else(|| {
            let incoming = self.shared_output(GEOMETRY, "Incoming");
            let cross = self.vector_node("CROSS_PRODUCT", 2, "Step Pair Turn");
            for (index, step) in [MeshAttribute::PositionStepX, MeshAttribute::PositionStepY].into_iter().enumerate() {
                let world = self.world_step(step);
                self.builder.link(world, (cross, index));
            }
            let dot = self.dot((cross, 0), incoming, "");
            let to_camera = self.math("GREATER_THAN", &[dot.into(), number(0.0)], "");
            self.math("MULTIPLY_ADD", &[to_camera.into(), number(-2.0), number(1.0)], "Step Sign")
        });
        self.step_sign = Some(sign);
        self.scaled(vector, sign, text)
    }
}
