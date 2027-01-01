//! The images of the ground of an area of a tech v5 body, for its package: [`AreaCells::of`].
//!
//! The package has the images that the small cells of the area have, and no others, in the same form as those of a tech v4 body
//! ([`texture_atlas`](super::super::texture_atlas)): one image with the colours and one with the bumps. A third image says what each cell has
//! ([`Region`]): red is the image, green the direction from which the game looks at the cell, and blue is about the four cells at the corner of the cell
//! that the numbers grow to. All other numbers of the rule are for the material (`starbreaker_nodes::GroundCells`).

use glam::DVec2;
use image::ExtendedColorType;
use rayon::prelude::*;
use serde_json::{Value as Json, json};
use starbreaker_nodes::{self as nodes, CubeFace, GROUND_COLOR_BARE, GROUND_COLOR_ROCK, GROUND_COLOR_STONE, NO_TEXTURE, TextureAtlas};
use starbreaker_p4k::MappedP4k;

use super::super::Area;
use super::super::texture_atlas::{bump_path, bump_texels, color_texels, draw, png, read_levels};
use super::super::textures::{GROUND_SCALE, texture_repeats};
use super::GroundV5;
use super::cells::{Cell, Image, ImageClass, View, cell_number};
use super::color::SNOW;
use super::relief::{Page, mirrored};
use super::rock::SIDE_SCALE;
use crate::Error;
use crate::decomposed::normalize_source_path;
use crate::pipeline::blend_assembly::METERS_PER_UNIT;
use crate::pipeline::palette::srgb_to_linear;
use crate::planet::planet_error;

/// The largest number in an image of 8 bits that is not [`NO_TEXTURE`].
const MOST_IMAGES: usize = NO_TEXTURE as usize;
/// How far outside the area the middle of a cell can be that a point in the area mixes, in cells: one along both axes.
const MARGIN: f64 = std::f64::consts::SQRT_2;
/// The smoothest texel that the shader takes, `251 / 255`.
const SMOOTHEST: f64 = 251.0 / 255.0;

/// The images of the ground of an area as files.
pub(in crate::planet) struct AreaCells {
    pub atlas: TextureAtlas,
    /// The PNG files of the colours, of the bumps and of the cells.
    pub image: Vec<u8>,
    pub bumps: Vec<u8>,
    pub cells: Vec<u8>,
    size: [u32; 2],
    faces: Vec<CubeFace>,
    /// The files of the game with the colour and with the bumps, and what the material does with them, in the order of the image.
    sources: Vec<([String; 2], ImageClass)>,
    /// In metres.
    radius: f64,
    cell: f64,
    hue: f64,
    saturation: f64,
}

/// The cells of an area on one side of the cube. The numbers of the first one are in the direction in which the game counts them.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Region {
    side: usize,
    first: [i64; 2],
    size: [usize; 2],
}

impl AreaCells {
    pub(in crate::planet) fn of(p4k: &MappedP4k, ground: &GroundV5, area: &Area) -> Result<Self, Error> {
        let images = ground.settings.images();
        let (radius, cell) = (ground.mapping.radius, ground.small_cell());
        let bad = |what: &str| planet_error("the ground of a tech v5 body", what);
        if images.len() > MOST_IMAGES {
            return Err(bad(&format!("it has {} images, and at most {MOST_IMAGES} fit", images.len())));
        }

        let regions = regions(area, radius, cell);
        let cells: Vec<Vec<Option<Cell>>> = regions.iter().map(|region| region.cells(ground, area)).collect();
        let mut used = vec![false; images.len()];
        for cell in cells.iter().flatten().flatten() {
            used[cell.image] = true;
            used[cell.under_rock] |= cell.is_rock;
        }
        let (order, numbers) = in_order(&images, &used);
        let size = [regions.iter().map(|region| region.size[0]).max().unwrap_or(0), regions.iter().map(|region| region.size[1]).sum()];
        let mut texels = vec![[NO_TEXTURE, View::Above as u8, NO_TEXTURE]; size[0] * size[1]];
        let mut faces = Vec::new();
        let mut row = 0;
        for (region, cells) in regions.iter().zip(&cells) {
            for (line, cells) in region.texels(cells, &numbers).chunks_exact(region.size[0]).enumerate() {
                texels[(row + line) * size[0]..][..region.size[0]].copy_from_slice(cells);
            }
            faces.push(CubeFace {
                axis: region.side / 2, negative: region.side % 2 == 1, mirrored: mirrored(region.side), first: region.first, size: region.size.map(|size| size as u32), row: row as u32,
            });
            row += region.size[1];
        }

        let sources = order.iter().map(|image| Ok([images[*image].path.to_owned(), bump_path(p4k, images[*image].path)?])).collect::<Result<Vec<_>, Error>>()?;
        let read = |(image, [color, bumps]): (&usize, &[String; 2])| {
            let (mut colors, mut bumps) = (read_levels(p4k, color, color_texels)?, read_levels(p4k, bumps, bump_texels)?);
            colors.iter_mut().zip(&mut bumps).for_each(|(colors, bumps)| finish(&images[*image], colors, bumps));
            Ok((colors, bumps))
        };
        let (colors, bumps): (Vec<_>, Vec<_>) = order.par_iter().zip(&sources).map(read).collect::<Result<Vec<_>, Error>>()?.into_iter().unzip();
        let (atlas, image) = draw(&colors);
        let (atlas_of_bumps, bumps) = draw(&bumps);
        if atlas != atlas_of_bumps {
            return Err(bad(&format!("the levels of the images are {atlas:?}, and those of their bumps {atlas_of_bumps:?}")));
        }
        let size = size.map(|size| size as u32);
        let write = |texels: &[u8], size, what| png(texels, size, ExtendedColorType::Rgb8).ok_or_else(|| bad(&format!("the {what} could not be written as PNG")));
        let colors = &ground.settings.colors;
        Ok(Self {
            atlas,
            image: write(&image, atlas.dimensions(), "images")?,
            bumps: write(&bumps, atlas.dimensions(), "bumps")?,
            cells: write(texels.as_flattened(), size, "cells")?,
            size,
            faces,
            sources: sources.into_iter().zip(&order).map(|(files, image)| (files.map(|file| normalize_source_path(p4k, &file)), images[*image].class)).collect(),
            radius,
            cell,
            hue: colors.image_hue.into(),
            saturation: colors.image_saturation.into(),
        })
    }

