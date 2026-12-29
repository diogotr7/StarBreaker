//! Selects texture and DDNA prewarm requests from the final material slots.
use super::{
    MtlCache, TextureFlavor, canonical_material_source_path, canonical_source_slots,
    ddna_source_paths_from_slots, direct_normal_path_from_slots, load_mtl_cached,
    slot_texture_flavor, slot_texture_mip,
};
use crate::mtl::{MtlFile, PublicParam, SubMaterial, TextureSlotBinding, resolve_layer_submaterial};
use starbreaker_p4k::MappedP4k;
use std::collections::HashSet;

#[derive(Default)]
pub(super) struct PrewarmRequests {
    pub(super) textures: HashSet<(String, TextureFlavor, u32)>,
    pub(super) ddna_sources: HashSet<String>,
}

/// Inputs to semantic slot classification, direct texture lookup and layer
/// selection. Layer paths and selectors resolve against the same immutable
/// archive throughout the walk. Other material metadata cannot change a request.
#[derive(PartialEq, Eq, Hash)]
struct MaterialTextureInputs<'a> {
    shader: &'a str,
    string_gen_mask: &'a str,
    is_nodraw: bool,
    slots: &'a [TextureSlotBinding],
    public_params: &'a [PublicParam],
    diffuse: Option<&'a str>,
    normal: Option<&'a str>,
    layers: Vec<(&'a str, &'a str)>,
}

impl<'a> From<&'a SubMaterial> for MaterialTextureInputs<'a> {
    fn from(material: &'a SubMaterial) -> Self {
        Self {
            shader: &material.shader,
            string_gen_mask: &material.string_gen_mask,
            is_nodraw: material.is_nodraw,
            slots: &material.texture_slots,
            public_params: &material.public_params,
            diffuse: material.diffuse_tex.as_deref(),
            normal: material.normal_tex.as_deref(),
            layers: material
                .layers
                .iter()
                .map(|layer| (layer.path.as_str(), layer.sub_material.as_str()))
                .collect(),
        }
    }
}

pub(super) fn collect_prewarm_requests(
    p4k: &MappedP4k,
    assets: &[(MtlFile, String, String)],
    texture_mip: u32,
    mtl_cache: &mut MtlCache,
) -> PrewarmRequests {
    // Keep the parsed sources alive so the keys can borrow their slots while
    // resolving layer files through the same cache.
    let sources: Vec<_> = assets
        .iter()
        .map(|(materials, material_path, geometry_path)| {
            let path =
                canonical_material_source_path(p4k, materials, material_path, geometry_path, mtl_cache);
            load_mtl_cached(p4k, mtl_cache, &path)
        })
        .collect();

    let mut seen = HashSet::new();
    let mut requests = PrewarmRequests::default();
    for ((materials, _, _), source) in assets.iter().zip(&sources) {
        // Prewarm has no caller-kept indices. The writer loads any additional
        // requests on demand, including requests for caller-kept hidden slots.
        let final_slots: Vec<_> = match source {
            Some(source) => canonical_source_slots(source, materials, &[]).map(|(_, slot)| slot).collect(),
            None => materials.materials.iter().collect(),
        };
        let inputs: Vec<_> = final_slots
            .iter()
            .map(|&slot| MaterialTextureInputs::from(slot))
            .collect();
        // Both request sets are unions. A repeated input is already covered.
        if !seen.insert((texture_mip, inputs)) {
            continue;
        }

        for material in final_slots {
            requests.collect_material(p4k, material, texture_mip);
            for layer in &material.layers {
                let Some(layer_mtl) = load_mtl_cached(p4k, mtl_cache, &layer.path) else {
                    continue;
                };
                if let Some(layer_sub) = resolve_layer_submaterial(&layer_mtl, &layer.sub_material) {
                    requests.collect_material(p4k, layer_sub, texture_mip);
                }
            }
        }
    }
    requests
}

impl PrewarmRequests {
    fn collect_material(&mut self, p4k: &MappedP4k, material: &SubMaterial, mip: u32) {
        let slots = material.semantic_texture_slots();
        for binding in &slots {
            if !binding.is_virtual {
                self.textures.insert((
                    binding.path.clone(),
                    slot_texture_flavor(binding.role),
                    slot_texture_mip(binding.role, mip),
                ));
            }
        }
        if let Some(path) = material.diffuse_tex.as_ref() {
            self.textures.insert((path.clone(), TextureFlavor::Generic, mip));
        }
        if let Some(path) = direct_normal_path_from_slots(p4k, material, &slots) {
            self.textures.insert((path.to_owned(), TextureFlavor::Normal, mip));
        }
        self.ddna_sources.extend(ddna_source_paths_from_slots(material, slots));
    }
}
