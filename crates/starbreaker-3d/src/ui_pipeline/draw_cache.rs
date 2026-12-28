//! Per-export storage for the placed hull and rasterized vehicle and radar images.
//!
//! Each image key owns a once-cell. The map lock only protects cell lookup;
//! fills run synchronously and must not schedule work on the screen render pool.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use starbreaker_ui::pipeline::{HologramImage, RadarColours, RadarHeadingTape, RadarSpokeInput};

pub(super) struct PlacedHull {
    pub(super) positions: Vec<[f32; 3]>,
    pub(super) indices: Vec<u32>,
    pub(super) shield_index_start: Option<usize>,
}

type ImageCell = Arc<OnceLock<Option<HologramImage>>>;

#[derive(Default)]
pub(super) struct UiDrawCache {
    pub(super) hull: OnceLock<Option<PlacedHull>>,
    images: Mutex<HashMap<DrawKey, ImageCell>>,
}

impl UiDrawCache {
    pub(super) fn image(
        &self,
        key: DrawKey,
        draw: impl FnOnce() -> Option<HologramImage>,
    ) -> Option<HologramImage> {
        let cell = {
            let mut images = self.images.lock().expect("UI draw cache poisoned");
            Arc::clone(images.entry(key).or_default())
        };
        let image = cell.get_or_init(draw).as_ref()?;
        // The fetcher interface hands ownership of RGBA bytes to each compositor.
        Some(HologramImage {
            width: image.width,
            height: image.height,
            rgba: image.rgba.clone(),
        })
    }
}

#[derive(PartialEq, Eq, Hash)]
pub(super) enum DrawKey {
    Vehicle {
        size: (u32, u32),
        tint: [u32; 4],
    },
    Radar(RadarKey),
}

#[derive(PartialEq, Eq, Hash)]
pub(super) struct RadarKey {
    size: (u32, u32),
    heading_deg: u32,
    tint: [u32; 3],
    disc: Option<[u32; 4]>,
    sweep: Option<[u32; 4]>,
    disc_material: String,
    sweep_material: Option<String>,
    spoke_material: Option<String>,
    spokes: Vec<SpokeKey>,
    heading_tape: Option<HeadingTapeKey>,
}

impl RadarKey {
    pub(super) fn new(
        size: (u32, u32),
        heading_deg: f32,
        colours: RadarColours,
        disc_material: &str,
        sweep_material: Option<&str>,
        spoke_material: Option<&str>,
        spokes: &[RadarSpokeInput],
        heading_tape: Option<RadarHeadingTape<'_>>,
    ) -> Self {
        let RadarColours { tint, disc, sweep } = colours;
        Self {
            size,
            heading_deg: heading_deg.to_bits(),
            tint: tint.map(f32::to_bits),
            disc: disc.map(|rgba| rgba.map(f32::to_bits)),
            sweep: sweep.map(|rgba| rgba.map(f32::to_bits)),
            disc_material: disc_material.to_owned(),
            sweep_material: sweep_material.map(str::to_owned),
            spoke_material: spoke_material.map(str::to_owned),
            spokes: spokes.iter().copied().map(SpokeKey::from).collect(),
            heading_tape: heading_tape.map(HeadingTapeKey::from),
        }
    }
}

#[derive(PartialEq, Eq, Hash)]
struct SpokeKey {
    anchor: [u32; 2],
    length_frac: u32,
    width_frac: u32,
    rotation_deg: u32,
    colour: [u32; 3],
    alpha: u32,
}

impl From<RadarSpokeInput> for SpokeKey {
    fn from(spoke: RadarSpokeInput) -> Self {
        let RadarSpokeInput {
            anchor,
            length_frac,
            width_frac,
            rotation_deg,
            colour,
            alpha,
        } = spoke;
        Self {
            anchor: anchor.map(f32::to_bits),
            length_frac: length_frac.to_bits(),
            width_frac: width_frac.to_bits(),
            rotation_deg: rotation_deg.to_bits(),
            colour: colour.map(f32::to_bits),
            alpha: alpha.to_bits(),
        }
    }
}

#[derive(PartialEq, Eq, Hash)]
struct HeadingTapeKey {
    material_path: String,
    uv_start: [u32; 2],
    uv_size: [u32; 2],
    fill_alpha: u32,
    list_rotation_deg: u32,
    list_entries: Vec<i64>,
    cardinal_fill_alpha: Option<u32>,
}

impl From<RadarHeadingTape<'_>> for HeadingTapeKey {
    fn from(tape: RadarHeadingTape<'_>) -> Self {
        let RadarHeadingTape {
            material_path,
            uv_start,
            uv_size,
            fill_alpha,
            list_rotation_deg,
            list_entries,
            cardinal_fill_alpha,
        } = tape;
        Self {
            material_path: material_path.to_owned(),
            uv_start: uv_start.map(f32::to_bits),
            uv_size: uv_size.map(f32::to_bits),
            fill_alpha: fill_alpha.to_bits(),
            list_rotation_deg: list_rotation_deg.to_bits(),
            list_entries: list_entries.to_vec(),
            cardinal_fill_alpha: cardinal_fill_alpha.map(f32::to_bits),
        }
    }
}

#[cfg(test)]
mod tests;
