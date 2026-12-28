//! Synthetic split DDS fixtures for payload selection and the full-reader retry.

use std::cell::RefCell;
use std::collections::HashMap;

use zerocopy::IntoBytes;

use super::*;
use crate::DdsHeaderDxt10;
use crate::package::write_package_dds;
use crate::types::DDS_MAGIC;

#[derive(Default)]
struct IndexedSiblings {
    files: HashMap<String, Vec<u8>>,
    reads: RefCell<Vec<String>>,
    broken: Option<&'static str>,
    incorrect_len: Option<&'static str>,
}

impl ReadSibling for IndexedSiblings {
    fn read_sibling(&self, suffix: &str) -> Option<Vec<u8>> {
        let bytes = self.files.get(suffix)?;
        self.reads.borrow_mut().push(suffix.to_owned());
        if self.broken == Some(suffix) {
            return None;
        }
        Some(bytes.clone())
    }

    fn sibling_len(&self, suffix: &str) -> Option<usize> {
        let len = self.files.get(suffix)?.len();
        Some(len + (self.incorrect_len == Some(suffix)) as usize)
    }
}

fn header(format: u32, cube: bool) -> Vec<u8> {
    let header = DdsHeader {
        size: 124,
        flags: 0,
        width: 32,
        height: 32,
        pitch_or_linear_size: 0,
        depth: 0,
        mipmap_count: 5,
        reserved1: [0; 11],
        pixel_format: crate::DdsPixelFormat {
            size: 32,
            flags: 4,
            four_cc: *b"DX10",
            rgb_bit_count: 0,
            r_bit_mask: 0,
            g_bit_mask: 0,
            b_bit_mask: 0,
            a_bit_mask: 0,
        },
        surface_flags: 0,
        cubemap_flags: 0,
        reserved2: [0; 3],
    };
    let dx10 = DdsHeaderDxt10 {
        dxgi_format: format,
        resource_dimension: 3,
        misc_flag: if cube { 4 } else { 0 },
        array_size: 1,
        misc_flags2: 0,
    };
    let mut bytes = DDS_MAGIC.to_vec();
    bytes.extend_from_slice(header.as_bytes());
    bytes.extend_from_slice(dx10.as_bytes());
    bytes
}

// BC1 colour and BC4 alpha both use eight bytes per block.
fn fixture(missing: Option<u8>, cube: bool, headered_alpha: bool) -> (Vec<u8>, IndexedSiblings) {
    let sizes = [512, 128, 32, 8, 8];
    let faces = if cube { 6 } else { 1 };
    let mut siblings = IndexedSiblings::default();
    let mut colour = header(71, cube);
    let mut alpha = if headered_alpha { header(80, cube) } else { Vec::new() };
    let mut sizes = sizes.into_iter();
    for n in (1..=4).rev().filter(|n| Some(*n) != missing) {
        let size = sizes.next().unwrap() * faces;
        siblings.files.insert(format!(".{n}"), vec![n; size]);
        siblings.files.insert(format!(".{n}a"), vec![n + 10; size]);
    }
    for size in sizes {
        colour.extend(std::iter::repeat_n(20, size * faces));
        alpha.extend(std::iter::repeat_n(21, size * faces));
    }
    siblings.files.insert(".a".to_owned(), alpha);
    (colour, siblings)
}

#[test]
fn selected_chains_match_full_reader() {
    for (missing, cube, headered_alpha) in [
        (None, false, false),
        (None, true, true),
        (Some(3), false, true),
        (Some(4), false, false),
    ] {
        let (base, siblings) = fixture(missing, cube, headered_alpha);
        let full = DdsFile::from_split(&base, &siblings).unwrap();
        assert_eq!(full.mip_count(), 5);
        assert_eq!(full.alpha_mip_data.len(), 5);
        for requested in [0, 2, 4, 9] {
            let selected = DdsFile::from_split_selected(&base, &siblings, |colour, alpha| {
                (requested.min(colour - 1)..colour, requested.min(alpha - 1)..alpha)
            })
            .unwrap();
            let mip = requested.min(4);
            assert_eq!(selected.mip_count(), full.mip_count());
            assert_eq!(selected.alpha_mip_count(), full.alpha_mip_data.len());
            assert_eq!(selected.dds.mip_data[mip..], full.mip_data[mip..]);
            assert_eq!(selected.dds.alpha_mip_data[mip..], full.alpha_mip_data[mip..]);
            for level in mip..5 {
                assert_eq!(selected.alpha_mip_layout_for_mip(level), full.alpha_mip_layout_for_mip(level));
                assert_eq!(selected.alpha_mip_format_for_mip(level), full.alpha_mip_format_for_mip(level));
            }
            for alpha in [false, true] {
                let expected = write_package_dds(&full, requested as u32, alpha);
                if !cube && mip != 4 {
                    assert!(expected.is_some());
                }
                assert_eq!(selected.write_package_dds(requested as u32, alpha), expected);
            }
        }
    }
}

