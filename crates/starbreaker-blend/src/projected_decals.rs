//! The geometry of the projected decals of a scene, bit for bit as the old add-on made it at the
//! tag `last-material-builder` (a port of `runtime/projected_decal_utils.py`,
//! `projected_decal_geometry.py` and of `ReceiverSource` in
//! `runtime/importer/projected_decal_meshes.py`; the rules and their reasons are in those files).
//!
//! A projector is an oriented box ([`Frame`]: the unit cube to the world). For each object that it
//! reaches, a decal mesh holds the faces of the object inside the box: cut to the box, lifted
//! a little off the surface, and with the values of the object at each corner. The lift is not that of
//! the add-on, which let the faces come apart at each edge.
//!
//! - `frames`: the box of a projector, which boxes and objects it touches ([`Reach`]), and the draw
//!   layers of boxes that overlap ([`decal_layers`]).
//! - `clip`: a face cut to the box.
//! - `modifiers`: the mesh that the render shows, after the modifiers of the object ([`Modifiers`]).
//! - `receiver`: an object as the render shows it ([`Receiver`]), and its decal meshes ([`Receiver::cuts`]). A mesh does not
//!   have what its materials do not show ([`SlotUse`]). [`safe_bounds`] finds the objects
//!   that no projector reaches, without that work.
//! - `shared_lift`: where the corners go in the lift, so that no gap opens between the faces.
//!
//! The input is the evaluated mesh. An object with a modifier that [`Modifiers`] does not have is the
//! caller's to refuse.

mod clip;
mod frames;
mod modifiers;
mod receiver;
mod rest_pose;
mod shared_lift;
#[cfg(test)]
mod tests;

pub use frames::{DecalLayer, Frame, Reach, axes, container_frame, decal_layers, frame_of, local_matrix, lower_overlaps, matrix_times};
pub use modifiers::{Displace, Modifiers, GLASS_PANE_OFFSET};
pub use receiver::{Cut, Receiver, SlotUse, safe_bounds};
pub use rest_pose::RestPose;
