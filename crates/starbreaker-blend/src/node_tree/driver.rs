//! Drivers: an expression over properties of the active scene or of an object. A driver sets a
//! socket of a node tree ([`NodeTree::drive_output`], [`NodeTree::drive_input`]) or a property
//! of an object ([`ObjectDrivers`]).
//!
//! A variable of the scene is a Context Property, so the file needs no pointer to a scene,
//! and a group appended to another file follows that file's scene. Keep the
//! expression simple (no Python calls), so it also runs with scripts turned off.
//!
//! Blender's `driver_add` gives the curve of a driver two keys that map each value to
//! itself. These curves have them too, except those of [`ObjectDrivers::through_curves`].

use super::write::{neighbours, write_text};
use super::{check_text, NodeTree, NodeTreeError, SocketRef};
use crate::dna::{layout, Record};
use crate::{write_block, PtrAlloc};

/// `DRIVER_TYPE_PYTHON`; `DVAR_TYPE_SINGLE_PROP`, `DVAR_TYPE_CONTEXT_PROP`; `DTAR_OPTION_USE_FALLBACK`.
const DRIVER_SCRIPTED: i32 = 1;
const VARIABLE_SINGLE_PROP: i8 = 0;
const VARIABLE_CONTEXT_PROP: i8 = 4;
const TARGET_USE_FALLBACK: i16 = 1;
/// `ID_OB`, which Blender also leaves in a Context Property target.
const ID_OB: i32 = i16::from_le_bytes(*b"OB") as i32;
/// `FCURVE_VISIBLE | FCURVE_SELECTED`; `FCURVE_EXTRAPOLATE_LINEAR`; `FCURVE_SMOOTH_CONT_ACCEL`.
const CURVE_FLAG: i16 = 1 | 2;
const EXTRAPOLATE_LINEAR: i16 = 1;
const SMOOTH_CONTINUOUS: i8 = 1;
/// The keys `(value, value)` of the curve.
const IDENTITY_KEYS: [f32; 2] = [0.0, 1.0];
/// `BEZT_IPO_BEZ`; `HD_AUTO_ANIM`; `SELECT`; the easing numbers of a new key.
const KEY_BEZIER: i8 = 2;
const HANDLE_AUTO_CLAMPED: i8 = 4;
/// `BEZT_IPO_LIN`; `HD_VECT`; `FCURVE_EXTRAPOLATE_CONSTANT`.
const KEY_LINEAR: i8 = 1;
const HANDLE_VECTOR: i8 = 2;
const EXTRAPOLATE_CONSTANT: i16 = 0;
const KEY_SELECTED: i8 = 1;
const KEY_BACK: f32 = 1.70158;
const KEY_AMPLITUDE: f32 = 0.8;
const KEY_PERIOD: f32 = 4.1;
/// `sizeof(ChannelDriver.expression)` without the NUL.
const EXPRESSION_BYTES: usize = 255;

/// A name in the expression for one property.
#[derive(Debug, Clone, PartialEq)]
pub struct DriverVariable {
    pub name: String,
    /// The object that has the property. `None`: the active scene.
    pub object: Option<u64>,
    /// RNA path from the object or the scene, such as `frame_current`.
    pub data_path: String,
    /// The value when the path does not resolve; without one the driver fails.
    pub fallback: Option<f32>,
}

/// What a driver sets.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Driven {
    Output(SocketRef),
    /// Found by the name of the socket, as the settings of a node can change its number.
    Input(SocketRef),
    /// A property of the object itself.
    Property(&'static str),
}

/// A driver with its curve.
#[derive(Debug, Clone)]
pub struct Driver {
    driven: Driven,
    expression: String,
    variables: Vec<(DriverVariable, [u64; 2])>,
    /// The curve that the value goes through: straight lines between these points. Empty: the value stays as it is.
    points: Vec<[f32; 2]>,
    /// `AnimData` (only the first driver's is used), `FCurve`, its path, `ChannelDriver`, its keys.
    ptrs: [u64; 5],
}

