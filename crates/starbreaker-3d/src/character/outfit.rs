//! What a character wears: its body and the garments of a loadout, with
//! the clothing layers resolved.
//!
//! - [`Outfit::load`]: the CHF's body ([`super::body`]), the loadout's
//!   garments ([`super::loadout::resolve_garments`], each loaded like a head
//!   item: head-parser shape + skeleton, pipeline mesh + `.mtl`) and, from
//!   every worn item's `SCItemClothingParams` on its port, the zones not
//!   drawn ([`super::clothing::hidden_zones`]: an undersuit covers the
//!   body; visibility conditions test what is worn on other ports) and the CHF ports hidden with everything under them (a full
//!   helmet hides `Head_ItemPort`: the head itself, its eyes, hair, brows, …).
//! - [`Outfit::with_body`]: just a body, nothing covered.
//! - [`Outfit::wears`] / [`Outfit::shows`]: whether a CHF head item is worn
//!   (not on a hidden port, and the mesh its item draws under the tags the
//!   worn head wear publishes: a hat swaps the hair for its cap, WOR-1601);
//!   [`Outfit::hides_geometry`]: whether a CHF item with that `.skin`
//!   sits on a hidden port (the DNA head is the item on `Head_ItemPort`);
//!   `Outfit::parts`: the body and garments as rig parts with their covered
//!   zones (`CharacterRig::dress`).
//! - `Outfit::rigid_payloads`: the rigid items as package children on their port bone
//!   (on the owner's node when the owner is a rigid item: a gun on a backpack).
//! - [`Outfit::scene_block`]: the `root_entity.character.outfit` block of a
//!   package that keeps what is covered (`docs/decomposed-export-contract.md`,
//!   "Character pieces"): each piece with its record, port, type, material,
//!   object, covered zones and hidden ports, and the covered CHF ports and objects.
//! - `Outfit::rigid`: the loadout's rigid items ([`RigidPiece`]: a backpack on
//!   the core's bone port), each with the piece that owns its port, the
//!   [`super::rigid::Mount`] (helper chosen by the wearer's and the item's
//!   tags) and the bone-to-item-root transform; recorded in the `outfit`
//!   block as `rigid[]`, with the port's pendulum values. On a hand port the
//!   item's grip for that hand ([`super::grip`]) replaces the port's item
//!   helper ([`held_hand`]). The items on carry
//!   ports (`character build --attach`) are rigid items too; a carried item
//!   (not armour) brings its default loadout ([`super::carried_loadout`]:
//!   a rifle's magazine and sight), recorded as `rigid[].loadout` and
//!   exported under the item's object.
//! - [`piece_geometry_path`]: the short shared path of a piece's mesh.

use std::collections::{BTreeSet, HashSet};

use serde_json::{Value, json};
use std::sync::Arc;

use starbreaker_chf::{ChfData, ItemPort};
use starbreaker_datacore::Database;
use starbreaker_p4k::MappedP4k;

use super::body::{Body, load_chf_body};
use super::clothing::{Worn, clothing_params, hidden_zones};
use super::head_skin::{BindPoseSkeleton, HeadMesh};
use super::items::{HeadItem, HeadItemMesh, load_skin_part};
use super::loadout::{Garment, LoadoutEntry, pick_worn_variant, resolve_garments};
use super::part_source::{PartSource, geometry_path};
use super::carried_loadout::{LoadoutPart, loadout_parts, loadout_payloads};
use super::rigid::{Mount, helper_transform, item_root, port_mount};
use super::shared::{CharacterPart, stem};
use super::gender_tag;

/// A [`Garment`] with its mesh loaded.
#[derive(Clone)]
pub struct GarmentMesh {
    pub garment: Garment,
    pub mesh: HeadMesh,
    pub skeleton: BindPoseSkeleton,
    pub(crate) source: Arc<PartSource>,
    /// Zone hashes other worn items cover.
    pub hidden_zones: HashSet<u32>,
}

