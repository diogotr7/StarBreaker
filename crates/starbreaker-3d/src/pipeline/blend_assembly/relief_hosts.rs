//! The slots of the decal host split (`decal_host.rs`): [`SceneMaterials::bind_relief_hosts`]
//! gives each relief decal a copy of its host's material with the relief in it.
//!
//! The port of `_bind_split_pom_decal_slots` in the add-on's `importer/builders.py` and
//! `ensure_relief_pom_host_clone` in `importer/relief_pom_host_binding.py`. A relief with no host,
//! or whose host is no solid surface, keeps the multiply that it has. The add-on binds what is
//! left: a host that is not finished, and a decal whose host is in another object (`foreign_hosts.rs`
//! finds that one). A decal with a surface of its own needs no host: it blends over what is under it
//! (WOR-3904).

use std::collections::BTreeMap;

use sha1::{Digest, Sha1};
use starbreaker_blend::{IdPropValue, Properties, PtrAlloc};
use starbreaker_nodes::relief_clear_tree;

use super::decal_rules::Role;
use super::material_source::{IDENTITY, SOURCE, VARIANT};
use super::scene_materials::{Counted, PaintedSlots, SceneMaterial, SceneMaterials, Unbound, MATERIAL_MODE};
use super::LinkedMeshInstance;

/// The version of the copy (`RELIEF_POM_HOST_MODE`).
const HOST_MODE: &str = "relief_pom_host_v2";
/// The names of the copies that the add-on makes of a decal have this mark too.
const HOST_NAME: &str = "__host_relief_";
/// The version (`RELIEF_POM_CLEAR_MODE`) and the name mark of a decal that draws nothing.
const CLEAR_MODE: &str = "relief_pom_clear_v1";
const CLEAR_NAME: &str = "__host_over_light";
const VARIANT_MODE: &str = "starbreaker_mesh_decal_variant_mode";
/// `uuid.NAMESPACE_URL`.
const NAMESPACE_URL: [u8; 16] = [0x6b, 0xa7, 0xb8, 0x11, 0x9d, 0xad, 0x11, 0xd1, 0x80, 0xb4, 0x00, 0xc0, 0x4f, 0xd4, 0x30, 0xc8];

/// What became of the decals, for the log: the text and its slots.
#[derive(Default)]
pub(super) struct Bindings(BTreeMap<String, usize>);

impl Bindings {
    fn count(&mut self, text: String) {
        *self.0.entry(text).or_default() += 1;
    }

    pub(super) fn log_lines(&self) -> impl Iterator<Item = String> + '_ {
        self.0.iter().map(|(text, slots)| format!("{text} ({slots} slots)"))
    }
}

impl SceneMaterials {
    /// `slots` has the material of each slot, and gets the copies.
    pub(super) fn bind_relief_hosts(&mut self, ptrs: &mut PtrAlloc, instances: &[LinkedMeshInstance], slots: &mut PaintedSlots) {
        for (instance_index, instance) in instances.iter().enumerate() {
            for (slot_index, slot) in instance.material_slots.iter().enumerate() {
                let Some(decal) = slots.names.get(&(instance_index, slot_index)).cloned() else { continue };
                if self.materials[&decal].role != Role::Relief {
                    continue;
                }
                let Some(host_slot) = slot.host_slot else {
                    self.bindings.count(format!("the exporter draws relief {decal} as a multiply: no host in its object"));
                    slots.unbound.insert((instance_index, slot_index), Unbound::OtherObject);
                    continue;
                };
                let Some(host) = slots.names.get(&(instance_index, host_slot)).cloned() else {
                    let host = instance.material_slots.get(host_slot).map_or("no slot", |slot| &slot.name);
                    self.bindings.count(format!("the add-on binds relief {decal}: its host {host} is not finished"));
                    slots.unbound.insert((instance_index, slot_index), Unbound::HostNotWritten);
                    continue;
                };
                match self.host_copy(ptrs, &decal, &host) {
                    Some(copy) => {
                        self.bindings.count(format!("the exporter draws relief {decal} on {host}"));
                        slots.names.insert((instance_index, slot_index), copy);
                    }
                    None => self.bindings.count(format!("the exporter draws relief {decal} as a multiply: {host} is no solid surface")),
                }
            }
        }
    }

    /// A relief decal can draw in a copy of this material.
    pub(super) fn can_host(&self, name: &str) -> bool {
        let host = &self.materials[name];
        host.role == Role::Host && self.library.can_host_relief(&host.tree)
    }