impl Driver {
    pub(super) fn new(ptrs: &mut PtrAlloc, driven: Driven, expression: &str, variables: Vec<DriverVariable>) -> Self {
        Self {
            driven,
            expression: expression.to_string(),
            points: Vec::new(),
            ptrs: std::array::from_fn(|_| ptrs.alloc()),
            variables: variables.into_iter().map(|v| (v, std::array::from_fn(|_| ptrs.alloc()))).collect(),
        }
    }

    /// The node with the driven socket.
    pub(super) fn node(&self) -> Option<usize> {
        match self.driven {
            Driven::Output((node, _)) | Driven::Input((node, _)) => Some(node),
            Driven::Property(_) => None,
        }
    }

    pub(super) fn node_mut(&mut self) -> Option<&mut usize> {
        match &mut self.driven {
            Driven::Output((node, _)) | Driven::Input((node, _)) => Some(node),
            Driven::Property(_) => None,
        }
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
        match self.driven {
            Driven::Output(socket) => _ = tree.socket(socket, "output")?,
            Driven::Input(socket) => _ = tree.socket(socket, "input")?,
            Driven::Property(_) => {}
        }
        check_text("driver expression", &self.expression, EXPRESSION_BYTES)?;
        for (variable, _) in &self.variables {
            check_text("driver variable", &variable.name, super::NAME_BYTES)?;
            check_text("driver path", &variable.data_path, usize::MAX)?;
        }
        Ok(())
    }

    /// The RNA path of the driven value, from the tree or the object.
    fn rna_path(&self, tree: Option<&NodeTree>) -> String {
        let node = |index: usize| &tree.expect("only a tree has sockets").nodes[index];
        let quoted = |text: &str| text.replace('\\', "\\\\").replace('"', "\\\"");
        match self.driven {
            Driven::Output((index, socket)) => {
                format!("nodes[\"{}\"].outputs[{socket}].default_value", quoted(&node(index).name))
            }
            Driven::Input((index, socket)) => {
                let node = node(index);
                format!("nodes[\"{}\"].inputs[\"{}\"].default_value", quoted(&node.name), quoted(&node.inputs[socket].name))
            }
            Driven::Property(path) => path.to_string(),
        }
    }
}

impl NodeTree {
    /// Each driver: what it drives, its expression and its variables.
    pub fn drivers(&self) -> impl Iterator<Item = (Driven, &str, Vec<&DriverVariable>)> {
        self.drivers.iter().map(|d| (d.driven, &*d.expression, d.variables.iter().map(|(variable, _)| variable).collect()))
    }

    /// The tree's `AnimData` and everything below it.
    pub(super) fn write_drivers(&self, out: &mut dyn crate::BlendSink) {
        write_anim_data(out, &self.drivers, Some(self));
    }
}

/// The drivers of properties of one object.
#[derive(Debug, Clone)]
pub struct ObjectDrivers(Vec<Driver>);

