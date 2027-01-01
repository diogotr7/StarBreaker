//! Child object containers named by a socpak's root manifest (`<name>.xml`).
//!
//! `read_child_socpak_refs` returns the root's direct `<Child external="1">`
//! entries as `ChildSocpakRef`s. A `<Child>` may carry its own inline
//! `<ChildObjectContainers>`, nested to any depth; those come back as the
//! ref's `inline_children` (transforms relative to that child), not as
//! siblings.
//!
//! System manifests use this: `stantonsystem.xml` lists Hurston under the
//! star and Hurston's moons inline under Hurston, while `stanton1.socpak`'s
//! own manifest lists only Hurston's surface content. In LIVE 4.x (Stanton,
//! Pyro, Nyx) the inline list and the child's own manifest never name the
//! same socpak path, so a container's children are both lists
//! (`merge_child_refs`).

use std::collections::{HashMap, HashSet};

use quick_xml::events::{BytesStart, Event};
use quick_xml::{Reader, XmlVersion};
use starbreaker_p4k::{MappedP4k, P4kArchive};

use super::{normalize_socpak_filter_key, normalize_socpak_path, parse_csv_f64, pos_rot_scale_to_4x4};
use crate::error::Error;

#[derive(Debug, Clone)]
pub(crate) struct ChildSocpakRef {
    pub socpak_path: String,
    pub entity_name: String,
    pub class_name: String,
    pub local_transform: [[f32; 4]; 4],
    /// The place in `local_transform` before it was rounded: on the ground of a planet an `f32` is up to 6 cm off.
    pub position: [f64; 3],
    /// GUID of the child's `StarMapObject`, as written. Only a child that the star map shows has one.
    pub star_map_record: Option<String>,
    /// The children the parent manifest lists inline under this `<Child>`,
    /// placed relative to this child.
    pub inline_children: Vec<ChildSocpakRef>,
}

pub(crate) fn read_child_socpak_refs(
    p4k: &MappedP4k,
    socpak_path: &str,
) -> Result<Vec<ChildSocpakRef>, Error> {
    let p4k_path = normalize_socpak_path(socpak_path);
    let entry = p4k
        .entry_case_insensitive(&p4k_path)
        .ok_or_else(|| Error::MissingSocpak(p4k_path.clone()))?;
    let socpak_data = p4k
        .read(entry)
        .map_err(|e| Error::P4kRead(format!("{p4k_path}: {e}")))?;
    let inner = P4kArchive::from_bytes(&socpak_data)
        .map_err(|e| Error::P4kRead(format!("ZIP parse {p4k_path}: {e}")))?;

    let root_name = socpak_path
        .rsplit(&['/', '\\'])
        .next()
        .unwrap_or(socpak_path)
        .strip_suffix(".socpak")
        .unwrap_or(socpak_path)
        .to_ascii_lowercase();
    let root_xml_name = format!("{root_name}.xml");
    let Some(entry) = inner.entries().iter().find(|entry| {
        entry.name.replace('/', "\\").to_ascii_lowercase() == root_xml_name
    }) else {
        return Ok(Vec::new());
    };

    let data = inner
        .read(entry)
        .map_err(|e| Error::P4kRead(format!("{}: {e}", entry.name)))?;
    let Ok(text) = std::str::from_utf8(&data) else {
        return Ok(Vec::new());
    };
    Ok(parse_child_socpak_refs_from_text_xml(text))
}

/// The children of a container placed by a parent: the parent's inline list
/// first, then the container's own manifest list. An own entry that names
/// the same instance (socpak path and entity name) as an inline one is
/// dropped, so a child both lists name loads once.
pub(crate) fn merge_child_refs(
    inline: Vec<ChildSocpakRef>,
    own: Vec<ChildSocpakRef>,
) -> Vec<ChildSocpakRef> {
    let key = |child: &ChildSocpakRef| {
        (normalize_socpak_filter_key(&child.socpak_path), child.entity_name.clone())
    };
    let named: HashSet<_> = inline.iter().map(key).collect();
    let mut merged = inline;
    merged.extend(own.into_iter().filter(|child| !named.contains(&key(child))));
    merged
}

