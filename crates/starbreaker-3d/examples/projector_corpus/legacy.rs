//! Frozen geometry/count oracle for WOR-1064's LIVE corpus guard.
//!
//! Mirrors the cursor in included_objects.rs at base 8e93a2c78, including its
//! four-byte recovery scan. It is test evidence, never a production decoder.
//! `uncertain` also models b800ac439's whole-chunk unknown-type rejection.
pub struct Scan {
    pub geometry: usize,
    pub projector_offsets: Vec<usize>,
    pub uncertain: bool,
}

pub fn scan(data: &[u8]) -> Scan {
    let u16_at = |o| u16::from_le_bytes(data[o..o + 2].try_into().unwrap()) as usize;
    let u32_at = |o| u32::from_le_bytes(data[o..o + 4].try_into().unwrap()) as usize;
    let cgfs = u32_at(4);
    let tables = cgfs + u16_at(8 + 256 * cgfs) + u16_at(10 + 256 * cgfs);
    let mut off = 44 + 256 * tables;
    let end = off + u32_at(off - 4);
    assert!(end <= data.len(), "base oracle requires a bounded section");
    let mut result = Scan {
        geometry: 0,
        projector_offsets: Vec::new(),
        uncertain: false,
    };
    while off + 4 <= end {
        match u32_at(off) {
            1 => {
                if off + 168 > data.len() {
                    break;
                }
                let tail = u64::from_le_bytes(data[off + 160..off + 168].try_into().unwrap());
                off += if tail == 0 { 184 } else { 168 };
                while off + 4 <= end && u32_at(off) == 0 {
                    off += 4;
                }
                result.geometry += 1;
            }
            7 => off += 152,
            16 => {
                result.projector_offsets.push(off);
                off += 136;
            }
            0 => off += 4,
            _ => {
                result.uncertain = true;
                off += 4;
            }
        }
        if off > end {
            break;
        }
    }
    result
}
