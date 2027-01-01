//! The texture reads of a shader as plain 2-D reads of the exported images.
//!
//! Each test makes a small scalar graph by hand, runs `plain_reads`, and
//! computes the graph before and after. Before the pass a read is a read of
//! the shader's texture; after it, a read of the exported image. [`Images`]
//! models both: it knows each image, and how the engine reads the shader's
//! texture from it (the channel layout, the sampler, the slices of a volume).

use std::collections::BTreeMap;

use starbreaker_shadergraph::graph::{Graph, Inputs, Kind, NodeId, Op, ScalarOp, TexMode, TexRead};
use starbreaker_shadergraph::reads::{Channel, PictureGrid, TextureInput, VIEW_DITHER, plain_reads};
use starbreaker_shadergraph::{Encoding, Error, InputClass};

const IMAGE: [Channel; 4] = [Channel::Color(0), Channel::Color(1), Channel::Color(2), Channel::Alpha];
const CLAMP: &str = "clamp";

fn texture(name: &str) -> TextureInput {
    TextureInput {
        unorm: false,
        name: name.to_owned(),
        class: InputClass::Texture,
        encoding: Encoding::Linear,
        channels: IMAGE,
        margin: [0.0, 0.0],
        volume: None,
        cube: None,
        grid: None,
        points: None,
        layer: None,
    }
}

fn read(image: &str, sampler: &str, coords: u8) -> TexRead {
    TexRead { image: image.into(), sampler: sampler.into(), mode: TexMode::Auto, coords }
}

/// One pixel of an image: any numbers that differ between pixels, channels and images.
fn pixel(name: &str, x: i64, y: i64) -> [f32; 4] {
    let k = name.len() as f32;
    std::array::from_fn(|c| (x as f32 * 0.37 + y as f32 * 1.13 + k + c as f32 * 0.71).sin() * 0.5 + 0.5)
}

/// A filtered read of an image of `size` pixels that does not repeat: the
/// mix of the four pixels around the point, with each pixel at its centre.
fn bilinear(name: &str, size: [i64; 2], u: f32, v: f32) -> [f32; 4] {
    let (x, y) = (u * size[0] as f32 - 0.5, v * size[1] as f32 - 0.5);
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let at = |dx: i64, dy: i64| pixel(name, (x0 as i64 + dx).clamp(0, size[0] - 1), (y0 as i64 + dy).clamp(0, size[1] - 1));
    let (a, b, c, d) = (at(0, 0), at(1, 0), at(0, 1), at(1, 1));
    std::array::from_fn(|i| (a[i] * (1.0 - fx) + b[i] * fx) * (1.0 - fy) + (c[i] * (1.0 - fx) + d[i] * fx) * fy)
}

/// The images of the tests, and how the engine reads a texture from each.
struct Images<'a> {
    leaves: &'a [(&'a str, f32)],
    textures: &'a BTreeMap<String, TextureInput>,
    /// Width and height of each image that is not an atlas.
    size: [i64; 2],
    /// 2-D reads that arrived: image and coordinates.
    seen: Vec<(String, [f32; 2])>,
}

