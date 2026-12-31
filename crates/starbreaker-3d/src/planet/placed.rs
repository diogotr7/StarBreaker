//! The list of the objects that stand on a body: [`PlacedObjects`]. The rule that places the rocks, trees and plants
//! (`objects`) makes it, and the writer of `scene.blend` takes it as it is.

use glam::{DVec3, Quat};

/// What a placed object is. Each kind can be shown and hidden alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ObjectKind {
    Rock,
    Tree,
    Plant,
    /// Junk, buildings, icebergs and piles of snow.
    Other,
}

impl ObjectKind {
    pub const ALL: [Self; 4] = [Self::Rock, Self::Tree, Self::Plant, Self::Other];

    /// The name of all objects of this kind.
    pub fn plural(self) -> &'static str {
        match self {
            Self::Rock => "Rocks",
            Self::Tree => "Trees",
            Self::Plant => "Plants",
            Self::Other => "Other Objects",
        }
    }
}

/// A model that stands at many places. The paths are those of the game data.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ObjectModel {
    pub geometry: String,
    /// `None`: the material that the geometry names.
    pub material: Option<String>,
}

/// One object at its place.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlacedObject {
    pub kind: ObjectKind,
    /// Its place in [`PlacedObjects::models`].
    pub model: u32,
    /// Metres from the centre of the body, in the axes of the body.
    pub position: DVec3,
    /// From the axes of the model to those of the body.
    pub rotation: Quat,
    /// A factor on the size of the model.
    pub size: f32,
}

/// The objects of an area, and each of their models one time.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PlacedObjects {
    pub models: Vec<ObjectModel>,
    pub objects: Vec<PlacedObject>,
}
