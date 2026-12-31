//! Which channels of the render targets a surface value reads (WOR-4304).
//!
//! The game writes more to its targets than Blender draws: the self shadow of
//! the sun, the chroma of a reflectance that the deferred pass reads as grey,
//! the alpha of a pass that does not blend by it. An input that only such a
//! channel reads must not refuse the material. [`Drawn`] has the roots of a
//! translated pass without these channels, for the checks and for `specialize`.
//! The rules are those of `tidy::surface` and `tidy::lit`, which take the
//! surface from the roots: a channel is left out only if they do not read it.
//!
//! - [`Pass`]: how the surface is taken from the roots.
//! - [`Drawn::new`]: the roots that the surface of the pass reads.
//! - [`Drawn::variant`]: the variant of them, with each root in its place.
//! - [`blends_by_opacity`]: whether a blend uses the opacity of the pass.
//!
//! [`Translated::roots`] stays whole: the stencil-only rule asks if every
//! channel is 0 (`stencil`).

use std::collections::BTreeSet;

use starbreaker_shadergraph::Error;
use starbreaker_shadergraph::binding::Blend;
use starbreaker_shadergraph::graph::{Graph, NodeId};
use starbreaker_shadergraph::tidy::surface::{CLEAR_COAT_MODEL, CLOTH_MODEL, GRASS_MODEL, SKIN_MODELS, TRANSMITTANCE_MODEL, Targets, colour_reflectance, lighting_models};
use starbreaker_shadergraph::variant::{Binding, Variant, specialize};

use super::Translated;

/// How the surface is taken from the roots of a pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Pass {
    /// `tidy::surface::standard`.
    GBuffer,
    /// `tidy::surface::blended`. `relief`: the alpha is the opacity of the
    /// normal target (`relief_decal::own_opacity`).
    Decal { relief: bool },
    /// `tidy::surface::unlit`, or the surface of a lit cut.
    Forward(Blend),
}

/// True if `blend` uses the opacity of the pass. An opaque and an additive
/// pass have a constant one.
pub(super) fn blends_by_opacity(blend: Blend) -> bool {
    !matches!(blend, Blend::Opaque | Blend::Additive)
}

/// The roots of a translated pass that its surface reads.
pub(super) struct Drawn {
    pub roots: Vec<NodeId>,
    /// The places of the other roots in [`Translated::roots`].
    left_out: BTreeSet<usize>,
}

impl Drawn {
    /// `binding`: the values of the material. They select the lighting models
    /// of a G-buffer pass, and the models say which channels are read.
    pub fn new(translated: &Translated, pass: Pass, binding: &dyn Binding) -> Result<Self, String> {
        let all = &translated.roots;
        let left_out = match pass {
            Pass::GBuffer => gbuffer(&translated.graph, all, binding)?,
            Pass::Decal { relief } => {
                let at = places(all.len())?;
                // The opacity of the reflectance, then that of the normal.
                [Some(at.specular[3]), (!relief).then_some(at.normal[3])].into_iter().flatten().collect()
            }
            Pass::Forward(blend) if translated.lit.is_some() || translated.hair.is_some() => {
                // The opacities, then the discard.
                let opacity = all.len().checked_sub(2).ok_or("a lit forward pass has no opacity and discard")?;
                (!blends_by_opacity(blend)).then_some(opacity as NodeId).into_iter().collect()
            }
            Pass::Forward(Blend::Opaque | Blend::Additive) => vec![3],
            // The opacity is the colour of the second target.
            Pass::Forward(Blend::DualSource) => vec![3, 7],
            // `forward_roots` leaves out the channels of `Source1Alpha`.
            Pass::Forward(Blend::Premultiplied | Blend::Alpha | Blend::OneSrcAlpha | Blend::Source1Alpha) => vec![],
        };
        let left_out: BTreeSet<usize> = left_out.into_iter().map(|place| place as usize).collect();
        let roots = all.iter().enumerate().filter(|(place, _)| !left_out.contains(place)).map(|(_, &n)| n).collect();
        Ok(Self { roots, left_out })
    }

    /// The variant of the drawn roots of `graph`. Its roots have the places of
    /// [`Translated::roots`], with 0 in place of each that is not drawn.
    pub fn variant(&self, graph: &Graph, binding: &dyn Binding) -> Result<Variant, Error> {
        let mut variant = specialize(graph, &self.roots, binding)?;
        let zero = variant.graph.float(0.0);
        // In rising order, so each place is that of the full list.
        for &place in &self.left_out {
            variant.roots.insert(place, zero);
        }
        Ok(variant)
    }
}

/// The place of each G-buffer channel in a list of `count` roots.
fn places(count: usize) -> Result<Targets, String> {
    let places: Vec<NodeId> = (0..count as NodeId).collect();
    Targets::from_roots(&places).map_err(|e| e.to_string())
}

/// The places of the G-buffer channels that no lighting model of the material
/// reads.
///
/// The models come from the variant of their channel alone. The variant of all
/// roots has the same models or fewer: it folds each value that this one folds.
/// If the models have no value or are not known, each channel stays, and the
/// refusal is that of the whole pass.
fn gbuffer(graph: &Graph, roots: &[NodeId], binding: &dyn Binding) -> Result<Vec<NodeId>, String> {
    let at = places(roots.len())?;
    let models = specialize(graph, &[roots[at.normal[3] as usize]], binding)
        .ok()
        .and_then(|alone| lighting_models(&alone.graph, alone.roots[0]));
    let Some(models) = models else { return Ok(Vec::new()) };
    // Both chroma channels: of the reflectance, or of the transmittance colour.
    let colour = models.iter().any(|&m| colour_reflectance(m) || m == TRANSMITTANCE_MODEL);
    let transmits = models.iter().any(|m| SKIN_MODELS.contains(m));
    let amount = models.iter().any(|m| [CLOTH_MODEL, CLEAR_COAT_MODEL, GRASS_MODEL, TRANSMITTANCE_MODEL].contains(m));
    let read = [(at.albedo[3], amount), (at.specular[2], colour || transmits), (at.specular[3], colour)];
    Ok(read.into_iter().filter(|(_, read)| !read).map(|(place, _)| place).collect())
}