impl Images<'_> {
    /// The exported image at a point. An atlas is `width * depth` pixels wide.
    fn image(&self, name: &str, u: f32, v: f32) -> [f32; 4] {
        let size = match (self.textures[name].volume, self.textures[name].cube) {
            (Some([w, h, d]), _) => [(w * d) as i64, h as i64],
            (None, Some(face)) => [face as i64, face as i64 * 6],
            (None, None) => match self.textures[name].grid {
                Some(PictureGrid { picture: [w, h], columns, rows }) => [(w * columns) as i64, (h * rows) as i64],
                None => self.size,
            },
        };
        bilinear(name, size, u, v)
    }

    /// What the engine's 3-D read gives: the atlas holds slice `z` of the
    /// volume at the pixels `z * width ..`, and the read mixes two slices.
    fn volume(&self, name: &str, [w, h, d]: [u32; 3], uvw: [f32; 3]) -> [f32; 4] {
        let z = uvw[2] * d as f32 - 0.5;
        let (z0, f) = (z.floor(), z - z.floor());
        let slice = |z: f32| {
            let z = (z as i64).clamp(0, d as i64 - 1);
            // One slice alone is an image of `w` by `h` pixels that does not repeat.
            let (x, y) = (uvw[0] * w as f32 - 0.5, uvw[1] * h as f32 - 0.5);
            let (x0, y0) = (x.floor(), y.floor());
            let (fx, fy) = (x - x0, y - y0);
            let at = |dx: i64, dy: i64| {
                let x = (x0 as i64 + dx).clamp(0, w as i64 - 1);
                pixel(name, z * w as i64 + x, (y0 as i64 + dy).clamp(0, h as i64 - 1))
            };
            let (a, b, c, e) = (at(0, 0), at(1, 0), at(0, 1), at(1, 1));
            std::array::from_fn::<f32, 4, _>(|i| (a[i] * (1.0 - fx) + b[i] * fx) * (1.0 - fy) + (c[i] * (1.0 - fx) + e[i] * fx) * fy)
        };
        let (low, high) = (slice(z0), slice(z0 + 1.0));
        std::array::from_fn(|i| low[i] * (1.0 - f) + high[i] * f)
    }
}

/// Before the pass: the read of the shader's texture, as the engine does it.
struct Shader<'a>(Images<'a>);
/// After the pass: the read of the exported image, as Blender does it.
struct Exported<'a>(Images<'a>);

fn leaf_value(leaves: &[(&str, f32)], name: &str) -> u32 {
    leaves.iter().find(|(n, _)| *n == name).unwrap_or_else(|| panic!("no value for {name}")).1.to_bits()
}

impl Inputs for Shader<'_> {
    fn leaf(&mut self, _: Kind, name: &str) -> u32 {
        leaf_value(self.0.leaves, name)
    }

    fn texture(&mut self, read: &TexRead, coords: &[f32], _: Option<f32>) -> [f32; 4] {
        let t = &self.0.textures[&read.image];
        let texel = match t.volume {
            Some(size) => self.0.volume(&read.image, size, [coords[0], coords[1], coords[2]]),
            // A sampler that repeats reads the image again after each whole number.
            None if read.sampler == CLAMP => self.0.image(&read.image, coords[0], coords[1]),
            None => {
                let wrap = |x: f32| x - x.floor();
                // The tests read a repeating image away from its edges.
                self.0.image(&read.image, wrap(coords[0]), wrap(coords[1]))
            }
        };
        t.channels.map(|channel| match channel {
            Channel::Color(c) => texel[c as usize],
            Channel::Alpha => texel[3],
            Channel::Constant(v) => v,
            // The engine's texture holds the colour times the alpha.
            Channel::Premultiplied(c) => texel[c as usize] * texel[3],
        })
    }
}

impl Inputs for Exported<'_> {
    fn leaf(&mut self, _: Kind, name: &str) -> u32 {
        leaf_value(self.0.leaves, name)
    }

    fn texture(&mut self, read: &TexRead, coords: &[f32], _: Option<f32>) -> [f32; 4] {
        assert_eq!(read.coords, 2, "after the pass each read is 2-D");
        self.0.seen.push((read.image.clone(), [coords[0], coords[1]]));
        // The image node repeats. A read that must not repeat stays inside 0 to 1.
        let wrap = |x: f32| if (0.0..=1.0).contains(&x) { x } else { x - x.floor() };
        self.0.image(&read.image, wrap(coords[0]), wrap(coords[1]))
    }
}

struct Case {
    g: Graph,
    roots: Vec<NodeId>,
    textures: BTreeMap<String, TextureInput>,
}

impl Case {
    fn plain(&self) -> Result<(Graph, Vec<NodeId>), Error> {
        plain_reads(&self.g, &self.roots, &self.textures, &[CLAMP.to_owned()], &[])
    }

    /// The roots before and after the pass, and the 2-D reads after it.
    fn both(&self, leaves: &[(&str, f32)]) -> (Vec<f32>, Vec<f32>, Vec<(String, [f32; 2])>) {
        let images = || Images { leaves, textures: &self.textures, size: [8, 4], seen: Vec::new() };
        let floats = |bits: Vec<u32>| bits.into_iter().map(f32::from_bits).collect();
        let before = floats(self.g.evaluate(&self.roots, &mut Shader(images())));
        let (g, roots) = self.plain().unwrap();
        let mut exported = Exported(images());
        let after = floats(g.evaluate(&roots, &mut exported));
        (before, after, exported.0.seen)
    }
}