/// A rigid item of the outfit, placed on a bone ([`super::rigid`]).
#[derive(Clone)]
pub struct RigidPiece {
    /// The item; `geometry` is its own (a `.cdf`, `.cga`).
    pub garment: Garment,
    /// Class of the piece that owns the port; empty: the body.
    pub owner: String,
    /// The owner is a rigid item (a backpack): the port bone is a node of
    /// its mesh, and the item hangs on that node of the owner's object.
    pub owner_rigid: bool,
    /// The owner's object name ([`rigid_object`]) when `owner_rigid`.
    pub owner_object: String,
    pub mount: Mount,
    /// Bone → item root, in the game's joint space.
    pub item_root: glam::Mat4,
    /// On a hand port: the hand (`EHandMode`) and the grip's carry style.
    pub grip: Option<(&'static str, String)>,
    /// A carried item's default loadout (its magazine, sight; none for an
    /// armour piece), less the ports the worn loadout fills
    /// ([`super::carried_loadout`]).
    pub loadout: Vec<LoadoutPart>,
    /// Those filled ports of the item.
    filled_ports: Vec<String>,
}

/// A character's body and garments (see the module docs).
#[derive(Clone, Default)]
pub struct Outfit {
    pub body: Option<Body>,
    /// Zone hashes of the body the garments cover.
    pub body_hidden_zones: HashSet<u32>,
    pub garments: Vec<GarmentMesh>,
    pub rigid: Vec<RigidPiece>,
    /// CHF ports (lowercase) hidden by a garment, with every port under them.
    hidden_chf_ports: HashSet<String>,
    /// The worn `.skin`s (DataCore paths, lowercase) of the CHF items on
    /// those ports.
    hidden_chf_geometry: HashSet<String>,
    /// The tags the worn items publish to the head items
    /// ([`super::clothing::Clothing::head_tags`]).
    head_tags: Vec<String>,
}

impl Outfit {
    /// Just `body` (if any), nothing worn over it.
    pub fn with_body(body: Option<Body>) -> Self {
        Self { body, ..Self::default() }
    }

    /// The CHF character's body dressed in the `loadout` (empty: just the
    /// body). Garments that fail to load are reported on stderr and skipped.
    pub fn load(p4k: &MappedP4k, db: &Database, chf: &ChfData, loadout: &[LoadoutEntry]) -> Self {
        let body = load_chf_body(p4k, db, chf);
        if loadout.is_empty() {
            return Self::with_body(body);
        }
        let root_port = chf.itemport.name.to_string();
        let worn = resolve_garments(db, loadout, gender_tag(chf.dna.gender_hash), &root_port);
        let gender = gender_tag(chf.dna.gender_hash);
        let rigid: Vec<RigidPiece> = worn.rigid.iter().filter_map(|g| match rigid_piece(p4k, db, chf, &worn.garments, &worn.rigid, g, gender) {
            Ok(r) => Some(r),
            Err(e) => {
                eprintln!("rigid item {}: skipped ({e})", g.item);
                None
            }
        }).collect();
        let garments: Vec<(Garment, HeadMesh, BindPoseSkeleton, PartSource)> = worn
            .garments
            .into_iter()
            .filter_map(|g| match load_skin_part(p4k, &g.geometry, &g.material) {
                Ok((mesh, skeleton, mut source)) => {
                    source.palette = garment_palette(db, &g);
                    Some((g, mesh, skeleton, source))
                }
                Err(e) => {
                    eprintln!("garment {}: skipped ({e})", g.item);
                    None
                }
            })
            .collect();

        let body_clothing = body
            .as_ref()
            .and_then(|b| db.record_by_id(&b.item.record))
            .map(|record| clothing_params(db, record))
            .unwrap_or_default();
        let mut layers = vec![Worn { port: &root_port, clothing: &body_clothing }];
        layers.extend(garments.iter().map(|(g, ..)| Worn { port: &g.port, clothing: &g.clothing }));
        let mut hidden = hidden_zones(&layers).into_iter();
        let body_hidden_zones = hidden.next().unwrap_or_default();
        let garments: Vec<GarmentMesh> = garments
            .into_iter()
            .zip(hidden)
            .map(|((garment, mesh, skeleton, source), hidden_zones)| GarmentMesh {
                garment,
                mesh,
                skeleton,
                source: Arc::new(source),
                hidden_zones,
            })
            .collect();
        let hidden = hidden_ports_under(&chf.itemport, &worn.hidden_ports);
        let hidden_chf_ports = hidden.iter().map(|p| p.name.to_string().to_lowercase()).collect();
        let hidden_chf_geometry = hidden
            .iter()
            .filter(|p| !p.id.is_empty())
            .filter_map(|p| db.record_by_id(&p.id))
            .filter_map(|record| {
                let variants = starbreaker_datacore::loadout::sub_geometry_variants(db, record);
                pick_worn_variant(&variants, gender).map(|v| geometry_path(&v.geometry_path).to_lowercase())
            })
            .collect();
        let head_tags: Vec<String> = garments
            .iter()
            .map(|g| &g.garment)
            .chain(rigid.iter().map(|r| &r.garment))
            .flat_map(|g| g.clothing.head_tags.iter().cloned())
            .collect();
        Self { body, body_hidden_zones, garments, rigid, hidden_chf_ports, hidden_chf_geometry, head_tags }
    }

