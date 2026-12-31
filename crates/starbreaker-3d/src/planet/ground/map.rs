//! An image of the ground as numbers: [`Map::read`] filters it as the game does.
//!
//! A [`Map`] has a level for each power of two, and a texel of a level is the average of its texels in the first
//! one. So a point of a coarse grid gets the average of its surroundings, not one texel picked from them.

/// What is outside the image.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Edge {
    /// The image again.
    Wrap,
    /// The texel at the edge.
    Clamp,
}

/// An image with `N` numbers per texel.
pub(super) struct Map<const N: usize> {
    levels: Vec<Level<N>>,
    /// Where the centre of the first texel is, in texels from the edge: 0.5 for a texture as graphics cards
    /// filter it, 0 for the height images, which the shader reads by hand.
    first_texel: f64,
    edge: Edge,
}

struct Level<const N: usize> {
    width: usize,
    /// Row by row.
    texels: Vec<[f32; N]>,
}

impl<const N: usize> Level<N> {
    fn height(&self) -> usize {
        self.texels.len() / self.width
    }

    /// The level with half the size.
    fn half(&self) -> Self {
        let width = self.width / 2;
        let texels = (0..self.texels.len() / 4).map(|index| {
            let corner = index / width * 2 * self.width + index % width * 2;
            let four = [corner, corner + 1, corner + self.width, corner + self.width + 1].map(|texel| self.texels[texel]);
            std::array::from_fn(|channel| four.iter().map(|texel| texel[channel]).sum::<f32>() / 4.0)
        }).collect();
        Self { width, texels }
    }
}

impl<const N: usize> Map<N> {
    /// An image that repeats, with the averages of its texels as its other levels.
    pub(super) fn repeating([width, height]: [u32; 2], texels: Vec<[f32; N]>, first_texel: f64) -> Result<Self, String> {
        let (width, height) = (width as usize, height as usize);
        if !width.is_power_of_two() || !height.is_power_of_two() {
            return Err(format!("the image is {width} x {height}, which are not powers of two"));
        }
        if texels.len() != width * height {
            return Err(format!("an image of {width} x {height} with {} texels", texels.len()));
        }
        let mut levels = vec![Level { width, texels }];
        while let Some(last) = levels.last().filter(|last| last.width > 1 && last.height() > 1) {
            levels.push(last.half());
        }
        Ok(Self { levels, first_texel, edge: Edge::Wrap })
    }

    /// A square table that has its own levels, each half as wide as the last.
    pub(super) fn table(levels: impl IntoIterator<Item = (usize, Vec<[f32; N]>)>) -> Self {
        let levels = levels.into_iter().map(|(width, texels)| Level { width, texels }).collect();
        Self { levels, first_texel: 0.5, edge: Edge::Clamp }
    }

    /// Texels from the top to the bottom.
    pub(super) fn rows(&self) -> usize {
        self.levels[0].height()
    }

    /// Texels from the left to the right.
    pub(super) fn columns(&self) -> usize {
        self.levels[0].width
    }

    /// A texel of the image, which repeats.
    pub(super) fn texel(&self, column: usize, row: usize) -> [f32; N] {
        let image = &self.levels[0];
        image.texels[row % image.height() * image.width + column % image.width]
    }

    /// The value at `uv` for points that are `spacing` texels apart.
    pub(super) fn read_average(&self, uv: [f64; 2], spacing: f64) -> [f64; N] {
        self.read(uv, spacing.log2())
    }

    /// The value at `uv`, 0 to 1 over the image. A `level` between two levels is a mix of them.
    pub(super) fn read(&self, uv: [f64; 2], level: f64) -> [f64; N] {
        let level = level.clamp(0.0, (self.levels.len() - 1) as f64);
        let fine = self.read_level(uv, level.floor());
        let part = level.fract();
        if part == 0.0 {
            return fine;
        }
        mix(fine, self.read_level(uv, level.floor() + 1.0), part)
    }