fn assert_near(before: &[f32], after: &[f32]) {
    assert_eq!(before.len(), after.len());
    for (b, a) in before.iter().zip(after) {
        assert!((b - a).abs() < 1e-5, "before {before:?}, after {after:?}");
    }
}

#[test]
fn the_channels_of_a_read_follow_the_layout_of_the_image() {
    let mut g = Graph::new();
    let (u, v) = (g.leaf(Kind::F, "u"), g.leaf(Kind::F, "v"));
    let normal = g.tex(read("Normal", "wrap", 2), &[u, v], None);
    let gloss = g.tex(read("GlossMap", "wrap", 2), &[u, v], None);
    let roots = vec![g.tex_channel(normal, 0), g.tex_channel(normal, 1), g.tex_channel(gloss, 0), g.tex_channel(gloss, 1)];
    let mut textures = BTreeMap::from([("Normal".to_owned(), texture("Normal"))]);
    // The shader's one channel is the alpha of the image. The image has no other channel of it.
    let attached = [Channel::Alpha, Channel::Constant(0.25), Channel::Constant(0.0), Channel::Constant(0.0)];
    textures.insert("GlossMap".to_owned(), TextureInput { channels: attached, ..texture("GlossMap") });
    let case = Case { g, roots, textures };
    let (before, after, _) = case.both(&[("u", 0.3), ("v", 0.6)]);
    assert_near(&before, &after);
    assert_eq!(after[3], 0.25);

    // In the new graph, channel 3 of a read is the alpha of the image.
    let (g, roots) = case.plain().unwrap();
    assert_eq!(g.node(roots[2]).op, Op::TexChannel(3));
    assert_eq!(g.const_bits(roots[3]), Some(0.25f32.to_bits()));
}

#[test]
fn a_premultiplied_channel_is_the_colour_of_the_image_times_its_alpha() {
    let mut g = Graph::new();
    let (u, v) = (g.leaf(Kind::F, "u"), g.leaf(Kind::F, "v"));
    let ui = g.tex(read("Ui", "wrap", 2), &[u, v], None);
    let roots = (0..4).map(|c| g.tex_channel(ui, c)).collect();
    let premultiplied = [Channel::Premultiplied(0), Channel::Premultiplied(1), Channel::Premultiplied(2), Channel::Alpha];
    let textures = BTreeMap::from([("Ui".to_owned(), TextureInput { channels: premultiplied, ..texture("Ui") })]);
    let case = Case { g, roots, textures };
    // At the centre of a pixel, where a filter gives the pixel alone.
    let (before, after, _) = case.both(&[("u", 2.5 / 8.0), ("v", 1.5 / 4.0)]);
    assert_near(&before, &after);
    let texel = pixel("Ui", 2, 1);
    assert!((after[0] - texel[0] * texel[3]).abs() < 1e-5 && texel[3] < 0.99, "{after:?} {texel:?}");
}

#[test]
fn a_read_with_a_clamp_sampler_stays_inside_the_image() {
    let mut g = Graph::new();
    let (u, v) = (g.leaf(Kind::F, "u"), g.leaf(Kind::F, "v"));
    let clamped = g.tex(read("Lut", CLAMP, 2), &[u, v], None);
    let repeated = g.tex(read("Lut", "wrap", 2), &[u, v], None);
    let roots = vec![g.tex_channel(clamped, 0), g.tex_channel(repeated, 0)];
    // Half a pixel of an image of 8 by 4 pixels.
    let lut = TextureInput { class: InputClass::EngineTexture, margin: [0.0625, 0.125], ..texture("Lut") };
    let case = Case { g, roots, textures: BTreeMap::from([("Lut".to_owned(), lut)]) };
    for leaves in [[("u", 1.5), ("v", 0.4)], [("u", -0.25), ("v", 1.75)], [("u", 0.3), ("v", 0.6)]] {
        let (before, after, seen) = case.both(&leaves);
        assert_near(&before, &after);
        // The clamp is for the read with the clamp sampler only.
        let (u, v) = (leaves[0].1, leaves[1].1);
        assert!(seen.contains(&("Lut".to_owned(), [u.clamp(0.0625, 0.9375), v.clamp(0.125, 0.875)])), "{seen:?}");
        assert!(seen.contains(&("Lut".to_owned(), [u, v])), "{seen:?}");
    }
}

