//! Where a planet or moon is in its star system: [`body_placement`].
//!
//! The system container nests its children: the star holds the planets, and a planet holds its
//! moons. The placement of a body is the product of the transforms on the way to it.

use glam::DMat4;
use starbreaker_p4k::MappedP4k;

use super::systems::{socpaks_in, system_directory};
use super::world_error;
use crate::Error;
use crate::socpak::{ChildSocpakRef, normalize_socpak_filter_key, read_child_socpak_refs};

/// The placement of the body container `path` in its star system, in metres.
pub(crate) fn body_placement(p4k: &MappedP4k, path: &str) -> Result<DMat4, Error> {
    let wanted = normalize_socpak_filter_key(path);
    let mut found = Vec::new();
    for parent in socpaks_in(p4k, system_directory(path)?) {
        collect(&read_child_socpak_refs(p4k, parent)?, &wanted, DMat4::IDENTITY, &mut found);
    }
    let [placement] = found.as_slice() else {
        return Err(world_error(format!("{path} has {} placements in its star system; expected one", found.len())));
    };
    Ok(*placement)
}

/// The placement of every `wanted` container in `children` and their inline children.
fn collect(children: &[ChildSocpakRef], wanted: &str, parent: DMat4, found: &mut Vec<DMat4>) {
    for child in children {
        let placement = parent * DMat4::from_cols_array_2d(&child.local_transform.map(|column| column.map(f64::from)));
        if normalize_socpak_filter_key(&child.socpak_path) == wanted {
            found.push(placement);
        }
        collect(&child.inline_children, wanted, placement, found);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::socpak::parse_child_socpak_refs_from_text_xml;

    /// The planet is turned by 180 degrees about Z, so its moon is on the other side.
    const SYSTEM: &str = r#"<ObjectContainer><ChildObjectContainers>
<Child external="1" name="Data/system/x/star.socpak" pos="0,0,0" rot="1,0,0,0"><ChildObjectContainers>
<Child external="1" name="Data/system/x/planet.socpak" pos="1000,0,0" rot="0,0,0,1"><ChildObjectContainers>
<Child external="1" name="Data/system/x/moon.socpak" pos="30,40,5" rot="1,0,0,0"/>
</ChildObjectContainers></Child></ChildObjectContainers></Child></ChildObjectContainers></ObjectContainer>"#;

    #[test]
    fn a_moon_is_placed_by_its_planet() {
        let children = parse_child_socpak_refs_from_text_xml(SYSTEM);
        let find = |name: &str| {
            let mut found = Vec::new();
            collect(&children, &normalize_socpak_filter_key(name), DMat4::IDENTITY, &mut found);
            found
        };
        let [moon] = find(r"Data\System\X\Moon.socpak")[..] else { panic!("one moon") };
        let (_, rotation, position) = moon.to_scale_rotation_translation();
        assert!((position - glam::DVec3::new(970.0, -40.0, 5.0)).length() < 1e-3, "{position}");
        assert!((rotation * glam::DVec3::X + glam::DVec3::X).length() < 1e-6, "{rotation}");
        assert!(find(r"Data\System\X\other.socpak").is_empty());
    }
}
