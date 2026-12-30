//! The skin meshes of one skeleton as one random-walk medium: [`SkinMedia`], the port of
//! `apply_skin_media` in the add-on (`importer/skin_medium.py`, which has the reasons).
//!
//! The members are the meshes on one armature with a material that scatters. The one
//! with the most vertices is the host: its last modifier joins the others, the sources. A
//! source has drivers that keep it out of every ray while the host renders it.

use std::collections::HashMap;

use starbreaker_blend::action::ID_ADT_OFFSET;
use starbreaker_blend::node_tree::{DriverVariable, NodeGroup, ObjectDrivers};
use starbreaker_blend::{
    write_i16, write_ptr, NodesModifier, PtrAlloc, OB_HIDE_CAMERA, OB_HIDE_DIFFUSE, OB_HIDE_GLOSSY, OB_HIDE_SHADOW,
    OB_HIDE_TRANSMISSION, OB_HIDE_VOLUME_SCATTER,
};
use starbreaker_nodes::{skin_medium_group, SkinSource};

use crate::error::Error;

/// On a source: the name of its host (`PROP_SKIN_MEDIUM_HOST` in the add-on).
pub(super) const HOST_PROPERTY: &str = "starbreaker_skin_medium_host";
/// The properties that keep an object out of each type of ray, and their bits in the file.
const RAYS: [(&str, i16); 6] = [
    ("visible_camera", OB_HIDE_CAMERA),
    ("visible_diffuse", OB_HIDE_DIFFUSE),
    ("visible_glossy", OB_HIDE_GLOSSY),
    ("visible_transmission", OB_HIDE_TRANSMISSION),
    ("visible_volume_scatter", OB_HIDE_VOLUME_SCATTER),
    ("visible_shadow", OB_HIDE_SHADOW),
];
/// `Object.visibility_flag`.
const VISIBILITY_OFFSET: usize = 1082;

/// A mesh object on an armature.
#[derive(Clone, Copy)]
pub(super) struct SkinnedMesh<'a> {
    /// Its place in the mesh objects of the scene.
    pub entry: usize,
    pub object: u64,
    pub name: &'a str,
    pub armature: u64,
    pub vertices: usize,
    pub hidden: bool,
    /// The addresses of its materials, in slot order.
    pub materials: &'a [u64],
    /// `SceneMaterials::is_skin`.
    pub is_skin: Option<bool>,
}

/// A mesh that the host renders.
struct Source {
    host: String,
    host_hidden: bool,
    drivers: ObjectDrivers,
}

/// The skin media of one `scene.blend`.
#[derive(Default)]
pub(super) struct SkinMedia {
    groups: Vec<NodeGroup>,
    /// By entry.
    hosts: HashMap<usize, NodesModifier>,
    sources: HashMap<usize, Source>,
    /// An armature has a mesh whose part in the medium only the add-on knows: it makes the medium.
    unfinished: bool,
}

impl SkinMedia {
    pub(super) fn plan(ptrs: &mut PtrAlloc, meshes: &[SkinnedMesh]) -> Self {
        let mut media = Self::default();
        let mut armatures: Vec<u64> = Vec::new();
        for mesh in meshes {
            if !armatures.contains(&mesh.armature) {
                armatures.push(mesh.armature);
            }
        }
        for armature in armatures {
            let on_armature = || meshes.iter().filter(|mesh| mesh.armature == armature);
            if on_armature().any(|mesh| mesh.is_skin.is_none()) {
                media.unfinished = true;
                continue;
            }
            let mut members: Vec<_> = on_armature().filter(|mesh| mesh.is_skin == Some(true)).copied().collect();
            members.sort_by_key(|mesh| (mesh.vertices, mesh.name));
            let Some(host) = members.pop().filter(|_| !members.is_empty()) else { continue };
            members.sort_by_key(|mesh| mesh.name);
            media.join(ptrs, &host, &members);
        }
        media
    }

    fn join(&mut self, ptrs: &mut PtrAlloc, host: &SkinnedMesh, members: &[SkinnedMesh]) {
        let sources: Vec<_> = members
            .iter()
            .map(|mesh| SkinSource { name: mesh.name, object: mesh.object, hidden: mesh.hidden, materials: mesh.materials })
            .collect();
        let group = skin_medium_group(ptrs, host.name, &sources);
        self.hosts.insert(host.entry, NodesModifier::new(ptrs, group.ptr()));
        self.groups.push(group);
        // A hidden host renders nothing, so each source renders itself again.
        let hidden = DriverVariable { name: "hidden".into(), object: Some(host.object), data_path: "hide_render".into(), fallback: None };
        for mesh in members {
            let drivers = ObjectDrivers::new(ptrs, &RAYS.map(|(property, _)| property), "hidden", &hidden);
            self.sources.insert(mesh.entry, Source { host: host.name.to_string(), host_hidden: host.hidden, drivers });
        }
    }

    /// The add-on has nothing to join in this file.
    pub(super) fn is_finished(&self) -> bool {
        !self.unfinished
    }

    /// The modifier of the mesh object `entry`, if it is a host.
    pub(super) fn modifier(&self, entry: usize) -> Option<NodesModifier> {
        self.hosts.get(&entry).copied()
    }

    /// The name of the host of the mesh object `entry`, if it is a source.
    pub(super) fn host_of(&self, entry: usize) -> Option<&str> {
        self.sources.get(&entry).map(|source| &*source.host)
    }

    /// Put the drivers of a source on its `Object`, with the values that they give now.
    pub(super) fn drive_object(&self, data: &mut [u8], entry: usize) {
        let Some(source) = self.sources.get(&entry) else { return };
        write_ptr(data, ID_ADT_OFFSET, source.drivers.anim_data_ptr());
        if !source.host_hidden {
            let rays = RAYS.iter().fold(0, |bits, (_, bit)| bits | bit);
            let shown = i16::from_le_bytes([data[VISIBILITY_OFFSET], data[VISIBILITY_OFFSET + 1]]);
            write_i16(data, VISIBILITY_OFFSET, shown | rays);
        }
    }

    /// Write the drivers of a source among the data of its object.
    pub(super) fn write_drivers(&self, out: &mut dyn starbreaker_blend::BlendSink, entry: usize) {
        if let Some(source) = self.sources.get(&entry) {
            source.drivers.write(out);
        }
    }

    /// The node groups of the modifiers.
    pub(super) fn write_groups(&self, out: &mut dyn starbreaker_blend::BlendSink) -> Result<(), Error> {
        let written = self.groups.iter().try_for_each(|group| group.write(out));
        written.map_err(|error| Error::Other(format!("skin media of scene.blend: {error}")))
    }
}