    /// Whether the CHF item `item` is worn: its port is not hidden, and it
    /// is the mesh its item draws under the worn head wear
    /// ([`HeadItem::shown`]: the hair or its cap, not both).
    pub fn wears(&self, item: &HeadItemMesh) -> bool {
        self.shows(&item.item)
    }

    /// [`Self::wears`] for an item not loaded yet.
    pub fn shows(&self, item: &HeadItem) -> bool {
        !self.hidden_chf_ports.contains(&item.port.to_lowercase()) && item.shown(&self.head_tags)
    }

    /// The tags the worn items publish to the head items.
    pub fn head_tags(&self) -> &[String] {
        &self.head_tags
    }

    /// Whether the CHF item worn as the `.skin` at `path` (P4k or DataCore
    /// path) is on a hidden port.
    pub fn hides_geometry(&self, path: &str) -> bool {
        self.hidden_chf_geometry.contains(&geometry_path(path).to_lowercase())
    }

    /// The CHF ports (lowercase) a garment covers, with every port under
    /// them (a full helmet covers `Head_ItemPort`).
    pub fn covered_ports(&self) -> BTreeSet<String> {
        self.hidden_chf_ports.iter().cloned().collect()
    }

    /// Whether `skin_path` (P4k path) is the mesh of the body or a garment.
    pub(crate) fn is_piece(&self, skin_path: &str) -> bool {
        self.body.iter().map(|b| &b.source.skin_path).chain(self.garments.iter().map(|g| &g.source.skin_path))
            .any(|p| p.eq_ignore_ascii_case(skin_path))
    }

    /// The `root_entity.character.outfit` block (see the module docs):
    /// `covered_objects` names the rig parts (and the head) that a covered
    /// CHF port hides; `head_covered` whether the head is one of them.
    pub(crate) fn scene_block(&self, head_covered: bool, covered_objects: &BTreeSet<String>) -> Value {
        let zones = |z: &HashSet<u32>| z.iter().copied().collect::<BTreeSet<u32>>().into_iter().collect::<Vec<_>>();
        let body = self.body.as_ref().map(|b| {
            json!({
                "object": stem(&b.item.geometry),
                "record": b.item.record.to_string(),
                "port": b.item.port,
                "material": b.item.material,
                "source_geometry": b.item.geometry,
                "geometry": piece_geometry_path(&b.source.skin_path),
                "covered_zones": zones(&self.body_hidden_zones),
            })
        });
        let pieces: Vec<Value> = self
            .garments
            .iter()
            .map(|g| {
                json!({
                    "object": stem(&g.garment.geometry),
                    "class": g.garment.item,
                    "record": g.garment.record.to_string(),
                    "port": g.garment.port,
                    "port_path": g.garment.port_path,
                    "type": g.garment.item_type,
                    "material": g.garment.material,
                    "source_geometry": g.garment.geometry,
                    "geometry": piece_geometry_path(&g.source.skin_path),
                    "covered_zones": zones(&g.hidden_zones),
                    "head_tags": g.garment.clothing.head_tags,
                    "hidden_ports": g.garment.clothing.hidden_ports,
                })
            })
            .collect();
        let rigid: Vec<Value> = self
            .rigid
            .iter()
            .map(|r| {
                json!({
                    "object": rigid_object(&r.garment),
                    "class": r.garment.item,
                    "record": r.garment.record.to_string(),
                    "port": r.garment.port,
                    "port_path": r.garment.port_path,
                    "type": r.garment.item_type,
                    "owner": r.owner,
                    "bone": r.mount.bone,
                    "owner_rigid": r.owner_rigid,
                    "item_helper": r.mount.item_helper,
                    "source_geometry": r.garment.geometry,
                    "bone_to_item": r.item_root.to_cols_array(),
                    "pendulum": r.mount.pendulum,
                    "hand": r.grip.as_ref().map(|(hand, _)| *hand),
                    "carry_style": r.grip.as_ref().map(|(_, style)| style.as_str()),
                    "loadout": r.loadout,
                    "head_tags": r.garment.clothing.head_tags,
                    "hidden_ports": r.garment.clothing.hidden_ports,
                })
            })
            .collect();
        json!({
            "body": body,
            "pieces": pieces,
            "rigid": rigid,
            "covered_ports": self.covered_ports(),
            "head_covered": head_covered,
            "covered_objects": covered_objects,
        })
    }

