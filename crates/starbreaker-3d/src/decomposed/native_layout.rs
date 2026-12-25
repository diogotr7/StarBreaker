//! Versioned material layout component of a native mesh library path.
//! The key describes authored slots before hidden-face filtering or slot compaction.

use std::collections::BTreeSet;

use sha2::{Digest, Sha256};
use starbreaker_p4k::MappedP4k;

use super::{material_source_path, mesh_asset_relative_path, normalize_source_path};
use crate::mtl::MtlFile;
use crate::pipeline::{ExportFormat, ExportOptions};
use crate::pipeline::blend_assembly::{decal_host::HOST_CUT_VALUE, identify_decal_material_flags};

/// Shared naming for the manifest writer and the native mesh payload map.
pub(crate) struct MeshAssetNaming<'a> {
    p4k: &'a MappedP4k,
    opts: &'a ExportOptions,
    paint_drawn: &'a crate::paint_drawn::PaintDrawnIds,
    palette_art: &'a crate::paint_art::PaletteArt,
    pub(super) versioned: bool,
}

impl<'a> MeshAssetNaming<'a> {
    pub(crate) fn new(
        p4k: &'a MappedP4k,
        opts: &'a ExportOptions,
        paint_drawn: &'a crate::paint_drawn::PaintDrawnIds,
        palette_art: &'a crate::paint_art::PaletteArt,
        assembly_kind: Option<&str>,
    ) -> Self {
        // The CHF character catalogue predicts outfit paths before it loads a
        // rig or resolves its customized materials.
        let versioned = opts.format == ExportFormat::Blend && assembly_kind != Some("character");
        Self { p4k, opts, paint_drawn, palette_art, versioned }
    }

    pub(crate) fn path(
        &self,
        geometry_path: &str,
        fallback_name: &str,
        material_path: &str,
        materials: Option<&MtlFile>,
        interior: bool,
    ) -> String {
        let base = mesh_asset_relative_path(
            self.p4k, geometry_path, fallback_name, self.opts.lod_level, self.opts.format,
        );
        if !self.versioned {
            return base;
        }
        let material_path = if let Some(materials) = materials {
            material_source_path(self.p4k, materials, material_path, geometry_path)
        } else if !material_path.is_empty() {
            normalize_source_path(self.p4k, material_path)
        } else {
            String::new()
        };
        let suffix = suffix(
            &material_path,
            materials,
            self.opts.include_nodraw,
            self.opts.include_shields,
            self.paint_drawn.for_materials(materials),
            // An interior placement keeps its whole card as paint (`blend_assembly`).
            self.palette_art.for_materials(materials).filter(|_| !interior),
            interior,
        );
        asset_path(&base, &suffix)
    }
}

fn suffix(
    material_path: &str,
    materials: Option<&MtlFile>,
    include_nodraw: bool,
    include_shields: bool,
    paint_drawn: &BTreeSet<u32>,
    palette_pictures: Option<&BTreeSet<String>>,
    interior: bool,
) -> String {
    let layout = materials.map(|materials| {
        materials.materials.iter().enumerate().map(|(id, material)| {
            let param_names = material.public_params.iter().map(|p| p.name.clone()).collect::<Vec<_>>();
            let decal_flags = identify_decal_material_flags(&material.shader, &material.string_gen_mask, &param_names);
            (
                id,
                &material.name,
                material.should_hide(),
                !include_nodraw && crate::paint_drawn::hidden(materials, id, paint_drawn),
                // Decal classification, UV attributes and the host-cut roles
                // read the shader, gen mask, or authored public parameters.
                &material.shader,
                &material.string_gen_mask,
                decal_flags,
            )
        }).collect::<Vec<_>>()
    });
    let mut key = serde_json::to_vec(&(
        material_path.to_ascii_lowercase(), include_nodraw, include_shields,
        interior, HOST_CUT_VALUE, layout,
    )).expect("native layout consists of strings, booleans and integers");
    // The pictures decide which relief decals bind a host (WOR-3692).
    if let Some(pictures) = palette_pictures {
        key.extend(serde_json::to_vec(pictures).expect("a set of strings"));
    }
    let digest = Sha256::digest(key);
    let short_digest = crate::export_stamp::hex(&digest[..crate::NATIVE_LAYOUT_DIGITS / 2]);
    format!("{}{short_digest}", crate::NATIVE_LAYOUT_MARKER)
}

fn asset_path(base: &str, suffix: &str) -> String {
    let (stem, lod) = base.rsplit_once("_LOD").expect("mesh asset base has an LOD suffix");
    format!("{stem}{suffix}_LOD{lod}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// WOR-3692: ships that share a mesh but not the pictures of their paints
    /// get a mesh asset each, whatever is exported first.
    #[test]
    fn the_palette_pictures_are_a_part_of_the_name() {
        let name = |pictures: Option<&[&str]>| {
            let pictures = pictures.map(|paths| paths.iter().map(|path| path.to_string()).collect::<BTreeSet<_>>());
            suffix("data/a.mtl", None, false, false, &BTreeSet::new(), pictures.as_ref(), false)
        };
        assert_eq!(name(Some(&["a.tif"])), name(Some(&["a.tif"])));
        let names = [None, Some(&[][..]), Some(&["a.tif"][..]), Some(&["b.tif"][..])].map(name);
        assert_eq!(names.iter().collect::<BTreeSet<_>>().len(), 4);
    }
}
