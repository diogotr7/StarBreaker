//! Tidy pass: the scalar graph of one variant to a contract [`ShaderGraph`].
//!
//! The scalar graph has one node for each float. This pass makes what a
//! person can read, and what `starbreaker-nodes` can make from single Blender nodes:
//!
//! - `surface`: the surface values before the G-buffer encode ([`Surface`]).
//! - `lit`: the surface values of a forward pass with lighting, from its lit
//!   colour ([`lit::lit`]).
//! - `vector`: three scalar operations that do the same to x, y and z become
//!   one vector operation; known patterns become `dot`, `normalize`, `madd`.
//! - `regions`: each operation goes to a named region. A region with equal
//!   content is written one time and called from each place.
//! - `emit`: the contract file ([`tidy`]).
//! - `eval`: computes a contract graph, with the arithmetic of the Blender
//!   nodes ([`eval::evaluate`]).
//! - `check`: the tidy graph against the scalar graph on pseudo-random inputs
//!   ([`check::check`]).
//!
//! The pass does not know what an input is. [`Bindings`] says which contract
//! input each float leaf of the scalar graph is ([`crate::bind`] makes it for
//! a variant). Each texture read must be a plain 2-D read of an image
//! ([`crate::reads`]): this pass is the only writer of contract files, and it
//! refuses a read with three coordinates and a texel fetch. Integer logic on
//! material words must be gone from the scalar graph before this pass.
//! Blender has no integer node: signed integer logic on floats of the mesh (an
//! index from `floor(uv)`) becomes float math of the same small integers; a
//! bit operation or an unsigned compare is refused ([`Error::Unsupported`]).
//! `range` proves integer bounds before lowering; unknown bounds and values
//! outside the contiguous exact f32 integer interval are refused too.

use std::collections::HashMap;

use crate::graph::{Graph, NodeId};
use crate::{Error, GraphInput, LightingType, ShaderGraph, Source};

pub mod check;
pub mod emit;
pub mod eval;
pub mod hair;
pub mod ir;
pub mod lit;
pub mod peephole;
pub mod regions;
mod range;
pub mod surface;
pub mod vector;

/// The text of `source.translator_version` in a file that the exporter
/// writes. A change to what [`tidy`] writes for the same variant, or to the
/// variants that [`check::check`] refuses, gets a new text, so that old graph
/// files and index entries (refusals too) are not used again.
pub const TRANSLATOR_VERSION: &str = "tidy-35";

/// Which contract input a leaf of the scalar graph is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeafBinding {
    /// Name of the contract input.
    pub input: String,
    /// Component (0 to 2) of a vector input. `None`: the input is a float.
    pub component: Option<u8>,
}

/// Which contract texture input an image of the scalar graph is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextureBinding {
    /// Source-format proof for normalized unsigned sample channels.
    pub unorm: bool,
    /// Name of the contract input (class `texture` or `engine_texture`).
    pub input: String,
    /// The material layer that the texture belongs to, for the region names.
    pub layer: Option<String>,
}

/// The inputs of one variant, and where the scalar graph reads each.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Bindings {
    /// The contract inputs, in the order of the file.
    pub inputs: Vec<GraphInput>,
    /// Leaf name of the scalar graph to its input.
    pub leaves: HashMap<String, LeafBinding>,
    /// Image name of the scalar graph to its texture input.
    pub textures: HashMap<String, TextureBinding>,
}

/// What the file says about itself.
#[derive(Debug, Clone, PartialEq)]
pub struct Meta {
    pub source: Source,
    pub family: String,
    pub variant_key: String,
    pub lighting_type: LightingType,
}

/// The surface values of a variant, as scalars of the scalar graph.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Surface {
    pub albedo: Option<[NodeId; 3]>,
    pub normal: Option<[NodeId; 3]>,
    pub smoothness: Option<NodeId>,
    pub reflectance: Option<[NodeId; 3]>,
    pub emission: Option<[NodeId; 3]>,
    pub alpha: Option<NodeId>,
    /// Boolean node: true when the pixel is not drawn.
    pub discard: Option<NodeId>,
    /// The cloth amount of a shader that writes the cloth lighting model.
    pub cloth: Option<NodeId>,
    /// The weight of the specular light, for each colour channel.
    pub specular_weight: Option<[NodeId; 3]>,
    /// The light that passes through the surface, for each colour channel.
    /// For lighting type `glass`: the blend share only (straight through).
    pub transmission: Option<[NodeId; 3]>,
    /// The light of the reads of the picture behind, for each colour channel
    /// (lighting type `glass`, since contract version 11).
    pub refraction: Option<[NodeId; 3]>,
    /// The transmittance of skin and teeth (lighting model 9 and 10): the
    /// value that the G-buffer stores in `bufferC.z`.
    pub transmittance: Option<NodeId>,
    /// The colour of the light that goes through a thin sheet (lighting model 11): the
    /// transmittance that the G-buffer stores, without the albedo.
    pub translucency: Option<[NodeId; 3]>,
    /// The share of the grass lighting (lighting model 6): the value that the G-buffer
    /// stores in `bufferB.w`.
    pub grass: Option<NodeId>,
    /// The clear coat amount (lighting model 5): the value that the G-buffer
    /// stores in `bufferB.w`.
    pub coat: Option<NodeId>,
    /// The two hair reflection lobes of lighting type `hair_lobes` (since
    /// contract version 9): each lobe's tangent, Kajiya-Kay exponent and
    /// colour. Primary lobe, then secondary lobe.
    pub hair_tangent: Option<[NodeId; 3]>,
    pub hair_exponent: Option<NodeId>,
    pub hair_colour: Option<[NodeId; 3]>,
    pub hair_tangent_secondary: Option<[NodeId; 3]>,
    pub hair_exponent_secondary: Option<NodeId>,
    pub hair_colour_secondary: Option<[NodeId; 3]>,
}

