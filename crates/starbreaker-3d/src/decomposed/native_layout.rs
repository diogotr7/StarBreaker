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
    pub(super) versioned: bool,
}

impl<'a> MeshAssetNaming<'a> {
    pub(crate) fn new(
        p4k: &'a MappedP4k,
        opts: &'a ExportOptions,
        paint_drawn: &'a crate::paint_drawn::PaintDrawnIds,
        assembly_kind: Option<&str>,
    ) -> Self {
        // The CHF character catalogue predicts outfit paths before it loads a
        // rig or resolves its customized materials.
        let versioned = opts.format == ExportFormat::Blend && assembly_kind != Some("character");
        Self { p4k, opts, paint_drawn, versioned }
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
    let key = serde_json::to_vec(&(
        material_path.to_ascii_lowercase(), include_nodraw, include_shields,
        interior, HOST_CUT_VALUE, layout,
    )).expect("native layout consists of strings, booleans and integers");
    let digest = Sha256::digest(key);
    let short_digest = crate::export_stamp::hex(&digest[..crate::NATIVE_LAYOUT_DIGITS / 2]);
    format!("{}{short_digest}", crate::NATIVE_LAYOUT_MARKER)
}

fn asset_path(base: &str, suffix: &str) -> String {
    let (stem, lod) = base.rsplit_once("_LOD").expect("mesh asset base has an LOD suffix");
    format!("{stem}{suffix}_LOD{lod}")
}