#[test]
fn a_volume_texture_is_two_reads_of_its_atlas_and_a_mix() {
    let mut g = Graph::new();
    let (u, v, w) = (g.leaf(Kind::F, "u"), g.leaf(Kind::F, "v"), g.leaf(Kind::F, "w"));
    let hue = g.tex(read("Hue", CLAMP, 3), &[u, v, w], None);
    let roots = (0..4).map(|c| g.tex_channel(hue, c)).collect();
    let hue = TextureInput { class: InputClass::EngineTexture, volume: Some([8, 4, 4]), ..texture("Hue") };
    let case = Case { g, roots, textures: BTreeMap::from([("Hue".to_owned(), hue)]) };
    // Inside, between two slices, in the first and the last half slice, and outside on each side.
    let points = [
        [0.3, 0.6, 0.45],
        [0.5, 0.5, 0.5],
        [0.9, 0.1, 0.05],
        [0.1, 0.9, 0.97],
        [1.5, 0.4, 0.3],
        [-0.2, 1.3, 0.7],
        [0.99, 0.01, 1.4],
        [0.01, 0.99, -0.3],
        [0.0, 0.0, 0.0],
        [1.0, 1.0, 1.0],
    ];
    for [u, v, w] in points {
        let (before, after, seen) = case.both(&[("u", u), ("v", v), ("w", w)]);
        assert_near(&before, &after);
        assert_eq!(seen.len(), 2, "two reads of the atlas");
    }
}

/// A read of picture `k` of an array: one read at its place in the grid, by the
/// row and then the column, that no filter mixes with the next picture.
#[test]
fn an_array_of_pictures_is_one_read_in_the_place_of_the_picture() {
    let grid = PictureGrid { picture: [4, 8], columns: 3, rows: 2 };
    let mut g = Graph::new();
    let point = ["u", "v", "k"].map(|name| g.leaf(Kind::F, name));
    let tree = g.tex(read("Tree", "wrap", 3), &point, None);
    let roots = vec![g.tex_channel(tree, 0)];
    let case = Case { g, roots, textures: BTreeMap::from([("Tree".to_owned(), TextureInput { grid: Some(grid), ..texture("Tree") })]) };
    for (k, column, row) in [(0.0, 0.0, 0.0), (2.0, 2.0, 0.0), (3.0, 0.0, 1.0), (5.0, 2.0, 1.0), (4.4, 1.0, 1.0), (9.0, 2.0, 1.0)] {
        for (u, v) in [(0.5, 0.25), (0.0, 1.0), (1.0, 0.0)] {
            let mut exported = Exported(Images { leaves: &[("u", u), ("v", v), ("k", k)], textures: &case.textures, size: [1, 1], seen: Vec::new() });
            let (plain, roots) = plain_reads(&case.g, &case.roots, &case.textures, &[], &[]).unwrap();
            plain.evaluate(&roots, &mut exported);
            let (inside_u, inside_v) = (f32::clamp(u, 0.125, 0.875), f32::clamp(v, 0.0625, 0.9375));
            let [(_, seen)] = &exported.0.seen[..] else { panic!("{:?}", exported.0.seen) };
            assert_near(seen, &[(column + inside_u) / 3.0, (row + inside_v) / 2.0]);
        }
    }
}

/// The direction of the point (`s`, `t`), each from -1 to 1 (right, down),
/// of each face of a cube map: the table of the Direct3D documentation.
fn face_direction(face: usize, s: f32, t: f32) -> [f32; 3] {
    [[1.0, -t, -s], [-1.0, -t, s], [s, 1.0, t], [s, -1.0, -t], [s, -t, 1.0], [-s, -t, -1.0]][face]
}