    /// The rigid items as package children of `root`: each one's own mesh
    /// (and skeleton, for a `.cdf`) at its source path, shared like any item
    /// mesh, under its port bone with the bone-to-item-root transform as the
    /// child offset. Items that fail to load are reported and skipped.
    pub(crate) fn rigid_payloads(
        &self,
        p4k: &MappedP4k,
        db: &Database,
        root: &str,
        opts: &crate::pipeline::ExportOptions,
    ) -> Vec<crate::types::EntityPayload> {
        self.rigid
            .iter()
            .flat_map(|r| {
                let loaded = crate::pipeline::entity_export::export_entity_from_paths(
                    p4k,
                    &r.garment.geometry,
                    &r.garment.material,
                    &Default::default(),
                    opts,
                );
                let (mesh, materials, textures, nmc, palette, geometry_path, material_path, bones, skeleton_source_path) =
                    match loaded {
                        Ok(l) => l,
                        Err(e) => {
                            eprintln!("rigid item {}: mesh skipped ({e})", r.garment.item);
                            return Vec::new();
                        }
                    };
                let (offset_position, offset_rotation) = offset_parts(r.item_root);
                let object = rigid_object(&r.garment);
                let item = crate::types::EntityPayload {
                    mesh,
                    materials,
                    textures,
                    nmc,
                    palette,
                    geometry_path,
                    material_path,
                    bones,
                    skeleton_source_path,
                    entity_name: object.clone(),
                    entity_category: None,
                    attach_def_type: Some(r.garment.item_type.clone()),
                    thruster_anim_driver: None,
                    landing_gear_index: None,
                    docking_collar_port: None,
                    parent_node_name: r.mount.bone.clone(),
                    parent_entity_name: if r.owner_rigid { r.owner_object.clone() } else { root.to_owned() },
                    no_rotation: false,
                    offset_position,
                    offset_rotation,
                    offset_in_owner_frame: false,
                    detach_direction: [0.0; 3],
                    port_flags: String::new(),
                    ui_bindings: Vec::new(),
                };
                let loadout = match db.record_by_id(&r.garment.record) {
                    Some(record) => loadout_payloads(db, p4k, record, &object, &r.filled_ports, &r.loadout, &r.garment.geometry, &item, opts),
                    None => Vec::new(),
                };
                std::iter::once(item).chain(loadout).collect::<Vec<_>>()
            })
            .collect()
    }

