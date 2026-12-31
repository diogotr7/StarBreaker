//! What looks random in the places of the objects: the seed of a point ([`point_seed`], [`cover_seed`]), its rolls
//! ([`Rolls`]), the table of 256 numbers that turns, moves and sizes the objects ([`table`]), and the number that an object
//! gives to its material ([`own_number`]). All of it is fixed by the place on the body, with 32-bit numbers that wrap.

/// The seed of the point `id` of the cell `[column, row]`. `tile` is where the point is in its ground tile.
pub(super) fn point_seed([column, row]: [i32; 2], tile: [i32; 2], id: u32) -> u32 {
    let cell = hash(hash(column.wrapping_mul(2000) as u32).wrapping_add(hash(row as u32)));
    let place = tile.map(|at| hash(at as u32));
    hash(cell.wrapping_add(place[0]).wrapping_add(place[1]).wrapping_add(id))
}

/// The seed of a cell of the ground cover, which counts row by row in its patch. The game leaves out the row of the patch
/// and its face, so there are patches with the same seeds.
pub(super) fn cover_seed(patch_size: f32, patch_column: i32, cell: u32) -> u32 {
    let patch = hash((patch_size as i32).wrapping_add(patch_column.wrapping_mul(2)) as u32);
    hash(patch.wrapping_add(cell))
}

/// The integer hash of Thomas Wang. The game shifts to the right with the sign.
fn hash(key: u32) -> u32 {
    let shifted = |key: u32, by: u32| (key as i32 >> by) as u32;
    let mut key = key.wrapping_add(!(key << 15));
    key ^= shifted(key, 10);
    key = key.wrapping_mul(9);
    key ^= shifted(key, 6);
    key = key.wrapping_add(!(key << 11));
    key ^ shifted(key, 16)
}

/// The rolls of a point: the generator of the C library of Windows with a state of 64 bits.
pub(super) struct Rolls(u64);

impl Rolls {
    pub(super) fn new(seed: u32) -> Self {
        Self(seed.into())
    }
}

impl Iterator for Rolls {
    type Item = u32;

    fn next(&mut self) -> Option<u32> {
        self.0 = self.0.wrapping_mul(0x343_FD).wrapping_add(0x26_9EC3);
        Some((self.0 >> 16) as u32)
    }
}

/// A roll as a part of 100.
pub(super) fn percent(roll: u32) -> f32 {
    roll as f32 * 100.0 * 2.0_f32.powi(-32)
}

/// Entry `number` of the table, 0 to 1. The table repeats.
pub(super) fn table(number: u32) -> f32 {
    f32::from(TABLE[(number & 255) as usize]) / 255.0
}

/// The number that the material of an object gets: the low byte of the seed that turns and sizes it, and never 0. Read from
/// the program (0x142b01035 for trees, rocks and large plants, 0x1429c0e5a for the ground cover, in 5.0.205.33738). It is
/// that of the game for all 21,848 trees and rocks and all 178 objects of the ground cover of a frame (WOR-4780).
pub(super) fn own_number(seed: u32) -> u8 {
    (seed as u8).max(1)
}

/// The table of the program (0x148a38210 in 5.0.205.33738). It is in no data file: it is the well-known random table of
/// the game Doom.
const TABLE: [u8; 256] = [
    0, 8, 109, 220, 222, 241, 149, 107, 75, 248, 254, 140, 16, 66, 74, 21,
    211, 47, 80, 242, 154, 27, 205, 128, 161, 89, 77, 36, 95, 110, 85, 48,
    212, 140, 211, 249, 22, 79, 200, 50, 28, 188, 52, 140, 202, 120, 68, 145,
    62, 70, 184, 190, 91, 197, 152, 224, 149, 104, 25, 178, 252, 182, 202, 182,
    141, 197, 4, 81, 181, 242, 145, 42, 39, 227, 156, 198, 225, 193, 219, 93,
    122, 175, 249, 0, 175, 143, 70, 239, 46, 246, 163, 53, 163, 109, 168, 135,
    2, 235, 25, 92, 20, 145, 138, 77, 69, 166, 78, 176, 173, 212, 166, 113,
    94, 161, 41, 50, 239, 49, 111, 164, 70, 60, 2, 37, 171, 75, 136, 156,
    11, 56, 42, 146, 138, 229, 73, 146, 77, 61, 98, 196, 135, 106, 63, 197,
    195, 86, 96, 203, 113, 101, 170, 247, 181, 113, 80, 250, 108, 7, 255, 237,
    129, 226, 79, 107, 112, 166, 103, 241, 24, 223, 239, 120, 198, 58, 60, 82,
    128, 3, 184, 66, 143, 224, 145, 224, 81, 206, 163, 45, 63, 90, 168, 114,
    59, 33, 159, 95, 28, 139, 123, 98, 125, 196, 15, 70, 194, 253, 54, 14,
    109, 226, 71, 17, 161, 93, 186, 87, 244, 138, 20, 52, 123, 251, 26, 36,
    17, 46, 52, 231, 232, 76, 31, 221, 84, 37, 216, 165, 212, 106, 197, 242,
    98, 43, 39, 175, 254, 145, 190, 84, 118, 222, 187, 136, 120, 163, 236, 249,
];

#[cfg(test)]
mod tests {
    use super::*;

    /// The hash of an independent port in Python (WOR-4746), whose objects are those of a game frame.
    #[test]
    fn the_hash_keeps_the_sign_of_its_shifts() {
        assert_eq!([0, 1, -2000, 123_456].map(|key: i32| hash(key as u32)), [0, 0x2374_4b91, 0x77cd_2425, 0x641c_ecd1]);
    }

    #[test]
    fn every_part_of_the_place_changes_the_seed() {
        let seed = point_seed([3, -4], [500, 700], 9);
        for other in [point_seed([4, -4], [500, 700], 9), point_seed([3, 4], [500, 700], 9), point_seed([3, -4], [501, 700], 9), point_seed([3, -4], [500, 701], 9), point_seed([3, -4], [500, 700], 10)] {
            assert_ne!(seed, other);
        }
        assert_eq!(seed, point_seed([3, -4], [500, 700], 9));
    }

    #[test]
    fn the_number_of_an_object_is_the_low_byte_of_its_seed_and_never_0() {
        assert_eq!([1, 255, 0x1234_5678, u32::MAX].map(own_number), [1, 255, 0x78, 255]);
        assert_eq!([0, 256, 0xffff_ff00].map(own_number), [1; 3]);
    }

    #[test]
    fn the_rolls_are_those_of_the_c_library() {
        // rand() of Windows after srand(1), which keeps 15 bits of each roll.
        assert_eq!(Rolls::new(1).take(4).map(|roll| roll & 0x7fff).collect::<Vec<_>>(), [41, 18467, 6334, 26500]);
    }
}