#[test]
fn a_cube_map_is_one_read_of_the_face_that_the_direction_points_at() {
    const FACE: i64 = 8;
    let mut g = Graph::new();
    let d = ["x", "y", "z"].map(|name| g.leaf(Kind::F, name));
    let room = g.tex(read("Room", "wrap", 3), &d, None);
    let roots = (0..4).map(|c| g.tex_channel(room, c)).collect();
    let textures = BTreeMap::from([("Room".to_owned(), TextureInput { cube: Some(FACE as u32), ..texture("Room") })]);
    let case = Case { g, roots, textures };
    let (g, roots) = case.plain().unwrap();
    let mut out = Vec::new();
    // Pixel centres, points between them, and the edge of the face, where the
    // read stays in the face. The length of the direction has no effect.
    for face in 0..6 {
        for (u, v, length) in [(0.0625, 0.0625, 1.0), (0.9375, 0.3125, 0.2), (0.4, 0.7, 7.0), (0.55, 0.12, 3.0), (0.999, 0.5, 1.0), (0.3, 0.001, 1.0)] {
            let [x, y, z] = face_direction(face, 2.0 * u - 1.0, 2.0 * v - 1.0).map(|c| c * length);
            let leaves = [("x", x), ("y", y), ("z", z)];
            let mut exported = Exported(Images { leaves: &leaves, textures: &case.textures, size: [0, 0], seen: Vec::new() });
            let after: Vec<f32> = g.evaluate(&roots, &mut exported).into_iter().map(f32::from_bits).collect();
            // The face alone: its pixels are the rows `face * FACE ..` of the image.
            let (px, py) = ((u * FACE as f32 - 0.5).clamp(0.0, 7.0), (v * FACE as f32 - 0.5).clamp(0.0, 7.0));
            let (x0, y0) = ((px as i64).min(FACE - 2), (py as i64).min(FACE - 2));
            let (fx, fy) = (px - x0 as f32, py - y0 as f32);
            let at = |dx, dy| pixel("Room", x0 + dx, face as i64 * FACE + y0 + dy);
            let (a, b, c, e) = (at(0, 0), at(1, 0), at(0, 1), at(1, 1));
            let face_alone: Vec<f32> = (0..4)
                .map(|i| (a[i] * (1.0 - fx) + b[i] * fx) * (1.0 - fy) + (c[i] * (1.0 - fx) + e[i] * fx) * fy)
                .collect();
            for (want, got) in face_alone.iter().zip(&after) {
                assert!((want - got).abs() < 2e-5, "face {face} at {u}, {v}: want {face_alone:?}, got {after:?}");
            }
            assert_eq!(exported.0.seen.len(), 1, "one read of the image");
            out.push(after);
        }
    }
    assert_eq!(out.len(), 36);
}

