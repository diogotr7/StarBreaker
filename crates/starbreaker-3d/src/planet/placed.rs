//! The list of the objects that stand on a body: [`PlacedObjects`]. The rule that places the rocks, trees and plants
//! (`objects`) makes it, and the writer of `scene.blend` takes it as it is.

use std::collections::HashMap;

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
    /// The material that covers it where it stands, such as snow. Only some materials of models show a cover.
    pub cover: Option<String>,
    pub detail: DetailRule,
}

/// When an object far from the camera shows a simpler level of its model, as the rule that places it says. The same model
/// with two of these is two models.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DetailRule {
    /// Percent of the distances in the file of the model. 0: always the full model.
    pub percent: u32,
    pub measured_to: MeasuredTo,
}

impl DetailRule {
    /// Always the full model.
    pub const FULL: Self = Self { percent: 0, measured_to: MeasuredTo::Place };
}

/// Where the distance from the camera to an object ends. The game has another one for each way to place objects (WOR-4923).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MeasuredTo {
    /// The place of the object.
    Place,
    /// The box in the axes of the body around the turned box of the model.
    Box,
    /// The sphere around the box of the model.
    Sphere,
}

/// What a plant shows of the season, as its shader reads it. A material that does not change with the season reads neither.
///
/// The game writes the two as bytes, the same for all objects that it places in one way: read from the program (5.0.205.33738),
/// and all 97,676 objects of the frames on microTech have one of these two (WOR-4807). Neither is ahead of the season: the
/// offset is 0.5, cut to a byte.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Season {
    /// How far a plant is ahead of the season at its place, of the range that its material has for it: 0.5 is not at all.
    pub offset: f32,
    /// 1: the colours of a healthy plant. 0: those of a dying one.
    pub health: f32,
}

impl Season {
    /// An object of the ground cover.
    pub const GROUND_COVER: Self = Self { offset: 127.0 / 255.0, health: 1.0 };
    /// A tree, a rock or a large plant.
    pub const SINGLE: Self = Self { offset: 127.0 / 255.0, health: 0.0 };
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
    pub values: ObjectValues,
}

/// What the material of an object reads from the object, by the planet tech of its body.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ObjectValues {
    V4 {
        /// Humidity and temperature at the point that spawned it, of 65535: its place in [`PlacedObjects::soils`].
        climate: [u16; 2],
        /// Its own number, 1 to 255. A material with several colours takes one by it, so two objects of a model can differ.
        number: u8,
        /// From the rule that placed it, not from its model: the game places some models by both.
        season: Season,
    },
    V5 {
        /// 0 to 1. `None`: a rock.
        health: Option<f32>,
        /// How far the season of the place is from that of the calendar, in years.
        season: f32,
        /// The height of the ground at its point, in metres over the radius of the body.
        ground_height: f32,
        /// Its own number, 0 to 255. It moves the season of a plant.
        number: f32,
        /// The bedrock is the tint of a rock. A plant has it too if a rock stands at its point, and otherwise white.
        look: SoilLook,
    },
}

impl PlacedObject {
    /// [`ObjectValues::V4`]: its climate.
    pub fn climate(&self) -> Option<[u16; 2]> {
        match self.values {
            ObjectValues::V4 { climate, .. } => Some(climate),
            ObjectValues::V5 { .. } => None,
        }
    }

    /// [`ObjectValues::V4`]: its season.
    pub fn season(&self) -> Option<Season> {
        match self.values {
            ObjectValues::V4 { season, .. } => Some(season),
            ObjectValues::V5 { .. } => None,
        }
    }

    /// [`ObjectValues::V4`]: its own number.
    pub fn number(&self) -> Option<u8> {
        match self.values {
            ObjectValues::V4 { number, .. } => Some(number),
            ObjectValues::V5 { .. } => None,
        }
    }
}

/// What the material of an object takes from the ground at its point. The colours are linear.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SoilLook {
    /// Colour and gloss of the soil.
    pub ground: [f32; 4],
    /// Colour and gloss of the bedrock.
    pub bedrock: [f32; 4],
    /// How [`ObjectModel::cover`] lies on it. `None`: nothing covers it.
    pub cover: Option<CoverLook>,
}

/// How the cover lies on an object.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CoverLook {
    /// That of the soil, if the surface group says so.
    pub color: [f32; 3],
    pub smoothness: f32,
    /// The cosine of the slope where the cover ends.
    pub slope_limit: f32,
    /// How soft the end is. More than 0.
    pub falloff: f32,
    /// It lies on what faces up.
    pub faces_up: bool,
}

/// The objects of an area, and each of their models one time.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PlacedObjects {
    pub models: Vec<ObjectModel>,
    pub objects: Vec<PlacedObject>,
    /// The look of the objects by their climate. Those of a v5 body have none.
    pub soils: HashMap<[u16; 2], SoilLook>,
}