    /// The name of the copy of `host` that draws `decal`, one for each pair.
    pub(super) fn host_copy(&mut self, ptrs: &mut PtrAlloc, decal: &str, host: &str) -> Option<String> {
        let (base, source) = (&self.materials[decal], &self.materials[host]);
        if source.role != Role::Host {
            return None;
        }
        let host_key = material_key(&source.properties);
        let name = format!("{decal}{HOST_NAME}{host_key}");
        if self.materials.contains_key(&name) {
            return Some(name);
        }
        let tree = self.library.relief_host_tree(ptrs, &source.tree, &base.tree)?;
        let base_key = material_key(&base.properties);
        let identity = format!("decal_host_variant:{}", uuid5(&format!("{base_key}:{host_key}:{HOST_MODE}")));
        let mut properties: Vec<_> = source.properties.values().iter().filter(|(key, _)| key != IDENTITY).cloned().collect();
        let own = [
            (IDENTITY, &*identity),
            (MATERIAL_MODE, HOST_MODE),
            ("starbreaker_decal_host_material_key", &*host_key),
            ("starbreaker_decal_host_base_key", &*base_key),
            ("starbreaker_decal_host_material_name", host),
            (VARIANT_MODE, HOST_MODE),
        ];
        properties.extend(own.map(|(key, value)| (key.to_string(), IdPropValue::String(value.to_string()))));
        let copy = SceneMaterial {
            tree_ptr: ptrs.alloc(),
            tree,
            cull_back: source.cull_back,
            blended: source.blended,
            properties: Properties::new(ptrs, properties),
            cycles: Properties::default(),
            role: Role::Other,
            counted: Counted::No,
        };
        self.materials.insert(name.clone(), copy);
        Some(name)
    }

    /// The name of the copy of `decal` that draws nothing, for its faces over a light
    /// (`ensure_relief_pom_clear_variant`).
    pub(super) fn clear_copy(&mut self, ptrs: &mut PtrAlloc, decal: &str) -> String {
        let name = format!("{decal}{CLEAR_NAME}");
        if self.materials.contains_key(&name) {
            return name;
        }
        let base = &self.materials[decal];
        let identity = format!("decal_host_variant:{}", uuid5(&format!("{}:{CLEAR_MODE}", material_key(&base.properties))));
        let own = [(IDENTITY, &*identity), (MATERIAL_MODE, CLEAR_MODE), (VARIANT_MODE, CLEAR_MODE)];
        let mut properties: Vec<_> =
            base.properties.values().iter().filter(|(key, _)| own.iter().all(|(own, _)| own != key)).cloned().collect();
        properties.extend(own.map(|(key, value)| (key.to_string(), IdPropValue::String(value.to_string()))));
        let copy = SceneMaterial {
            tree_ptr: ptrs.alloc(),
            tree: relief_clear_tree(ptrs),
            cull_back: base.cull_back,
            blended: base.blended,
            properties: Properties::new(ptrs, properties),
            cycles: Properties::default(),
            role: Role::Other,
            counted: Counted::No,
        };
        self.materials.insert(name.clone(), copy);
        name
    }
}

impl SceneMaterial {
    /// It is a copy of a host with a relief decal in it.
    pub(super) fn is_host_copy(&self) -> bool {
        self.properties.text(VARIANT_MODE) == Some(HOST_MODE)
    }
}

/// `_decal_host_material_key`: the same in each export of the same material.
fn material_key(properties: &Properties) -> String {
    let parts = [IDENTITY, SOURCE, VARIANT].into_iter().filter_map(|name| properties.text(name)).collect::<Vec<_>>();
    uuid5(&parts.join(":"))[..8].to_string()
}

/// `uuid.uuid5(uuid.NAMESPACE_URL, name).hex`.
fn uuid5(name: &str) -> String {
    let digest = Sha1::new().chain_update(NAMESPACE_URL).chain_update(name).finalize();
    let mut bytes: [u8; 16] = digest[..16].try_into().expect("a SHA-1 has 20 bytes");
    bytes[6] = bytes[6] & 0x0f | 0x50; // the version
    bytes[8] = bytes[8] & 0x3f | 0x80; // the variant
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The value that Python's `uuid` gives.
    #[test]
    fn a_key_is_the_one_of_the_add_on() {
        assert_eq!(uuid5("WOR-3845"), "745c19d9cb525e1a8bd83afe9c28e834");
    }
}