/// A packed number (the room layout of an interior window) must arrive as it
/// is stored, also near the edge of its texel and with a filter that is a
/// rounding error off. A GPU divides and multiplies with an error of a few
/// steps of a float, so `x * 255` must be clear of the number below.
#[test]
fn a_point_sampler_gives_the_stored_number_of_one_texel() {
    const SIZE: [i64; 2] = [16, 8];
    struct Layout {
        uv: [f32; 2],
        error: f32,
    }
    fn stored(x: i64, y: i64) -> f32 {
        (x.rem_euclid(SIZE[0]) * 16 + y.rem_euclid(SIZE[1]) * 2 + 1) as f32
    }
    impl Inputs for Layout {
        fn leaf(&mut self, _: Kind, name: &str) -> u32 {
            self.uv[(name == "v") as usize].to_bits()
        }
        fn texture(&mut self, _: &TexRead, uv: &[f32], _: Option<f32>) -> [f32; 4] {
            let (x, y) = (uv[0] * SIZE[0] as f32 - 0.5, uv[1] * SIZE[1] as f32 - 0.5);
            let (x0, y0) = (x.floor(), y.floor());
            let (fx, fy) = (x - x0, y - y0);
            let at = |dx, dy| stored(x0 as i64 + dx, y0 as i64 + dy) / 255.0;
            let mix = (at(0, 0) * (1.0 - fx) + at(1, 0) * fx) * (1.0 - fy) + (at(0, 1) * (1.0 - fx) + at(1, 1) * fx) * fy;
            [mix + self.error; 4]
        }
    }
    let mut g = Graph::new();
    let uv = ["u", "v"].map(|name| g.leaf(Kind::F, name));
    let room = g.tex(read("Layout", "point", 2), &uv, None);
    let x = g.tex_channel(room, 0);
    let steps = g.float(255.0);
    let x = g.op(ScalarOp::Mul, &[x, steps]);
    let number = g.op(ScalarOp::Floor, &[x]);
    let input = TextureInput { unorm: true, points: Some(SIZE.map(|n| n as u32)), ..texture("Layout") };
    let (g, roots) = plain_reads(&g, &[number, x], &BTreeMap::from([("Layout".to_owned(), input)]), &[], &[]).unwrap();
    for x in -SIZE[0]..2 * SIZE[0] {
        for y in 0..SIZE[1] {
            for (dx, dy) in [(0.02, 0.02), (0.5, 0.5), (0.98, 0.3), (0.4, 0.98)] {
                for error in [0.0, -1e-4, 1e-4] {
                    let uv = [(x as f32 + dx) / SIZE[0] as f32, (y as f32 + dy) / SIZE[1] as f32];
                    let got = g.evaluate(&roots, &mut Layout { uv, error });
                    let [got, scaled] = [f32::from_bits(got[0]), f32::from_bits(got[1])];
                    assert_eq!(got, stored(x, y), "texel {x}, {y} at {dx}, {dy}, error {error}");
                    let above = scaled - stored(x, y);
                    assert!((0.01..0.02).contains(&above), "texel {x}, {y}: {above} above the number");
                }
            }
        }
    }
}

#[test]
fn the_level_of_a_read_stays() {
    let mut g = Graph::new();
    let (u, v, level) = (g.leaf(Kind::F, "u"), g.leaf(Kind::F, "v"), g.leaf(Kind::F, "level"));
    let lod = TexRead { mode: TexMode::Lod, ..read("Lut", CLAMP, 2) };
    let tex = g.tex(lod, &[u, v], Some(level));
    let roots = vec![g.tex_channel(tex, 2)];
    let case = Case { g, roots, textures: BTreeMap::from([("Lut".to_owned(), texture("Lut"))]) };
    let (g, roots) = case.plain().unwrap();
    let tex = g.node(g.node(roots[0]).args[0]);
    let Op::Tex(new) = &tex.op else { panic!("{tex:?}") };
    assert_eq!((new.mode, new.coords, tex.args.len()), (TexMode::Lod, 2, 3));
    assert_eq!(g.node(tex.args[2]).op, Op::Leaf("level".into()));
    // No margin is known: the coordinate stays in 0 to 1.
    assert_eq!(g.node(tex.args[0]).op, Op::Scalar(ScalarOp::Clamp));
}

#[test]
fn a_read_with_no_plain_form_is_refused_with_the_reason() {
    let refusal = |tex: TexRead, coords: usize, textures: &[TextureInput]| {
        let mut g = Graph::new();
        let leaves: Vec<NodeId> = ["u", "v", "w"][..coords].iter().map(|name| g.leaf(Kind::F, name)).collect();
        let tex = g.tex(tex, &leaves, None);
        let roots = vec![g.tex_channel(tex, 0)];
        let textures = textures.iter().map(|t| (t.name.clone(), t.clone())).collect();
        Case { g, roots, textures }.plain().unwrap_err()
    };
    let volume = TextureInput { volume: Some([8, 4, 4]), ..texture("Hue") };

    assert_eq!(refusal(read("Unbound", "wrap", 2), 2, &[]), Error::Unsupported("texture without a file: Unbound".into()));
    // One texel with no filter: the contract has no such read.
    let fetch = TexRead { mode: TexMode::Fetch, ..read("Lut", "", 2) };
    assert_eq!(refusal(fetch, 2, &[texture("Lut")]), Error::Unsupported("texture Lut is read by a texel fetch".into()));
    assert_eq!(refusal(read("Lut", "wrap", 3), 3, &[texture("Lut")]), Error::Unsupported("texture with 3 coordinates: Lut".into()));
    assert_eq!(refusal(read("Hue", "wrap", 2), 2, &[volume]), Error::Unsupported("texture with 2 coordinates: Hue".into()));
    let cube = TextureInput { cube: Some(8), ..texture("Room") };
    assert_eq!(refusal(read("Room", "wrap", 2), 2, &[cube]), Error::Unsupported("texture with 2 coordinates: Room".into()));
}

