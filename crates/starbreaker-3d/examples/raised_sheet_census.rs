//! Census of the raised sheets in item meshes: clothes, armour, backpacks, weapons (WOR-4116).
//!
//! ```text
//! cargo run -p starbreaker-3d --example raised_sheet_census -- <Data.p4k> [path prefix]...
//! ```
//!
//! Runs `starbreaker_blend::raised_sheets` on each node of every LOD 0 `.skinm` / `.cgfm` / `.cgam` under the prefixes
//! (default: `Data\Objects\Characters\` and `Data\Objects\fps_weapons\`), with one slot for each material ID
//! as the export has them. It prints one line for each node with a sheet, then the totals:
//!
//! - `own`: the solid slots are those of the mesh's own `.mtl`.
//! - `any`: every slot counts as solid. A slot more can add a sheet and never removes one, so this is the most
//!   that a `.mtl` of an item variant can give. A mesh with no line has no sheet with any material.
//!
//! The scale of a node is taken as 1. A prefix can be the path of one mesh. A prefix of ships is the control: it must find sheets.

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;

use rayon::prelude::*;
use starbreaker_3d::mtl::SubMaterial;
use starbreaker_blend::blender_bmesh::MeshArrays;
use starbreaker_blend::raised_sheets::raised_sheet_slots;
use starbreaker_blend::relief_hosts::Mesh;
use starbreaker_p4k::{MappedP4k, P4kEntry};

const PREFIXES: [&str; 2] = [r"Data\Objects\Characters\", r"Data\Objects\fps_weapons\"];
/// `PANEL_FAMILIES` of `pipeline/blend_assembly/raised_sheets.rs`.
const PANEL_FAMILIES: [&str; 5] = ["HardSurface", "Illum", "Layer", "LayerBlend", "LayerBlend_V2"];

/// `is_opaque_panel` of `pipeline/blend_assembly/raised_sheets.rs`, before the material is a record.
fn is_opaque_panel(material: &SubMaterial) -> bool {
    PANEL_FAMILIES.contains(&&*material.shader_family_name())
        && !material.decoded_string_gen_mask().tokens.iter().any(|token| token == "DECAL")
        && material.opacity >= 1.0
        && material.alpha_test == 0.0
}

#[derive(Default)]
struct Found {
    lines: Vec<String>,
    own: usize,
    any: usize,
    has_material: bool,
}

fn scan(p4k: &MappedP4k, entry: &P4kEntry) -> Result<Found, String> {
    let geometry = &entry.name[..entry.name.len() - 1];
    let bytes = p4k.read(entry).map_err(|error| error.to_string())?;
    let metadata = p4k.entry_case_insensitive(geometry).and_then(|entry| p4k.read(entry).ok());
    let mut mesh = starbreaker_3d::parse_skin_pair(&bytes, metadata.as_deref()).map_err(|error| error.to_string())?;
    let mut mtl = starbreaker_3d::resolve_material(p4k, "", geometry, metadata.as_deref());
    if let Some(mtl) = mtl.as_mut() {
        // A slot past the materials keeps its ID: then it is no solid slot of `own`.
        let _ = starbreaker_3d::material_slots::resolve_material_slots(&mut mesh, mtl, || Err(starbreaker_3d::Error::UnsupportedFormat));
    }
    let material = |id: u32| mtl.as_ref().and_then(|mtl| mtl.materials.get(id as usize));

    // The export writes one object for each node.
    let mut nodes: BTreeMap<u16, (Vec<u32>, Vec<i32>)> = BTreeMap::new();
    for part in &mesh.submeshes {
        let range = part.first_index as usize..(part.first_index + part.num_indices) as usize;
        let indices = mesh.indices.get(range).ok_or("a submesh is past the indices")?;
        let (corners, slots) = nodes.entry(part.node_parent_index).or_default();
        for triangle in indices.as_chunks::<3>().0 {
            corners.extend(triangle);
            slots.push(part.material_id as i32);
        }
    }
    let mut found = Found { has_material: mtl.is_some(), ..Found::default() };
    for (node, (corner_verts, material_index)) in nodes {
        let any: BTreeSet<u32> = material_index.iter().map(|&slot| slot as u32).collect();
        if any.len() < 2 {
            continue;
        }
        let own: BTreeSet<u32> = any.iter().copied().filter(|&slot| material(slot).is_some_and(is_opaque_panel)).collect();
        let face_offsets = (0..=material_index.len() as i32).map(|face| 3 * face).collect();
        let arrays = MeshArrays { positions: mesh.positions.clone(), corner_verts, face_offsets, material_index, ..MeshArrays::default() };
        let node_mesh = Mesh { arrays, ..Mesh::default() };
        let any = raised_sheet_slots(&node_mesh, 1.0, &any)?;
        if any.is_empty() {
            continue;
        }
        let own = raised_sheet_slots(&node_mesh, 1.0, &own)?;
        let slots: Vec<_> = any
            .iter()
            .map(|slot| {
                let (name, shader) = material(*slot).map_or(("-", "-".to_string()), |material| (&*material.name, material.shader_family_name()));
                format!("{}{slot}:{name}:{shader}", if own.contains(slot) { "OWN " } else { "" })
            })
            .collect();
        found.lines.push(format!("own {} any {}  {geometry} node {node}  [{}]", own.len(), any.len(), slots.join(", ")));
        found.own += own.len();
        found.any += any.len();
    }
    Ok(found)
}

/// `..._lod3.cgfm`: the export takes the file of LOD 0, which has no number.
fn is_lower_lod(name: &str) -> bool {
    name.rsplit_once("_lod").is_some_and(|(_, end)| end.split_once('.').is_some_and(|(lod, _)| lod.parse::<u8>().is_ok_and(|lod| lod > 0)))
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let p4k = MappedP4k::open(args.next().ok_or("usage: raised_sheet_census <Data.p4k> [path prefix]...")?)?;
    let mut prefixes: Vec<String> = args.map(|prefix| prefix.to_lowercase()).collect();
    if prefixes.is_empty() {
        prefixes = PREFIXES.map(str::to_lowercase).to_vec();
    }
    let entries: Vec<&P4kEntry> = p4k
        .entries()
        .iter()
        .filter(|entry| {
            let name = entry.name.to_lowercase();
            let is_mesh = [".skinm", ".cgfm", ".cgam"].iter().any(|end| name.ends_with(end));
            is_mesh && !is_lower_lod(&name) && prefixes.iter().any(|prefix| name.starts_with(prefix))
        })
        .collect();
    let results: Vec<_> = entries.par_iter().map(|entry| (&entry.name, scan(&p4k, entry))).collect();
    let (mut own_files, mut any_files, mut own, mut any, mut no_material, mut failed) = (0, 0, 0, 0, 0, 0);
    for (name, result) in results {
        match result {
            Ok(found) => {
                found.lines.iter().for_each(|line| println!("{line}"));
                own_files += usize::from(found.own > 0);
                any_files += usize::from(found.any > 0);
                own += found.own;
                any += found.any;
                no_material += usize::from(!found.has_material);
            }
            Err(error) => {
                eprintln!("FAILED {name}: {error}");
                failed += 1;
            }
        }
    }
    println!(
        "files {}, failed {failed}, without a material {no_material}; with a sheet: own {own_files} files ({own} slots), any {any_files} files ({any} slots)",
        entries.len()
    );
    Ok(())
}