/// Where an open element sits in the child tree.
enum Open {
    /// A `<ChildObjectContainers>` whose entries belong to the current owner.
    List,
    /// A `<Child>` in a list; `true` when it was kept (external, named) and
    /// is the owner of any list inside it.
    Child(bool),
    Other,
}

pub(crate) fn parse_child_socpak_refs_from_text_xml(text: &str) -> Vec<ChildSocpakRef> {
    let mut reader = Reader::from_str(text);
    reader.config_mut().trim_text(true);
    let mut buf = Vec::new();
    let mut open: Vec<Open> = Vec::new();
    // Kept `<Child>` elements still open, innermost last. A list's entries go
    // to the innermost one, or to the root list when none is open.
    let mut owners: Vec<ChildSocpakRef> = Vec::new();
    let mut roots = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let name = e.name();
                // The root element's list, or the inline list of a kept child.
                let in_owner = open.len() == 1 || matches!(open.last(), Some(Open::Child(true)));
                let entry = if in_owner && name.as_ref() == "ChildObjectContainers" {
                    Open::List
                } else if matches!(open.last(), Some(Open::List)) && name.as_ref() == "Child" {
                    match child_ref(&e) {
                        Some(child) => {
                            owners.push(child);
                            Open::Child(true)
                        }
                        None => Open::Child(false),
                    }
                } else {
                    Open::Other
                };
                open.push(entry);
            }
            Ok(Event::Empty(e)) => {
                if matches!(open.last(), Some(Open::List))
                    && e.name().as_ref() == "Child"
                    && let Some(child) = child_ref(&e)
                {
                    attach(child, &mut owners, &mut roots);
                }
            }
            Ok(Event::End(_)) => {
                if let Some(Open::Child(true)) = open.pop() {
                    let child = owners.pop().expect("a kept child is open");
                    attach(child, &mut owners, &mut roots);
                }
            }
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(e) => {
                log::warn!("failed to parse socpak child manifest XML: {e}");
                break;
            }
        }
        buf.clear();
    }

    roots
}

fn attach(child: ChildSocpakRef, owners: &mut [ChildSocpakRef], roots: &mut Vec<ChildSocpakRef>) {
    match owners.last_mut() {
        Some(owner) => owner.inline_children.push(child),
        None => roots.push(child),
    }
}

/// A `<Child>` element as a ref, or `None` when it is not an external socpak.
fn child_ref(element: &BytesStart<'_>) -> Option<ChildSocpakRef> {
    let mut attrs = HashMap::new();
    for attr in element.attributes().flatten() {
        let key = attr.key.as_ref().to_owned();
        if let Ok(value) = attr.normalized_value(XmlVersion::Implicit1_0) {
            attrs.insert(key, value.into_owned());
        }
    }
    if attrs.get("external").map(String::as_str) != Some("1") {
        return None;
    }
    let socpak_path = attrs.get("name")?.clone();
    let text = |key: &str, default: &str| attrs.get(key).map(String::as_str).unwrap_or(default).to_string();
    let pos = parse_csv_f64(&text("pos", "0,0,0"));
    let rot = parse_csv_f64(&text("rot", "1,0,0,0"));
    Some(ChildSocpakRef {
        socpak_path,
        entity_name: text("entityName", ""),
        class_name: text("class", ""),
        local_transform: pos_rot_scale_to_4x4(&pos, &rot, &[1.0, 1.0, 1.0]),
        position: [0, 1, 2].map(|axis| pos.get(axis).copied().unwrap_or(0.0)),
        star_map_record: attrs.get("starMapRecord").cloned(),
        inline_children: Vec::new(),
    })
}