    fn read_level(&self, uv: [f64; 2], index: f64) -> [f64; N] {
        let first = &self.levels[0];
        let level = &self.levels[index as usize];
        let texels = index.exp2();
        // The centre of a coarse texel is the middle of the texels that it is the average of.
        let place = |at: f64, size: usize| (at * size as f64 - self.first_texel + 0.5) / texels - 0.5;
        let (x, y) = (place(uv[0], first.width), place(uv[1], first.height()));
        let inside = |texel: f64, size: usize| match self.edge {
            Edge::Wrap => texel.rem_euclid(size as f64) as usize,
            Edge::Clamp => texel.clamp(0.0, (size - 1) as f64) as usize,
        };
        let texel = |right: f64, down: f64| {
            let column = inside(x.floor() + right, level.width);
            let row = inside(y.floor() + down, level.height());
            level.texels[row * level.width + column].map(f64::from)
        };
        let across = x - x.floor();
        mix(
            mix(texel(0.0, 0.0), texel(1.0, 0.0), across),
            mix(texel(0.0, 1.0), texel(1.0, 1.0), across),
            y - y.floor(),
        )
    }
}

pub(super) fn mix<const N: usize>(from: [f64; N], to: [f64; N], part: f64) -> [f64; N] {
    std::array::from_fn(|channel| from[channel] + (to[channel] - from[channel]) * part)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn columns(size: u32, first_texel: f64) -> Map<1> {
        Map::repeating([size; 2], (0..size * size).map(|texel| [(texel % size) as f32]).collect(), first_texel).unwrap()
    }

    #[test]
    fn the_first_texel_is_where_the_image_says() {
        // A height image has texel 3 at 3 / 16, a texture has it half a texel further.
        assert_eq!(columns(16, 0.0).read([3.0 / 16.0, 0.4], 0.0), [3.0]);
        assert_eq!(columns(16, 0.5).read([3.5 / 16.0, 0.4], 0.0), [3.0]);
        assert_eq!(columns(16, 0.0).read([3.25 / 16.0, 0.4], 0.0), [3.25]);
    }

    #[test]
    fn an_image_repeats_and_a_table_does_not() {
        // Between the last column and the first one.
        assert_eq!(columns(16, 0.0).read([15.5 / 16.0, 0.0], 0.0), [7.5]);
        assert_eq!(columns(16, 0.0).read([-1.0 / 16.0, 0.0], 0.0), [15.0]);
        let table = Map::table([(2, vec![[1.0], [2.0], [3.0], [4.0]]), (1, vec![[10.0]])]);
        assert_eq!([[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [0.5, 0.5]].map(|uv| table.read(uv, 0.0)[0]), [1.0, 2.0, 3.0, 2.5]);
        assert_eq!(table.read([0.5, 0.5], 0.5), [6.25]);
    }

    /// A slope keeps its place in every level. With the average of 4 texels at the place of the first one it
    /// would move by 1.5 texels.
    #[test]
    fn a_coarse_level_is_an_average_that_does_not_move() {
        for first_texel in [0.0, 0.5] {
            let map = columns(64, first_texel);
            for level in [0.0, 1.0, 1.5, 2.0, 3.0] {
                let [value] = map.read([0.5, 0.3], level);
                assert!((value - (32.0 - first_texel)).abs() < 1e-6, "level {level}: {value}");
            }
        }
        // One high texel in 16 is lost to a grid that picks points, and not to the average.
        let map = Map::repeating([4, 4], (0..16).map(|texel| [if texel == 5 { 16.0 } else { 0.0 }]).collect(), 0.0).unwrap();
        assert_eq!((map.read([0.0, 0.0], 0.0), map.read_average([0.0, 0.0], 4.0), map.read_average([0.7, 0.2], 1e9)), ([0.0], [1.0], [1.0]));
    }

    #[test]
    fn an_image_of_a_bad_size_is_refused() {
        assert!(Map::repeating([3, 4], vec![[0.0]; 12], 0.0).is_err());
        assert!(Map::repeating([4, 4], vec![[0.0]; 12], 0.0).is_err());
    }
}
