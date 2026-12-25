//! Drivers of a node tree: an expression over properties of the active scene.
//!
//! Each variable is a Context Property, so the file needs no pointer to a scene,
//! and a group appended to another file follows that file's scene. Keep the
//! expression simple (no Python calls), so it also runs with scripts turned off.

use super::write::{neighbours, write_text};
use super::{check_text, NodeTree, NodeTreeError, SocketRef};
use crate::dna::Record;
use crate::PtrAlloc;

/// `DRIVER_TYPE_PYTHON`; `DVAR_TYPE_CONTEXT_PROP`; `DTAR_OPTION_USE_FALLBACK`.
const DRIVER_SCRIPTED: i32 = 1;
const VARIABLE_CONTEXT_PROP: i8 = 4;
const TARGET_USE_FALLBACK: i16 = 1;
/// `ID_OB`, which Blender leaves in a Context Property target.
const ID_OB: i32 = i16::from_le_bytes(*b"OB") as i32;
/// `FCURVE_VISIBLE`.
const CURVE_VISIBLE: i16 = 1;
/// `sizeof(ChannelDriver.expression)` without the NUL.
const EXPRESSION_BYTES: usize = 255;

/// A name in the expression for one property of the active scene.
#[derive(Debug, Clone, PartialEq)]
pub struct DriverVariable {
    pub name: String,
    /// RNA path from the scene, such as `frame_current`.
    pub data_path: String,
    /// The value when the path does not resolve; without one the driver fails.
    pub fallback: Option<f32>,
}

/// A driver on the value of one node output.
#[derive(Debug, Clone)]
pub struct Driver {
    socket: SocketRef,
    expression: String,
    variables: Vec<(DriverVariable, [u64; 2])>,
    /// `AnimData` (only the first driver's is used), `FCurve`, its path, `ChannelDriver`.
    ptrs: [u64; 4],
}

impl Driver {
    pub(super) fn new(ptrs: &mut PtrAlloc, socket: SocketRef, expression: &str, variables: Vec<DriverVariable>) -> Self {
        Self {
            socket,
            expression: expression.to_string(),
            ptrs: std::array::from_fn(|_| ptrs.alloc()),
            variables: variables.into_iter().map(|v| (v, std::array::from_fn(|_| ptrs.alloc()))).collect(),
        }
    }

    pub(super) fn socket(&self) -> SocketRef {
        self.socket
    }

    pub(super) fn node_mut(&mut self) -> &mut usize {
        &mut self.socket.0
    }

    /// Give each block a new address.
    pub(super) fn renew(&mut self, ptrs: &mut PtrAlloc) {
        self.ptrs = std::array::from_fn(|_| ptrs.alloc());
        self.variables.iter_mut().for_each(|(_, blocks)| *blocks = std::array::from_fn(|_| ptrs.alloc()));
    }

    pub(super) fn anim_data_ptr(&self) -> u64 {
        self.ptrs[0]
    }

    pub(super) fn check(&self, tree: &NodeTree) -> Result<(), NodeTreeError> {
        tree.socket(self.socket, "output")?;
        check_text("driver expression", &self.expression, EXPRESSION_BYTES)?;
        for (variable, _) in &self.variables {
            check_text("driver variable", &variable.name, super::NAME_BYTES)?;
            check_text("driver path", &variable.data_path, usize::MAX)?;
        }
        Ok(())
    }

    /// The RNA path of the driven value, from the tree.
    fn rna_path(&self, tree: &NodeTree) -> String {
        let name = tree.nodes[self.socket.0].name.replace('\\', "\\\\").replace('"', "\\\"");
        format!("nodes[\"{name}\"].outputs[{}].default_value", self.socket.1)
    }
}

impl NodeTree {
    /// Each driver: the output that it drives, its expression and its variables.
    pub fn drivers(&self) -> impl Iterator<Item = (SocketRef, &str, Vec<&DriverVariable>)> {
        self.drivers.iter().map(|d| (d.socket, &*d.expression, d.variables.iter().map(|(variable, _)| variable).collect()))
    }

    /// The tree's `AnimData` and everything below it.
    pub(super) fn write_drivers(&self, out: &mut Vec<u8>) {
        let Some(first) = self.drivers.first() else { return };
        let curves: Vec<u64> = self.drivers.iter().map(|d| d.ptrs[1]).collect();
        let mut anim = Record::new("AnimData");
        anim.list("drivers", &curves).f32("act_influence", 1.0);
        anim.write(out, b"DATA", first.anim_data_ptr());

        for (i, driver) in self.drivers.iter().enumerate() {
            let [_, curve_ptr, path_ptr, driver_ptr] = driver.ptrs;
            let (prev, next) = neighbours(&curves, i);
            let mut curve = Record::new("FCurve");
            curve
                .ptr("next", next)
                .ptr("prev", prev)
                .ptr("driver", driver_ptr)
                .i16("flag", CURVE_VISIBLE)
                .ptr("rna_path", path_ptr);
            curve.write(out, b"DATA", curve_ptr);
            write_text(out, path_ptr, &driver.rna_path(self));

            let variables: Vec<u64> = driver.variables.iter().map(|(_, ptrs)| ptrs[0]).collect();
            let mut channel = Record::new("ChannelDriver");
            channel.list("variables", &variables).text("expression", &driver.expression).i32("type", DRIVER_SCRIPTED);
            channel.write(out, b"DATA", driver_ptr);
            for (j, (variable, [ptr, path_ptr])) in driver.variables.iter().enumerate() {
                write_variable(out, variable, *ptr, *path_ptr, neighbours(&variables, j));
                write_text(out, *path_ptr, &variable.data_path);
            }
        }
    }
}

fn write_variable(out: &mut Vec<u8>, variable: &DriverVariable, ptr: u64, path_ptr: u64, (prev, next): (u64, u64)) {
    let mut target = Record::new("DriverTarget");
    target.ptr("rna_path", path_ptr).i32("idtype", ID_OB); // context_property 0 = the active scene
    if let Some(fallback) = variable.fallback {
        target.i16("options", TARGET_USE_FALLBACK).f32("fallback_value", fallback);
    }
    let mut r = Record::new("DriverVar");
    r.ptr("next", next)
        .ptr("prev", prev)
        .text("name", &variable.name)
        .first_element("targets", &target)
        .i8("num_targets", 1)
        .i8("type", VARIABLE_CONTEXT_PROP);
    r.write(out, b"DATA", ptr);
}