    /// The body and the garments as rig parts, each with its covered zones.
    pub(crate) fn parts(&self) -> Vec<CharacterPart> {
        let body = self.body.iter().map(|b| CharacterPart {
            name: stem(&b.item.geometry),
            mesh: b.mesh.clone(),
            skeleton: b.skeleton.clone(),
            source: b.source.clone(),
            hidden_zones: self.body_hidden_zones.clone(),
            depth: 0,
        });
        let garments = self.garments.iter().map(|g| CharacterPart {
            name: stem(&g.garment.geometry),
            mesh: g.mesh.clone(),
            skeleton: g.skeleton.clone(),
            source: g.source.clone(),
            hidden_zones: g.hidden_zones.clone(),
            depth: g.garment.port_path.len(),
        });
        body.chain(garments).collect()
    }
}

/// The [`RigidPiece`] of the rigid item `item`: the owner of its port is the
/// item whose port path is its own less the last port (the body when that
/// is the root), from `garments` or the other rigid items.
fn rigid_piece(
    p4k: &MappedP4k,
    db: &Database,
    chf: &ChfData,
    garments: &[Garment],
    rigid: &[Garment],
    item: &Garment,
    gender: &str,
) -> Result<RigidPiece, super::CharacterError> {
    let err = |m: String| super::CharacterError::Loadout(m);
    let parent = &item.port_path[..item.port_path.len().saturating_sub(1)];
    let owner = garments.iter().chain(rigid).find(|g| g.port_path.as_slice() == parent);
    let record = match owner {
        Some(o) => db.record_by_id(&o.record),
        None if parent.len() == 1 => db.record_by_id(&chf.itemport.id),
        None => return Err(err(format!("no worn item owns port {}", item.port_path.join("/")))),
    }
    .ok_or_else(|| err("the port owner's record is not in DataCore".into()))?;
    // The helper is chosen by the wearer's and the item's tags (a
    // `shouldered` rifle takes the `shouldered` helper).
    let own = db.record_by_id(&item.record);
    let mut tags = vec![gender.to_owned()];
    if let Some(own) = own {
        tags.extend(super::wear::first_text(db, own, "Components[SAttachableComponentParams].AttachDef.Tags").iter().flat_map(|t| t.split_whitespace().map(str::to_owned)));
    }
    let mut mount = port_mount(db, record, &item.port, &tags)?
        .ok_or_else(|| err(format!("port {} is not a bone port", item.port)))?;
    // A hand holds the item by its grip for that hand: the grip's helper,
    // then the grip's offset from it.
    let mut grip = None;
    if mount.hand {
        let own = own.ok_or_else(|| err(format!("{}: the record is not in DataCore", item.item)))?;
        let hand = held_hand(p4k, db, gender, &mount.bone)?;
        let g = super::grip::grip(db, own, hand)?.ok_or_else(|| err(format!("{} has no {} grip", item.item, hand.mode())))?;
        mount.item_helper = g.helper.clone();
        grip = Some((hand, g));
    }
    let helper = match mount.item_helper.as_str() {
        "" => None,
        name => Some(helper_transform(p4k, &item.geometry, name)?),
    };
    let helper = match &grip {
        Some((_, g)) => Some(helper.unwrap_or(glam::Mat4::IDENTITY) * g.offset),
        None => helper,
    };
    // A carried item brings its default loadout; a port the worn loadout
    // fills (an item under this one) keeps that item.
    let object = rigid_object(item);
    let filled_ports: Vec<String> = garments
        .iter()
        .chain(rigid)
        .filter(|g| g.port_path.len() == item.port_path.len() + 1 && g.port_path.starts_with(&item.port_path))
        .map(|g| g.port.clone())
        .collect();
    let loadout = match own {
        Some(own) if !item.item_type.starts_with(super::catalogue::ARMOUR_TYPE_PREFIX) => {
            loadout_parts(db, own, &object, &item.port, &filled_ports)
        }
        _ => Vec::new(),
    };
    Ok(RigidPiece {
        garment: item.clone(),
        owner: owner.map(|o| o.item.clone()).unwrap_or_default(),
        owner_rigid: owner.is_some_and(|o| rigid.iter().any(|r| std::ptr::eq(r, o))),
        owner_object: owner.map(rigid_object).unwrap_or_default(),
        item_root: item_root(mount.offset, helper),
        mount,
        grip: grip.map(|(hand, g)| (hand.mode(), g.carry_style)),
        loadout,
        filled_ports,
    })
}

/// The hand of the hand port bone `bone` ([`super::grip::Hand::of_bone`]) in
/// the actor skeleton of `gender`.
pub(crate) fn held_hand(p4k: &MappedP4k, db: &Database, gender: &str, bone: &str) -> Result<super::grip::Hand, super::CharacterError> {
    let skeleton = super::body::actor_skeleton_path(db, gender)
        .ok_or_else(|| super::CharacterError::Loadout(format!("no actor skeleton for {gender}")))?;
    super::grip::Hand::of_bone(p4k, &skeleton, bone)
}

/// The object name of a rigid item in the package: an armour piece (a
/// backpack) is its class, as one is worn at a time; another item (a carried
/// item) is `<class>@<port>`, so the same rifle on two ports is two objects.
pub fn rigid_object(item: &Garment) -> String {
    if item.item_type.starts_with(super::catalogue::ARMOUR_TYPE_PREFIX) {
        item.item.clone()
    } else {
        format!("{}@{}", item.item, item.port)
    }
}

/// The tint palette a garment is worn with: the palette of the sub-geometry
/// node it wears (`SubGeometry[Tags = gender].Geometry.Palette`), else the
/// item's own, as `armour export` takes it (`pipeline::entity_export`). Its
/// shaders read it: without it they do not translate (WOR-1915).
fn garment_palette(db: &Database, garment: &Garment) -> Option<crate::mtl::TintPalette> {
    let record = db.record_by_id(&garment.record)?;
    crate::pipeline::query_geometry_variant_palette(db, record, &garment.geometry_tag)
        .or_else(|| crate::pipeline::query_tint_palette(db, record))
}

/// The package geometry path of a piece (the body or a garment, P4k or
/// DataCore path `skin_path`): one shared copy for every character, at
/// `Characters/Pieces/<folder>/<file>` (the source's last folder and file
/// name). The source directories are deep, and Windows cannot open library
/// paths past 260 characters; the folder and file name are unique over the
/// character `.skin` files of the game (checked on the LIVE build of
/// 10 Dec 2026: 18,534 files).
pub fn piece_geometry_path(skin_path: &str) -> String {
    let path = geometry_path(skin_path);
    let mut parts = path.rsplit('/');
    let file = parts.next().unwrap_or(&path);
    match parts.next() {
        Some(folder) => format!("Characters/Pieces/{folder}/{file}"),
        None => format!("Characters/Pieces/{file}"),
    }
}

/// A child offset (`offset_position`, `offset_rotation` in degrees) equal to
/// `m`: the inverse of [`super::rigid::offset_matrix`] (translation, then an
/// XYZ Euler rotation), the convention the package writers apply.
fn offset_parts(m: glam::Mat4) -> ([f32; 3], [f32; 3]) {
    let (_, rotation, translation) = m.to_scale_rotation_translation();
    let (x, y, z) = rotation.to_euler(glam::EulerRot::XYZ);
    (translation.to_array(), [x.to_degrees(), y.to_degrees(), z.to_degrees()])
}

/// The ports of the CHF tree under `root` that are in `hidden` or below
/// one that is.
fn hidden_ports_under<'p>(root: &'p ItemPort, hidden: &[String]) -> Vec<&'p ItemPort> {
    let mut out = Vec::new();
    let mut stack = vec![(root, false)];
    while let Some((port, parent_hidden)) = stack.pop() {
        let name = port.name.to_string();
        let is_hidden = parent_hidden || hidden.iter().any(|h| h.eq_ignore_ascii_case(&name));
        if is_hidden {
            out.push(port);
        }
        stack.extend(port.children.iter().map(|c| (c, is_hidden)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pieces_share_a_short_path_of_their_folder_and_file() {
        assert_eq!(
            piece_geometry_path(r"Data\Objects\Characters\Human\male_v7\armor\cds\m_cds_medium_armor_01_core.skin"),
            "Characters/Pieces/cds/m_cds_medium_armor_01_core.skin"
        );
        assert_eq!(piece_geometry_path("Objects/Characters/a/b.skin"), "Characters/Pieces/a/b.skin");
    }

    #[test]
    fn a_rigid_item_offset_rebuilds_its_bone_to_item_transform() {
        let m = super::super::rigid::offset_matrix(glam::Vec3::new(0.1, -0.2, 0.3), glam::Vec3::new(10.0, 20.0, 30.0))
            * glam::Mat4::from_translation(glam::Vec3::new(0.0, 0.05, -0.4)).inverse();
        let (position, rotation) = offset_parts(m);
        let back = super::super::rigid::offset_matrix(position.into(), rotation.into());
        assert!(back.abs_diff_eq(m, 1e-5), "{back:?} != {m:?}");
    }
}