#[test]
fn skipped_numbered_mips_are_unread_and_rejected() {
    let (base, siblings) = fixture(None, false, false);
    let selected =
        DdsFile::from_split_selected(&base, &siblings, |_, _| (4..5, 4..5)).unwrap();
    assert_eq!(siblings.reads.borrow().as_slice(), &[".a"]);
    assert!(matches!(selected.decode_rgba(0), Err(DdsError::MipOmitted(0))));
    assert!(matches!(selected.decode_alpha_mip(0), Err(DdsError::MipOmitted(0))));
    assert!(matches!(selected.to_dds(), Err(DdsError::MipOmitted(0))));
    assert!(selected.write_package_dds(0, false).is_none());
    assert!(selected.write_package_dds(0, true).is_none());
    assert!(selected.decode_rgba(4).is_ok());
    assert!(selected.decode_alpha_mip(4).is_ok());
}

#[test]
fn shorter_alpha_chain_can_select_a_larger_image() {
    let (base, mut siblings) = fixture(None, false, true);
    for suffix in [".2a", ".1a", ".a"] {
        siblings.files.remove(suffix);
    }
    let full = DdsFile::from_split(&base, &siblings).unwrap();
    siblings.reads.borrow_mut().clear();
    let selected = DdsFile::from_split_selected(&base, &siblings, |colour, alpha| {
        assert_eq!((colour, alpha), (5, 2));
        let mip = 4.min(colour - 1).min(alpha - 1);
        (mip..mip + 1, mip..mip + 1)
    })
    .unwrap();
    assert_eq!(siblings.reads.borrow().as_slice(), &[".3", ".3a"]);
    assert_eq!(selected.decode_rgba(1).unwrap(), full.decode_rgba(1).unwrap());
    assert!(selected.write_package_dds(1, false).is_none());
    assert_eq!(selected.decode_alpha_mip(1).unwrap(), full.decode_alpha_mip(1).unwrap());
}

#[test]
fn indexed_damage_in_a_skipped_mip_does_not_shift_selected_data() {
    let (base, mut siblings) = fixture(None, false, false);
    siblings.broken = Some(".3");
    let selected = DdsFile::from_split_selected(&base, &siblings, |_, _| (2..3, 0..0)).unwrap();
    assert_eq!(siblings.reads.borrow().as_slice(), &[".a", ".2"]);
    assert_eq!(selected.dds.mip_data[2], siblings.files[".2"]);

    // The old reader dropped the broken .3 and treated .1's smaller payload as mip 2.
    let full = DdsFile::from_split(&base, &siblings).unwrap();
    assert_eq!(full.mip_data[2], siblings.files[".1"]);
}

#[test]
fn selected_read_failure_or_length_mismatch_retries_full_reader() {
    for (broken, incorrect_len) in [(Some(".2"), None), (None, Some(".2")), (None, Some(".a"))] {
        let (base, mut siblings) = fixture(None, false, false);
        siblings.broken = broken;
        siblings.incorrect_len = incorrect_len;
        let full = DdsFile::from_split(&base, &siblings).unwrap();
        let selected =
            DdsFile::from_split_selected(&base, &siblings, |_, _| (2..3, 0..0)).unwrap();
        assert_eq!(selected.dds.mip_data, full.mip_data);
        assert_eq!(selected.dds.alpha_mip_data, full.alpha_mip_data);
        assert_eq!(selected.to_dds().unwrap(), full.to_dds());
    }
}