impl ObjectDrivers {
    /// Drive each property of `paths` by the same expression over `variable`.
    pub fn new(ptrs: &mut PtrAlloc, paths: &[&'static str], expression: &str, variable: &DriverVariable) -> Self {
        Self(paths.iter().map(|path| Driver::new(ptrs, Driven::Property(path), expression, vec![variable.clone()])).collect())
    }

    /// Drive each property by a variable that goes through a curve: straight lines between its points, and level after its ends.
    pub fn through_curves(ptrs: &mut PtrAlloc, curves: Vec<(&'static str, DriverVariable, Vec<[f32; 2]>)>) -> Self {
        let driver = |(path, variable, points): (_, DriverVariable, _)| {
            let expression = variable.name.clone();
            Driver { points, ..Driver::new(ptrs, Driven::Property(path), &expression, vec![variable]) }
        };
        Self(curves.into_iter().map(driver).collect())
    }

    /// The address of the `AnimData`, for `Object.adt`.
    pub fn anim_data_ptr(&self) -> u64 {
        self.0.first().map_or(0, Driver::anim_data_ptr)
    }

    /// Write the blocks among the data of the object.
    pub fn write(&self, out: &mut dyn crate::BlendSink) {
        write_anim_data(out, &self.0, None);
    }
}

fn write_anim_data(out: &mut dyn crate::BlendSink, drivers: &[Driver], tree: Option<&NodeTree>) {
    let Some(first) = drivers.first() else { return };
    let curves: Vec<u64> = drivers.iter().map(|d| d.ptrs[1]).collect();
    let mut anim = Record::new("AnimData");
    anim.list("drivers", &curves).f32("act_influence", 1.0);
    anim.write(out, b"DATA", first.anim_data_ptr());

    for (i, driver) in drivers.iter().enumerate() {
        let [_, curve_ptr, path_ptr, driver_ptr, keys_ptr] = driver.ptrs;
        let (prev, next) = neighbours(&curves, i);
        let (keys, extend): (Vec<Record>, _) = match driver.points.as_slice() {
            [] => (IDENTITY_KEYS.map(identity_key).into(), EXTRAPOLATE_LINEAR),
            points => (points.iter().map(|point| linear_key(*point)).collect(), EXTRAPOLATE_CONSTANT),
        };
        let count = keys.len();
        let mut curve = Record::new("FCurve");
        curve
            .ptr("next", next)
            .ptr("prev", prev)
            .ptr("driver", driver_ptr)
            .ptr("bezt", keys_ptr)
            .i32("totvert", count as i32)
            .i32("active_keyframe_index", count as i32 - 1)
            .i16("flag", CURVE_FLAG)
            .i16("extend", extend)
            .i8("auto_smoothing", SMOOTH_CONTINUOUS)
            .ptr("rna_path", path_ptr);
        curve.write(out, b"DATA", curve_ptr);
        write_text(out, path_ptr, &driver.rna_path(tree));
        let keys: Vec<u8> = keys.into_iter().flat_map(Record::into_bytes).collect();
        write_block(out, b"DATA", layout("BezTriple").sdna_index, keys_ptr, count as u32, &keys);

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

/// The key at `(value, value)`; its handles end a third of the way to its neighbours.
fn identity_key(value: f32) -> Record {
    let handles = [value - 1.0 / 3.0, value, value + 1.0 / 3.0];
    let mut key = Record::new("BezTriple");
    key.floats("vec", &handles.map(|at| [at, at, 0.0]).concat())
        .i8("ipo", KEY_BEZIER)
        .i8("h1", HANDLE_AUTO_CLAMPED)
        .i8("h2", HANDLE_AUTO_CLAMPED)
        .i8("f1", KEY_SELECTED)
        .i8("f2", KEY_SELECTED)
        .i8("f3", KEY_SELECTED)
        .f32("back", KEY_BACK)
        .f32("amplitude", KEY_AMPLITUDE)
        .f32("period", KEY_PERIOD);
    key
}

/// A key with a straight line to the next one, which does not use the handles.
fn linear_key([x, y]: [f32; 2]) -> Record {
    let mut key = identity_key(0.0);
    key.floats("vec", &[x, y, 0.0].repeat(3)).i8("ipo", KEY_LINEAR).i8("h1", HANDLE_VECTOR).i8("h2", HANDLE_VECTOR);
    key
}

fn write_variable(out: &mut dyn crate::BlendSink, variable: &DriverVariable, ptr: u64, path_ptr: u64, (prev, next): (u64, u64)) {
    let mut target = Record::new("DriverTarget");
    target.ptr("rna_path", path_ptr).i32("idtype", ID_OB); // context_property 0 = the active scene
    if let Some(object) = variable.object {
        target.ptr("id", object);
    }
    if let Some(fallback) = variable.fallback {
        target.i16("options", TARGET_USE_FALLBACK).f32("fallback_value", fallback);
    }
    let kind = if variable.object.is_some() { VARIABLE_SINGLE_PROP } else { VARIABLE_CONTEXT_PROP };
    let mut r = Record::new("DriverVar");
    r.ptr("next", next)
        .ptr("prev", prev)
        .text("name", &variable.name)
        .first_element("targets", &target)
        .i8("num_targets", 1)
        .i8("type", kind);
    r.write(out, b"DATA", ptr);
}