#[test]
fn what_is_no_texture_read_is_the_same_graph() {
    let mut g = Graph::new();
    let (a, b) = (g.leaf(Kind::F, "a"), g.leaf(Kind::I, "word"));
    let field = g.bit_field("word", 8, 8);
    let scaled = g.op(ScalarOp::U2F, &[field]);
    let sum = g.op(ScalarOp::Add, &[a, scaled]);
    let test = g.op(ScalarOp::FGt, &[sum, a]);
    let whole = g.op(ScalarOp::U2F, &[b]);
    let picked = g.select(test, sum, whole);
    let (new, roots) = plain_reads(&g, &[picked, test], &BTreeMap::new(), &[], &[]).unwrap();
    assert_eq!(new.live(&roots).len(), g.live(&[picked, test]).len());
    struct Values;
    impl Inputs for Values {
        fn leaf(&mut self, kind: Kind, _: &str) -> u32 {
            if kind == Kind::F { 0.75f32.to_bits() } else { 0x0000_4000 }
        }
        fn texture(&mut self, _: &TexRead, _: &[f32], _: Option<f32>) -> [f32; 4] {
            unreachable!("the graph has no texture")
        }
    }
    assert_eq!(new.evaluate(&roots, &mut Values), g.evaluate(&[picked, test], &mut Values));
}

/// A texel fetch of a dither texture is the view value `view_dither`: one
/// random number from 0 to 1 for each pixel. Its coordinates (the pixel and
/// the frame) do not matter then, so they are not in the new graph.
#[test]
fn a_fetch_of_a_dither_texture_is_the_view_value_view_dither() {
    let mut g = Graph::new();
    let (x, frame, alpha) = (g.leaf(Kind::I, "pixel.x"), g.leaf(Kind::I, "frame"), g.leaf(Kind::F, "alpha"));
    let fetch = TexRead { mode: TexMode::Fetch, ..read("Dither", "", 3) };
    let tex = g.tex(fetch, &[x, x, frame], None);
    let (r, a) = (g.tex_channel(tex, 0), g.tex_channel(tex, 3));
    let test = g.op(ScalarOp::FLe, &[alpha, r]);
    let (new, roots) = plain_reads(&g, &[test, a], &BTreeMap::new(), &[], &["Dither".to_owned()]).unwrap();

    let mut leaves: Vec<String> = new
        .live(&roots)
        .into_iter()
        .filter_map(|n| match &new.node(n).op {
            Op::Leaf(name) => Some(name.clone()),
            Op::Tex(_) => panic!("a dither fetch is no texture read"),
            _ => None,
        })
        .collect();
    leaves.sort();
    assert_eq!(leaves, ["alpha", VIEW_DITHER]);
    // A texture of one float: alpha 1.
    assert_eq!(new.const_bits(roots[1]), Some(1.0f32.to_bits()));
    // Another texture with a texel fetch is still refused.
    let fetch = TexRead { mode: TexMode::Fetch, ..read("Lut", "", 2) };
    let mut g = Graph::new();
    let u = g.leaf(Kind::I, "u");
    let tex = g.tex(fetch, &[u, u], None);
    let root = g.tex_channel(tex, 0);
    let refused = plain_reads(&g, &[root], &BTreeMap::new(), &[], &["Dither".to_owned()]).unwrap_err();
    assert_eq!(refused, Error::Unsupported("texture Lut is read by a texel fetch".into()));
}