    /// The number of the first image of a class or of a later one.
    fn first(&self, class: ImageClass) -> u32 {
        self.sources.partition_point(|(_, other)| *other < class) as u32
    }

    /// For the material. `images` are the paths of the colours, the bumps and the cells. `origin` is that of the scene from the centre of the body, in its axes and in units of the scene.
    pub(in crate::planet) fn nodes<'a>(&'a self, [image, bumps, cells]: [&'a str; 3], origin: [f64; 3]) -> nodes::GroundCells<'a> {
        nodes::GroundCells {
            image, bumps, atlas: self.atlas, cells, size: self.size, faces: &self.faces, cells_per_radius: self.radius / self.cell,
            turned: self.first(ImageClass::Loose), rock: self.first(ImageClass::Rock), snow: self.first(ImageClass::Snow),
            origin, radius: self.radius / METERS_PER_UNIT, repeats: texture_repeats(self.radius), side_repeats: side_repeats() * METERS_PER_UNIT,
            hue: self.hue, saturation: self.saturation, snow_color: SNOW,
        }
    }

    /// The record `area.textures`.
    pub(in crate::planet) fn record(&self, [image, bumps, cells]: &[String; 3]) -> Json {
        let TextureAtlas { size, levels, textures } = self.atlas;
        let types: Vec<Json> = self.sources.iter().zip(0..textures)
            .map(|(([source, bumps], class), texture)| json!({
                "source": source, "bumps": bumps, "places": (0..levels).map(|level| self.atlas.place(texture, level).0).collect::<Vec<_>>(),
                "class": match class { ImageClass::Sand => "sand", ImageClass::Loose => "loose", ImageClass::Rock => "rock", ImageClass::Snow => "snow" },
            }))
            .collect();
        let faces: Vec<Json> = self.faces.iter()
            .map(|face| json!({ "axis": (["x", "y", "z"][face.axis]), "negative": face.negative, "mirrored": face.mirrored, "first": face.first, "size": face.size, "row": face.row }))
            .collect();
        json!({
            "image": image,
            "bumps": bumps,
            "size": size,
            "levels": levels,
            "types": types,
            "cells": { "image": cells, "size": self.size, "width": self.cell, "faces": faces, "none": NO_TEXTURE },
            "repeats": texture_repeats(self.radius),
            "side_repeat": 1.0 / side_repeats(),
            "hue_shift": self.hue,
            "saturation_shift": self.saturation,
            "fade": nodes::CELL_FADE,
            "layers": { "under": GROUND_COLOR_BARE, "stone": GROUND_COLOR_STONE, "rock": GROUND_COLOR_ROCK },
        })
    }
}

/// How often an image repeats on a metre of height, seen from the side.
fn side_repeats() -> f64 {
    SIDE_SCALE * GROUND_SCALE
}

/// The used images by their class, and the place of each image in that order or [`NO_TEXTURE`].
fn in_order(images: &[Image], used: &[bool]) -> (Vec<usize>, Vec<u8>) {
    let mut order: Vec<usize> = (0..images.len()).filter(|image| used[*image]).collect();
    order.sort_by_key(|image| images[*image].class);
    let mut numbers = vec![NO_TEXTURE; images.len()];
    for (number, image) in order.iter().enumerate() {
        numbers[*image] = number as u8;
    }
    (order, numbers)
}

/// Writes the rule of the class into the texels. The blue of the colours is the part of rock, which is all of it for rock that shows, and no part of an image of snow
/// is in the colour. The blue of the bumps is the smoothness, which the shader works out from the roughness of the material and that of the texel.
fn finish(image: &Image, colors: &mut [u8], bumps: &mut [u8]) {
    for ([red, green, blue], [_, _, gloss]) in colors.as_chunks_mut::<3>().0.iter_mut().zip(bumps.as_chunks_mut::<3>().0) {
        match image.class {
            ImageClass::Rock => *blue = u8::MAX,
            ImageClass::Snow => (*red, *green, *blue) = (0, 0, 0),
            ImageClass::Sand | ImageClass::Loose => {}
        }
        *gloss = smoothness(image.roughness, srgb_to_linear(f32::from(*blue) / 255.0).into(), f64::from(*gloss) / 255.0);
    }
}

fn smoothness([bare, full]: [f64; 2], rock: f64, gloss: f64) -> u8 {
    let roughness = bare + (full - bare) * rock + (1.0 - gloss.min(SMOOTHEST)).powi(2);
    // Many texels are rougher than 1, and the game has no smoothness under 0.
    ((1.0 - roughness.sqrt()).max(0.0) * 255.0).round() as u8
}

/// The cells that the points of `area` mix, on each side of the cube that it touches, with one more around them.
fn regions(area: &Area, radius: f64, cell: f64) -> Vec<Region> {
    let nothing = || [None::<[DVec2; 2]>; 6];
    let more = |all: Option<[DVec2; 2]>, other: Option<[DVec2; 2]>| match (all, other) {
        (Some([low, high]), Some([other_low, other_high])) => Some([low.min(other_low), high.max(other_high)]),
        (all, other) => all.or(other),
    };
    let ranges = (0..area.side()).into_par_iter()
        .fold(nothing, |mut ranges, row| {
            for column in 0..area.side() {
                let page = Page::of(area.direction(column, row).into(), radius);
                let place = page.small_cells(cell);
                ranges[page.side()] = more(ranges[page.side()], Some([place; 2]));
            }
            ranges
        })
        .reduce(nothing, |all, other| std::array::from_fn(|side| more(all[side], other[side])));
    // The edge of the cube can lie between two points, and a point mixes cells that begin half a cell before it.
    let beside = DVec2::splat(area.step() / cell + 1.0);
    let most = DVec2::splat(radius / cell);
    ranges.into_iter().enumerate()
        .filter_map(|(side, range)| {
            let [low, high] = range?;
            let (low, high) = ((low - beside).max(-most).floor() - 1.0, (high + beside).min(most - 1.0).floor() + 1.0);
            let size = high - low + 1.0;
            Some(Region { side, first: [low.x as i64, low.y as i64], size: [size.x as usize, size.y as usize] })
        })
        .collect()
}

impl Region {
    /// The ground on each cell, row by row. Those outside the area have none.
    fn cells(&self, ground: &GroundV5, area: &Area) -> Vec<Option<Cell>> {
        let (radius, size) = (ground.mapping.radius, ground.small_cell());
        // Over the edge of the cube the game goes on with the last cell of the side.
        let most = (radius / size) as i64;
        let inside = |cell: i64| cell.clamp(-most, most - 1) as f64;
        (0..self.size[0] * self.size[1]).into_par_iter()
            .map(|index| {
                let cell = DVec2::new(inside(self.first[0] + (index % self.size[0]) as i64), inside(self.first[1] + (index / self.size[0]) as i64));
                let up = Page::in_small_cell(self.side, cell, size).up(radius);
                area.contains(up, MARGIN * size).then(|| ground.ground_on_cell(up, cell_number(cell), 0.0))
            })
            .collect()
    }