impl Surface {
    /// Each value with its name, in the order of the contract document.
    pub fn values(&self) -> [(&'static str, Vec<NodeId>); 21] {
        let v = |x: &Option<[NodeId; 3]>| x.map(|a| a.to_vec()).unwrap_or_default();
        let s = |x: &Option<NodeId>| x.iter().copied().collect();
        [
            ("albedo", v(&self.albedo)),
            ("normal", v(&self.normal)),
            ("smoothness", s(&self.smoothness)),
            ("reflectance", v(&self.reflectance)),
            ("emission", v(&self.emission)),
            ("alpha", s(&self.alpha)),
            ("discard", s(&self.discard)),
            ("cloth", s(&self.cloth)),
            ("specular_weight", v(&self.specular_weight)),
            ("transmission", v(&self.transmission)),
            ("refraction", v(&self.refraction)),
            ("transmittance", s(&self.transmittance)),
            ("translucency", v(&self.translucency)),
            ("grass", s(&self.grass)),
            ("coat", s(&self.coat)),
            ("hair_tangent", v(&self.hair_tangent)),
            ("hair_exponent", s(&self.hair_exponent)),
            ("hair_colour", v(&self.hair_colour)),
            ("hair_tangent_secondary", v(&self.hair_tangent_secondary)),
            ("hair_exponent_secondary", s(&self.hair_exponent_secondary)),
            ("hair_colour_secondary", v(&self.hair_colour_secondary)),
        ]
    }

    /// The scalars of all values that are present, in the order of [`Surface::values`].
    pub fn roots(&self) -> Vec<NodeId> {
        self.values().into_iter().flat_map(|(_, v)| v).collect()
    }

    /// The same surface in another graph: `roots` are the nodes of
    /// [`Surface::roots`] there, in the same order.
    pub fn with_roots(&self, roots: &[NodeId]) -> Result<Surface, Error> {
        let count = self.roots().len();
        if roots.len() != count {
            return Err(Error::Malformed(format!("the surface has {count} scalars, not {}", roots.len())));
        }
        // The length is checked: each value that is present finds its scalars.
        let mut at = 0;
        let mut take = || {
            at += 1;
            roots[at - 1]
        };
        // In the order of `Surface::values`.
        let albedo = self.albedo.map(|_| [take(), take(), take()]);
        let normal = self.normal.map(|_| [take(), take(), take()]);
        let smoothness = self.smoothness.map(|_| take());
        let reflectance = self.reflectance.map(|_| [take(), take(), take()]);
        let emission = self.emission.map(|_| [take(), take(), take()]);
        let alpha = self.alpha.map(|_| take());
        let discard = self.discard.map(|_| take());
        let cloth = self.cloth.map(|_| take());
        let specular_weight = self.specular_weight.map(|_| [take(), take(), take()]);
        let transmission = self.transmission.map(|_| [take(), take(), take()]);
        let refraction = self.refraction.map(|_| [take(), take(), take()]);
        let transmittance = self.transmittance.map(|_| take());
        let translucency = self.translucency.map(|_| [take(), take(), take()]);
        let grass = self.grass.map(|_| take());
        let coat = self.coat.map(|_| take());
        let hair_tangent = self.hair_tangent.map(|_| [take(), take(), take()]);
        let hair_exponent = self.hair_exponent.map(|_| take());
        let hair_colour = self.hair_colour.map(|_| [take(), take(), take()]);
        let hair_tangent_secondary = self.hair_tangent_secondary.map(|_| [take(), take(), take()]);
        let hair_exponent_secondary = self.hair_exponent_secondary.map(|_| take());
        let hair_colour_secondary = self.hair_colour_secondary.map(|_| [take(), take(), take()]);
        Ok(Surface {
            albedo, normal, smoothness, reflectance, emission, alpha, discard, cloth, specular_weight, transmission, refraction, transmittance,
            translucency, grass, coat, hair_tangent, hair_exponent, hair_colour, hair_tangent_secondary, hair_exponent_secondary, hair_colour_secondary,
        })
    }
}

/// Stack of the thread that runs the pass. The walk of the scalar graph is
/// recursive, and an unrolled loop makes a long chain of operands.
const STACK_BYTES: usize = 256 << 20;

/// The contract file of one variant: the part of `graph` below `surface`,
/// as vector operations in named regions. The result passes [`crate::validate`].
pub fn tidy(graph: &Graph, surface: &Surface, bindings: &Bindings, meta: &Meta) -> Result<ShaderGraph, Error> {
    let run = || {
        let (t, roots) = vector::vectorize(graph, surface, bindings)?;
        let (t, roots) = peephole::simplify(&t, &roots);
        let parts = regions::assign(&t, &roots, bindings);
        let out = emit::write(&t, &roots, &parts, bindings, meta)?;
        crate::validate(&out).map_err(|e| Error::Malformed(format!("the tidy pass wrote a graph that is not valid: {e}")))?;
        Ok(out)
    };
    std::thread::scope(|scope| {
        let worker = std::thread::Builder::new().stack_size(STACK_BYTES).spawn_scoped(scope, run);
        let worker = worker.map_err(|e| Error::Malformed(format!("no thread for the tidy pass: {e}")))?;
        worker.join().map_err(|_| Error::Malformed("the tidy pass stopped with a panic".into()))?
    })
}