/// A texel fetch of an image of known size (a lookup table: the margin is
/// half a pixel) is a filtered read at the centre of the texel, which gives
/// the texel alone. Another level, or an image of unknown size, is refused.
#[test]
fn a_fetch_of_an_image_of_known_size_reads_the_centre_of_the_texel() {
    let size = [16i64, 8];
    let lut = TextureInput { margin: [0.5 / size[0] as f32, 0.5 / size[1] as f32], ..texture("Lut") };
    let textures: BTreeMap<String, TextureInput> = [("Lut".to_owned(), lut)].into();
    let fetch = TexRead { mode: TexMode::Fetch, ..read("Lut", "", 2) };
    let mut g = Graph::new();
    let (x, y) = (g.leaf(Kind::I, "x"), g.leaf(Kind::I, "y"));
    let level = g.constant(Kind::I, 0);
    let tex = g.tex(fetch.clone(), &[x, y], Some(level));
    let roots: Vec<NodeId> = (0..4).map(|c| g.tex_channel(tex, c)).collect();
    let (new, roots) = plain_reads(&g, &roots, &textures, &[], &[]).unwrap();

    struct Texels([i64; 2], [i64; 2]);
    impl Inputs for Texels {
        fn leaf(&mut self, _: Kind, name: &str) -> u32 {
            (if name == "x" { self.1[0] } else { self.1[1] }) as u32
        }
        fn texture(&mut self, read: &TexRead, uv: &[f32], _: Option<f32>) -> [f32; 4] {
            assert_eq!(read.mode, TexMode::Auto);
            bilinear(&read.image, self.0, uv[0], uv[1])
        }
    }
    for at in [[0, 0], [1, 0], [15, 7], [9, 3]] {
        let got = new.evaluate(&roots, &mut Texels(size, at));
        let want = pixel("Lut", at[0], at[1]);
        for (got, want) in got.iter().zip(want) {
            assert!((f32::from_bits(*got) - want).abs() < 1e-5, "texel {at:?}: {} for {want}", f32::from_bits(*got));
        }
    }

    let refused = |level: Option<u32>, textures: &BTreeMap<String, TextureInput>| {
        let mut g = Graph::new();
        let x = g.leaf(Kind::I, "x");
        let level = level.map(|l| g.constant(Kind::I, l));
        let tex = g.tex(fetch.clone(), &[x, x], level);
        let root = g.tex_channel(tex, 0);
        plain_reads(&g, &[root], textures, &[], &[]).unwrap_err()
    };
    // The row of a lookup table as the shader picks it: a selection of two
    // material floats made integers (`F2U`). The new graph has floats only.
    let mut g = Graph::new();
    let (x, mask, a, b) = (g.constant(Kind::I, 1), g.leaf(Kind::F, "mask"), g.leaf(Kind::F, "a"), g.leaf(Kind::F, "b"));
    let half = g.float(0.5);
    let test = g.op(ScalarOp::FGt, &[mask, half]);
    let (ia, ib) = (g.op(ScalarOp::F2U, &[a]), g.op(ScalarOp::F2U, &[b]));
    let row = g.select(test, ia, ib);
    let zero = g.constant(Kind::I, 0);
    let tex = g.tex(fetch.clone(), &[x, row], Some(zero));
    let root = g.tex_channel(tex, 1);
    let (new, roots) = plain_reads(&g, &[root], &textures, &[], &[]).unwrap();
    assert!(new.live(&roots).iter().all(|&n| new.node(n).kind != Kind::I), "an integer is left");
    struct Floats([f32; 3]);
    impl Inputs for Floats {
        fn leaf(&mut self, _: Kind, name: &str) -> u32 {
            self.0[["mask", "a", "b"].iter().position(|n| *n == name).unwrap()].to_bits()
        }
        fn texture(&mut self, read: &TexRead, uv: &[f32], _: Option<f32>) -> [f32; 4] {
            bilinear(&read.image, [16, 8], uv[0], uv[1])
        }
    }
    for (values, y) in [([0.9, 6.7, 2.2], 6), ([0.1, 6.7, 2.2], 2), ([0.9, 0.0, 5.0], 0)] {
        let got = f32::from_bits(new.evaluate(&roots, &mut Floats(values))[0]);
        assert!((got - pixel("Lut", 1, y)[1]).abs() < 1e-5, "{values:?}: row {y}");
    }

    let why = Error::Unsupported("texture Lut is read by a texel fetch".into());
    assert_eq!(refused(Some(1), &textures), why);
    let unknown: BTreeMap<String, TextureInput> = [("Lut".to_owned(), texture("Lut"))].into();
    assert_eq!(refused(Some(0), &unknown), why);
}