    /// The texels of the cells, row by row: the number of the image, the view, and the image that a point takes where the layer of bare rock shows and none of the cells
    /// around it has rock. The four cells around a point are this one, the next one, and those of the next row. [`NO_TEXTURE`]: one of them has rock.
    fn texels(&self, cells: &[Option<Cell>], numbers: &[u8]) -> Vec<[u8; 3]> {
        let [width, height] = self.size;
        cells.iter().enumerate()
            .map(|(index, cell)| {
                let Some(cell) = cell else { return [NO_TEXTURE, View::Above as u8, NO_TEXTURE] };
                let (column, row) = (index % width, index / width);
                let is_rock = |right: usize, down: usize| cells[(row + down).min(height - 1) * width + (column + right).min(width - 1)].is_some_and(|cell| cell.is_rock);
                let any = [(0, 0), (1, 0), (0, 1), (1, 1)].into_iter().any(|(right, down)| is_rock(right, down));
                [numbers[cell.image], cell.view as u8, if any { NO_TEXTURE } else { numbers[cell.under_rock] }]
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use glam::DVec3;

    use super::*;

    const RADIUS: f64 = 1e6;

    /// The areas lie on one side of the cube, over the edge of two, and on a corner.
    #[test]
    fn a_region_has_the_cells_around_each_point_of_the_area() {
        let cell = super::super::cells::small_cell(RADIUS);
        for (centre, sides) in [([0.9, 0.23, -0.31], 1), ([-0.9, 0.2, 0.9], 2), ([0.7, -0.7, -0.7], 3)] {
            let area = Area::around(RADIUS, centre.into(), 100.0, 7.0).unwrap();
            let regions = regions(&area, RADIUS, cell);
            assert_eq!(regions.len(), sides, "{centre:?}");
            assert!(regions.iter().all(|region| region.size[0] < 200 && region.size[1] < 200), "{regions:?}");
            // Between the points too.
            let axes = area.axes();
            for (east, north) in (0..=50).flat_map(|north| (0..=50).map(move |east| (east, north))) {
                let up = DVec3::from(area.centre()) * RADIUS + axes * DVec3::new(f64::from(east) * 1.98 - 49.5, f64::from(north) * 1.98 - 49.5, 0.0);
                let page = Page::of(up.normalize(), RADIUS);
                let region = regions.iter().find(|region| region.side == page.side()).unwrap_or_else(|| panic!("{centre:?}: no side {}", page.side()));
                let place = page.small_cells(cell);
                for axis in 0..2 {
                    let corner = (place[axis] - 0.5).floor() as i64 - region.first[axis];
                    assert!((0..region.size[axis] as i64 - 1).contains(&corner), "{centre:?}: {corner} of {region:?}");
                }
            }
        }
    }

    fn cell(image: usize, is_rock: bool) -> Option<Cell> {
        Some(Cell { image, view: View::AlongV, is_rock, under_rock: 1 })
    }

    #[test]
    fn a_cell_says_which_image_bare_rock_has_around_it() {
        let region = Region { side: 0, first: [0; 2], size: [3, 2] };
        let cells = [cell(0, false), cell(0, false), cell(2, true), cell(0, false), None, cell(0, false)];
        let texels = region.texels(&cells, &[5, 6, 7]);
        // The second cell has rock beside it. The cell outside the area has nothing.
        assert_eq!(texels, [[5, 1, 6], [5, 1, NO_TEXTURE], [7, 1, NO_TEXTURE], [5, 1, 6], [NO_TEXTURE, 0, NO_TEXTURE], [5, 1, 6]]);
    }

    fn image(class: ImageClass) -> Image<'static> {
        Image { path: "", class, roughness: [0.8, 0.825] }
    }

    #[test]
    fn the_images_of_an_area_are_in_the_order_of_their_classes() {
        let images = [ImageClass::Loose, ImageClass::Rock, ImageClass::Sand, ImageClass::Loose, ImageClass::Snow].map(image);
        assert_eq!(in_order(&images, &[true, true, true, false, true]), (vec![2, 0, 1, 4], vec![1, 2, 0, NO_TEXTURE, 3]));
    }

    /// `1 - sqrt(material + (1 - gloss)^2)`, with the numbers of the rule of WOR-4949.
    #[test]
    fn a_texel_has_the_smoothness_of_its_material() {
        let of = |rock, gloss| f64::from(smoothness([0.8, 0.825], rock, gloss)) / 255.0;
        for (found, wanted) in [(of(0.0, 1.0), 0.105_44), (of(1.0, 0.9), 0.086_20), (of(0.5, 0.8), 0.076_90), (of(0.0, 0.3), 0.0)] {
            assert!((found - wanted).abs() < 0.0021, "{found} is not {wanted}");
        }
        let finished = |class| {
            let (mut colors, mut bumps) = ([10, 20, 30], [1, 2, 255]);
            finish(&image(class), &mut colors, &mut bumps);
            (colors, [bumps[0], bumps[1]], bumps[2])
        };
        assert_eq!([ImageClass::Sand, ImageClass::Loose, ImageClass::Rock, ImageClass::Snow].map(|class| finished(class).0), [[10, 20, 30], [10, 20, 30], [10, 20, 255], [0; 3]]);
        assert!(finished(ImageClass::Rock).2 < finished(ImageClass::Loose).2);
        assert_eq!(finished(ImageClass::Snow).1, [1, 2]);
    }
}
