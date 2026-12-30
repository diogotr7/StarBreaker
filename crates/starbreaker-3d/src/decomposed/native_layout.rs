//! Versioned material layout component of a native mesh library path.
//! The key describes authored slots before hidden-face filtering or slot compaction.

use std::collections::{BTreeSet, HashMap};

use sha2::{Digest, Sha256};
use starbreaker_p4k::MappedP4k;

use super::{material_source_path, DecomposedInput, mesh_asset_relative_path, normalize_source_path};
use crate::mtl::{MtlFile, SubMaterial};
use crate::pipeline::{ExportFormat, ExportOptions};
use crate::pipeline::blend_assembly::paint_lifts::{rules_by_asset, PaintRules};
use crate::pipeline::blend_assembly::{decal_host::HOST_CUT_VALUE, identify_decal_material_flags};

/// What the groups of the other paints in a mesh file say. Value 2: a part that only the own paint lifts has an empty group
/// (WOR-4186).
const PAINT_GROUPS_VALUE: i32 = 2;

/// Shared naming for the manifest writer and the native mesh payload map.
pub(crate) struct MeshAssetNaming<'a> {
    p4k: &'a MappedP4k,
    opts: &'a ExportOptions,
    paint_drawn: &'a crate::paint_drawn::PaintDrawnIds,
    palette_art: &'a crate::paint_art::PaletteArt,
    /// The path without the paints, in lower case -> the paints that need decal groups of their own in the file.
    paint_rules: HashMap<String, PaintRules>,
    pub(super) versioned: bool,
}

impl<'a> MeshAssetNaming<'a> {
    pub(crate) fn new(
        p4k: &'a MappedP4k,
        opts: &'a ExportOptions,
        paint_drawn: &'a crate::paint_drawn::PaintDrawnIds,
        palette_art: &'a crate::paint_art::PaletteArt,
        input: &DecomposedInput,
    ) -> Self {
        // The CHF character catalogue predicts outfit paths before it loads a
        // rig or resolves its customized materials.
        let versioned = opts.format == ExportFormat::Blend && input.assembly_kind.as_deref() != Some("character");
        let mut naming = Self { p4k, opts, paint_drawn, palette_art, paint_rules: HashMap::new(), versioned };
        if versioned && !input.paint_variants.is_empty() {
            let hull = naming.path(
                &input.geometry_path, &input.entity_name, &input.material_path, input.root_materials.as_ref(), false,
            );
            let parts = input.children.iter().map(|child| {
                naming.path(&child.geometry_path, &child.entity_name, &child.material_path, child.materials.as_ref(), false)
                    .to_ascii_lowercase()
            });
            naming.paint_rules = rules_by_asset(input, &hull.to_ascii_lowercase(), &parts.collect::<Vec<_>>());
        }
        naming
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
        let path = |paint_rules: Option<&PaintRules>| asset_path(&base, &suffix(
            &material_path,
            materials,
            self.opts.include_nodraw,
            self.opts.include_shields,
            self.paint_drawn.for_materials(materials),
            // An interior placement keeps its whole card as paint (`blend_assembly`).
            self.palette_art.for_materials(materials).filter(|_| !interior),
            interior,
            paint_rules,
        ));
        let plain = path(None);
        self.paint_rules.get(&plain.to_ascii_lowercase()).map_or(plain, |rules| path(Some(rules)))
    }
}

pub(crate) fn suffix(
    material_path: &str,
    materials: Option<&MtlFile>,
    include_nodraw: bool,
    include_shields: bool,
    paint_drawn: &BTreeSet<u32>,
    palette_pictures: Option<&BTreeSet<String>>,
    interior: bool,
    paint_rules: Option<&PaintRules>,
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
    // The groups of the other paints, and their numbers (WOR-4052). A file from before `PAINT_GROUPS_VALUE` is not used again.
    if let Some(rules) = paint_rules {
        key.extend(serde_json::to_vec(&(PAINT_GROUPS_VALUE, rules)).expect("strings, booleans and a number"));
    }
    // A file from before the lift went by slot number can lift the wrong slot of a name (WOR-4135).
    if materials.is_some_and(|materials| decal_shares_its_name(&materials.materials)) {
        key.extend(b"decals by slot number");
    }
    let digest = Sha256::digest(key);
    let short_digest = crate::export_stamp::hex(&digest[..crate::NATIVE_LAYOUT_DIGITS / 2]);
    format!("{}{short_digest}", crate::NATIVE_LAYOUT_MARKER)
}

/// Whether a decal slot has the same name as another slot.
fn decal_shares_its_name(materials: &[SubMaterial]) -> bool {
    let mut slots: HashMap<&str, (usize, bool)> = HashMap::new();
    for sub in materials {
        let (count, has_decal) = slots.entry(&sub.name).or_default();
        *count += 1;
        *has_decal |= identify_decal_material_flags(&sub.shader, &sub.string_gen_mask, &[]).0;
    }
    slots.values().any(|&(count, has_decal)| count > 1 && has_decal)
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
            suffix("data/a.mtl", None, false, false, &BTreeSet::new(), pictures.as_ref(), false, None)
        };
        assert_eq!(name(Some(&["a.tif"])), name(Some(&["a.tif"])));
        let names = [None, Some(&[][..]), Some(&["a.tif"][..]), Some(&["b.tif"][..])].map(name);
        assert_eq!(names.iter().collect::<BTreeSet<_>>().len(), 4);
    }

    #[test]
    fn only_a_decal_slot_that_shares_its_name_needs_another_file() {
        let shares = |slots: &[(&str, &str)]| {
            let slots: String = slots.iter().map(|(name, shader)| format!(r#"<Material Name="{name}" Shader="{shader}"/>"#)).collect();
            let xml = format!("<Material><SubMaterials>{slots}</SubMaterials></Material>");
            decal_shares_its_name(&crate::mtl::parse_mtl(&crate::test_xml::encode(&xml)).unwrap().materials)
        };
        assert!(shares(&[("--", "MeshDecal"), ("hull", "HardSurface"), ("--", "NoDraw")]));
        assert!(!shares(&[("--", "NoDraw"), ("decal", "MeshDecal"), ("--", "NoDraw")]));
    }
}
