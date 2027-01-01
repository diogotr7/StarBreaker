//! The air of a planet or moon, seen from outside it: [`Library::air_tree`] is the material of a
//! shell around the body, [`Library::air_on_ground`] the part of the air in the material of the body. A camera inside
//! the air: [`crate::planet_air_inside`].
//!
//! The exporter works out the light of the air (`starbreaker-3d`, `planet/air.rs` has the rule) and
//! writes it to three images. [`AirLayout`] says what each texel is; the nodes here go the other way,
//! from the line of sight and the sun to the place in the image. So the picture has no volume and
//! no noise.
//!
//! The light of the air is `rayleigh image * rayleigh phase + mie image * mie phase`. Both images
//! have four coordinates in two axes: the up axis is the line of sight, first those that hit the
//! ground, then those that pass it. The other axis is the height of the sun, one time for each of
//! [`SIDES`] angles between the sight and the sun around the up direction. The nodes read two of these
//! angles, an even and an odd one, and mix them. The light image has three bands of equal lines: how much the air lets through (by the line of
//! sight), the sun on the ground and the light of the sky on the ground (by the height of the sun).
//!
//! EEVEE filters with smaller copies of the image where the address changes fast from pixel to pixel. For
//! that reason an address jumps only where its read has no weight, and a band is higher than one line.
//!
//! The inner side of the shell lets every ray through: the ground has the light of the sky already, so a ray that leaves it must
//! find none in the shell. That is a rule of the material and not a flag of the object, which would also take the air out of what a
//! ship in orbit reflects. With a camera inside the air the inner side shows the sky, and in Cycles the shell then gives its light and
//! that of the sun to everything in the air, the ground too ([`crate::planet_sky_light`]).
//!
//! +Z of the shell points to the sun. The scene file has a constraint for that.

use std::f64::consts::PI;

use starbreaker_blend::node_tree::{NodeTree, SocketRef};
use starbreaker_blend::PtrAlloc;

use crate::builder::{Builder, Constant, Operand, Setting};
use crate::layout::arrange;
use crate::library::{ImageKind, Library};
use crate::planet::LINEAR;
use crate::planet_air_inside::AirInside;
use crate::planet_air_shadow::CloudShade;
use crate::planet_sun_glow::GlowInSight;
use crate::surface::TextureFile;

/// The size of the images: chosen, not game data. A read between the texels is then within 2 % of
/// the light of the rule, where that light is not almost 0.
const SUN_HEIGHTS: usize = 64;
const SIDES: usize = 8;
/// For the lines of sight that hit the ground, and the same for the others.
const SIGHTS: usize = 64;
/// The equal lines of each band of the light image.
const BAND: usize = 16;
/// The bands: through, sun and sky.
const BANDS: usize = 3;

/// A line of sight through the air. Lengths are in ground radii.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sight {
    /// The distance of the line from the centre.
    pub nearest: f64,
    pub hits_ground: bool,
}

/// A texel of the two images for the viewer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AirView {
    pub sight: Sight,
    /// The cosine between up and the way to the sun, at the ground that the line hits, or else at
    /// its nearest point to the centre.
    pub sun_height: f64,
    /// The cosine of the angle around the up direction there, between the line and the way to the sun.
    pub side: f64,
}

impl AirView {
    /// The cosine between the line of sight and the way to the sun.
    pub fn to_sun(&self) -> f64 {
        let Sight { nearest, hits_ground } = self.sight;
        let (down, along) = if hits_ground { (side_of(nearest), nearest) } else { (0.0, 1.0) };
        along * side_of(self.sun_height) * self.side - down * self.sun_height
    }
}

/// What the texels of the images are, for air with its top at `top` ground radii.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AirLayout {
    top: f64,
}

impl AirLayout {
    /// Columns and lines of the Rayleigh and the Mie image.
    pub const VIEW_SIZE: [usize; 2] = [SIDES * SUN_HEIGHTS, 2 * SIGHTS];
    /// The bands from the top: through ([`sight`](Self::sight)), sun and sky ([`sun_height`](Self::sun_height)).
    pub const LIGHT_SIZE: [usize; 2] = [2 * SIGHTS, BANDS * BAND];
    /// The lines of one band.
    pub const LIGHT_BAND: usize = BAND;

    pub fn new(top: f64) -> Self {
        Self { top }
    }

    /// The texel in this column and line of the file, from the top.
    pub fn view(&self, [column, line]: [usize; 2]) -> AirView {
        let place = (column % SUN_HEIGHTS) as f64 / (SUN_HEIGHTS - 1) as f64;
        let side = 2.0 * (column / SUN_HEIGHTS) as f64 / (SIDES - 1) as f64 - 1.0;
        AirView { sight: self.sight(2 * SIGHTS - 1 - line), sun_height: height_at(place), side }
    }

    /// The line of sight of a column of the light image, and of a row of the others from the bottom.
    pub fn sight(&self, index: usize) -> Sight {
        let place = (index % SIGHTS) as f64 / (SIGHTS - 1) as f64;
        if index >= SIGHTS {
            return Sight { nearest: 1.0 + (self.top - 1.0) * place * place, hits_ground: false };
        }
        let horizon = self.horizon();
        let way = (self.top - 1.0) + (horizon - (self.top - 1.0)) * place;
        let down = (horizon * horizon - way * way) / (2.0 * way);
        Sight { nearest: side_of(down), hits_ground: true }
    }

    /// The cosine between up and the way to the sun, for a column of the light image.
    pub fn sun_height(column: usize) -> f64 {
        height_at(column as f64 / (Self::LIGHT_SIZE[0] - 1) as f64)
    }

    /// From the top of the air to the horizon.
    fn horizon(&self) -> f64 {
        (self.top * self.top - 1.0).sqrt()
    }
}

/// The places are close together where the sun is near the horizon.
fn height_at(place: f64) -> f64 {
    let place = 2.0 * place - 1.0;
    place * place.abs()
}

pub(crate) fn side_of(cosine: f64) -> f64 {
    (1.0 - cosine * cosine).max(0.0).sqrt()
}

/// What the shell reads.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AirShell<'a> {
    /// The images, relative to the `.blend` file (`//...`).
    pub rayleigh: &'a str,
    pub mie: &'a str,
    pub light: &'a str,
    /// The ground radius in units of the mesh of the shell.
    pub ground_radius: f64,
    /// The radius of the top of the air, in ground radii.
    pub top: f64,
    /// `G` of the Mie part.
    pub mie_g: f64,
    /// The light of the sun lamp: its colour times its strength.
    pub sun: [f64; 3],
}

/// What the ground reads of its air.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GroundAir<'a> {
    /// Not read with `inside`, which has images of its own.
    pub light: &'a str,
    /// The address of the shell object: its +Z points to the sun.
    pub shell: u64,
    pub sun: [f64; 3],
    /// The addresses of three empties that turn as the shell does. They stand on +X, +Y and +Z of the body, all at the
    /// same distance. Only a sea of water and `inside` read them: 0 for a body with none.
    pub sun_axes: [u64; 3],
    /// The air between the ground and a camera inside it. `None`: the ground is only for a camera outside.
    pub inside: Option<AirInside<'a>>,
    /// The clouds that shade that air, in Cycles.
    pub clouds: Option<CloudShade<'a>>,
}

/// The light on the ground.
pub(crate) struct GroundLight {
    /// The part of the sun that the air lets through.
    pub(crate) sun: SocketRef,
    /// The colour of the ground times that part.
    pub(crate) sunlit: SocketRef,
    /// The light of the sky that the ground gives back.
    pub(crate) sky: SocketRef,
}

impl Library {
    /// The material of the shell: the light of the air over what is behind it. The inner side shows the sky of `inside` and lights
    /// what is in the air, or does nothing without that. With `inside` the object must cast shadows: they dim the sun. The sky has the shadow of `clouds`
    /// in Cycles: EEVEE shows a camera in the air no clouds.
    pub fn air_tree(&mut self, ptrs: &mut PtrAlloc, shell: &AirShell, inside: Option<&AirInside>, clouds: Option<&CloudShade>) -> NodeTree {
        let mut tree = NodeTree::default();
        let mut builder = Builder { ptrs: &mut *ptrs, tree: &mut tree };
        let layout = AirLayout::new(shell.top);
        let line = builder.sight_line(shell.ground_radius);
        let place = builder.sight_place(&line, None, &layout);
        let seen = self.air_seen(&mut builder, shell, &place);
        let outer = builder.shows_air(&seen);
        let glow = inside.and_then(|inside| {
            let glow = inside.glow.as_ref()?;
            Some(builder.sun_glow(glow, &line, shell.ground_radius, inside.ground_radius))
        });
        let inner = match inside {
            Some(inside) => {
                let coordinates = builder.add("ShaderNodeTexCoord");
                let mut way = [builder.output(coordinates, "Object"), line.sight];
                let mut sun = Operand::from([0.0, 0.0, 1.0]);
                if let Some(fog) = inside.fog {
                    let axes = builder.axes_in_shell(0, fog.sun_axes);
                    way = [(way[0], "Position On Body"), (way[1], "Sight On Body")].map(|(vector, label)| builder.from_shell(vector, axes, label));
                    sun = builder.way_to_sun(0, fog.sun_axes).into();
                }
                let seen = self.air_in_front(&mut builder, inside, way[0], way[1], sun, None);
                builder.shows_sky(seen, glow)
            }
            None => (builder.clear(""), 0),
        };
        let geometry = builder.add("ShaderNodeNewGeometry");
        let is_back = builder.output(geometry, "Backfacing");
        let mut both = builder.mix_shader(is_back, outer, inner, "From Outside Or Inside");
        if let Some(inside) = inside {
            both = builder.with_no_shadow(both);
            let (inner, shade) = match clouds {
                Some(clouds) => {
                    let position = builder.position_from(0);
                    let axes = builder.axes_in_shell(clouds.sun_shell, clouds.sun_axes);
                    let seen = self.air_under_clouds(&mut builder, inside, clouds, [position, line.sight], axes);
                    let is_on = builder.control(&clouds.controls, clouds.controls.volume, None, "Clouds As Volume");
                    (builder.shows_sky(seen, glow), Some((clouds, is_on)))
                }
                None => (inner, None),
            };
            let inner = self.lights_inside(&mut builder, shell, inside, inner, shade);
            let in_cycles = builder.mix_shader(is_back, outer, inner, "From Outside Or Inside");
            self.cycles_output(&mut builder, in_cycles);
        }
        self.surface_output(ptrs, &mut tree, both, false, false);
        arrange(&mut tree);
        self.mark_used(&tree);
        tree
    }

    /// What the images say of a line of sight. The addresses of the sun do not count.
    pub(crate) fn air_seen(&mut self, builder: &mut Builder, shell: &AirShell, place: &SightPlace) -> AirSeen {
        let through = builder.in_band(place.sight, 0);
        let through = self.air_image(builder, shell.light, through, "Air Through");
        let [rayleigh, mie] = [(shell.rayleigh, "Air Rayleigh", "Rayleigh Light"), (shell.mie, "Air Mie", "Mie Light")].map(|(path, label, mixed)| {
            let [first, second] = place.addresses.map(|address| self.air_image(builder, path, address, label));
            let rest = builder.number("SUBTRACT", &[1.0.into(), place.between.into()], "");
            let [first, second] = [(first, rest), (second, place.between)].map(|(light, part)| builder.scaled(light.into(), part.into(), ""));
            builder.vector("ADD", &[first.into(), second.into()], mixed)
        });
        let [rayleigh_phase, mie_phase] = builder.phases(place.to_sun, shell.mie_g);
        let [rayleigh, mie] = [(rayleigh, rayleigh_phase), (mie, mie_phase)].map(|(light, phase)| builder.scaled(light.into(), phase.into(), ""));
        let light = builder.vector("ADD", &[rayleigh.into(), mie.into()], "");
        AirSeen { through, light: builder.vector("MULTIPLY", &[light.into(), shell.sun.into()], "Air Light") }
    }

    /// The two lower bands of a light image, where the sun has this height.
    pub(crate) fn light_at(&mut self, builder: &mut Builder, path: &str, sun_height: SocketRef, labels: [&str; 2]) -> [SocketRef; 2] {
        let place = builder.sun_place(sun_height);
        let place = builder.texel_center(place.into(), AirLayout::LIGHT_SIZE[0], AirLayout::LIGHT_SIZE[0], "Sun Height U");
        [(1, labels[0]), (2, labels[1])].map(|(band, label)| {
            let address = builder.in_band(place, band);
            self.air_image(builder, path, address, label)
        })
    }

    /// The light on a ground of the colour `albedo`. With `inside` it is that of the height of each point, else that of the smooth body.
    pub(crate) fn air_on_ground(&mut self, builder: &mut Builder, air: &GroundAir, albedo: SocketRef) -> GroundLight {
        let coordinates = builder.add("ShaderNodeTexCoord");
        builder.tree.node_mut(coordinates).id_ptr = air.shell;
        let position = builder.output(coordinates, "Object");
        let [sun, sky] = match &air.inside {
            Some(inside) => self.light_at_height(builder, inside, position, air.shell),
            None => {
                let up = builder.vector("NORMALIZE", &[position.into()], "Up To Sun");
                let sun_height = builder.split("ShaderNodeSeparateXYZ", up)[2];
                self.light_at(builder, air.light, sun_height, ["Sun Through Air", "Sky Light"])
            }
        };
        let sunlit = builder.vector("MULTIPLY", &[albedo.into(), sun.into()], "Sunlit Albedo");
        let sky = builder.vector("MULTIPLY", &[albedo.into(), sky.into()], "");
        let sky = builder.vector("MULTIPLY", &[sky.into(), air.sun.map(|light| light / PI).into()], "Sky On Ground");
        GroundLight { sun, sunlit, sky }
    }

    pub(crate) fn air_image(&mut self, builder: &mut Builder, path: &str, at: SocketRef, label: &str) -> SocketRef {
        let file = TextureFile { path: path.to_string(), color_space: LINEAR };
        let node = self.texture_node(builder, &file, ImageKind::Stored);
        builder.tree.node_mut(node).label = label.to_string().into();
        builder.set(node, "extension", Setting::Text("EXTEND"));
        let input = builder.input(node, "Vector");
        builder.link(at, input);
        builder.output(node, "Color")
    }
}

/// The air along a line of sight.
pub(crate) struct AirSeen {
    /// The part of the light from behind it that it lets through.
    pub(crate) through: SocketRef,
    pub(crate) light: SocketRef,
}

/// The line of sight through a point of the mesh, in radii of a sphere around the origin.
pub(crate) struct SightLine {
    /// The point.
    pub(crate) position: SocketRef,
    /// The direction from the viewer.
    pub(crate) sight: SocketRef,
    /// Where the line is nearest to the centre, and how near that is.
    pub(crate) nearest_point: SocketRef,
    pub(crate) nearest: SocketRef,
    /// From there to the sphere, 0 for a line that passes it. So it is the cosine between the line and up at the sphere.
    pub(crate) down: SocketRef,
}

/// Where the nodes read the images.
pub(crate) struct SightPlace {
    /// The place along the lines of sight, from 0 to 1.
    sight: SocketRef,
    /// The cosine between up and the way to the sun, at the ground.
    pub(crate) sun_height: SocketRef,
    /// The two reads of the Rayleigh and the Mie image, for the even and the odd angles, and the part of the odd one.
    addresses: [SocketRef; 2],
    between: SocketRef,
    /// [`AirView::to_sun`].
    pub(crate) to_sun: SocketRef,
}

impl Builder<'_> {
    /// A shader with the light of the air over what is behind it.
    pub(crate) fn shows_air(&mut self, seen: &AirSeen) -> SocketRef {
        let emission = self.glow(seen.light);
        let transparent = self.add("ShaderNodeBsdfTransparent");
        self.link(seen.through, (transparent, 0));
        let sum = self.add("ShaderNodeAddShader");
        self.link(emission, (sum, 0));
        self.link((transparent, 0), (sum, 1));
        (sum, 0)
    }

    /// The same for the sky of a camera in the air, with the glow around the sun where the body has one.
    fn shows_sky(&mut self, seen: AirSeen, glow: Option<GlowInSight>) -> SocketRef {
        let seen = match glow {
            Some(glow) => self.with_glow(seen, glow),
            None => seen,
        };
        self.shows_air(&seen)
    }

    /// A shader that gives this light.
    pub(crate) fn glow(&mut self, light: SocketRef) -> SocketRef {
        let emission = self.add("ShaderNodeEmission");
        self.link(light, (emission, 0));
        self.set_input((emission, 1), Constant::Float(1.0));
        (emission, 0)
    }

    /// `radius` is that of the sphere, in units of the mesh.
    pub(crate) fn sight_line(&mut self, radius: f64) -> SightLine {
        let coordinates = self.add("ShaderNodeTexCoord");
        let position = self.output(coordinates, "Object");
        let position = self.scaled(position.into(), (1.0 / radius).into(), "Position");
        let sight = self.sight();

        let along = self.measure("DOT_PRODUCT", &[position.into(), sight.into()], "");
        let along = self.scaled(sight.into(), along.into(), "");
        let nearest_point = self.vector("SUBTRACT", &[position.into(), along.into()], "Nearest Point");
        let nearest = self.measure("LENGTH", &[nearest_point.into()], "Nearest");
        // The square root of a number below 0 is 0 in Blender: a line that passes the ground.
        let square = self.number("MULTIPLY", &[nearest.into(), nearest.into()], "");
        let square = self.number("SUBTRACT", &[1.0.into(), square.into()], "");
        let down = self.number("SQRT", &[square.into()], "Down");
        SightLine { position, sight, nearest_point, nearest, down }
    }

    /// `line` is in ground radii. `sun`: the direction to the sun, or `None` where that is +Z.
    pub(crate) fn sight_place(&mut self, line: &SightLine, sun: Option<SocketRef>, layout: &AirLayout) -> SightPlace {
        let SightLine { sight, nearest_point, nearest, down, .. } = *line;
        let back = self.scaled(sight.into(), down.into(), "");
        let ground = self.vector("SUBTRACT", &[nearest_point.into(), back.into()], "");
        let ground = self.vector("NORMALIZE", &[ground.into()], "Up At Ground");
        let [sun_height, to_sun] = [ground, sight].map(|direction| match sun {
            Some(sun) => self.measure("DOT_PRODUCT", &[direction.into(), sun.into()], ""),
            None => self.split("ShaderNodeSeparateXYZ", direction)[2],
        });

        let sight = self.sight_row(nearest, down, layout);
        let (sides, between) = self.side_place(nearest, down, sun_height, to_sun);
        let column = self.sun_place(sun_height);
        let column = self.texel_center(column.into(), SUN_HEIGHTS, AirLayout::VIEW_SIZE[0], "Sun Height U");
        let addresses = sides.map(|side| {
            let u = self.number("MULTIPLY_ADD", &[side.into(), (1.0 / SIDES as f64).into(), column.into()], "");
            self.combine(u, sight, "Air UV")
        });
        SightPlace { sight, sun_height, addresses, between, to_sun }
    }

    /// The direction from the viewer to the point, in the space of the object.
    pub(crate) fn sight(&mut self) -> SocketRef {
        // `Incoming` points to the viewer.
        let geometry = self.add("ShaderNodeNewGeometry");
        let incoming = self.output(geometry, "Incoming");
        let turned = self.add("ShaderNodeVectorTransform");
        for (setting, value) in [("vector_type", "VECTOR"), ("convert_from", "WORLD"), ("convert_to", "OBJECT")] {
            self.set(turned, setting, Setting::Text(value));
        }
        self.link(incoming, (turned, 0));
        let sight = self.scaled((turned, 0).into(), (-1.0).into(), "");
        self.vector("NORMALIZE", &[sight.into()], "Sight")
    }

    /// The place of a line of sight: the way to the ground, or the height over it.
    fn sight_row(&mut self, nearest: SocketRef, down: SocketRef, layout: &AirLayout) -> SocketRef {
        let (height, horizon) = (layout.top - 1.0, layout.horizon());
        let way = self.number("MULTIPLY_ADD", &[down.into(), down.into(), (horizon * horizon).into()], "");
        let way = self.number("SQRT", &[way.into()], "");
        let way = self.number("SUBTRACT", &[way.into(), down.into()], "Way To Ground");
        let way = self.number("SUBTRACT", &[way.into(), height.into()], "");
        let above = self.number("SUBTRACT", &[nearest.into(), 1.0.into()], "");
        let above = self.number("DIVIDE", &[above.into(), height.into()], "");
        let above = self.number("SQRT", &[above.into()], "Height Over Ground");
        // `way` is at its end for a line that passes the ground, and `above` is 0 for one that hits it.
        let place = self.number("MULTIPLY_ADD", &[way.into(), (1.0 / (horizon - height)).into(), above.into()], "");
        let row = self.number("MULTIPLY_ADD", &[place.into(), ((SIGHTS - 1) as f64).into(), 0.5.into()], "");
        let passes = self.number("GREATER_THAN", &[nearest.into(), 1.0.into()], "Passes Ground");
        let row = self.number("ADD", &[row.into(), passes.into()], "");
        self.number("DIVIDE", &[row.into(), ((2 * SIGHTS) as f64).into()], "Sight Place")
    }

    /// The nearest even and the nearest odd angle, and the part of the odd one.
    fn side_place(&mut self, nearest: SocketRef, down: SocketRef, sun_height: SocketRef, to_sun: SocketRef) -> ([SocketRef; 2], SocketRef) {
        let across = self.number("MULTIPLY_ADD", &[down.into(), sun_height.into(), to_sun.into()], "");
        let square = self.number("MULTIPLY", &[sun_height.into(), sun_height.into()], "");
        let square = self.number("SUBTRACT", &[1.0.into(), square.into()], "");
        let sun_side = self.number("SQRT", &[square.into()], "");
        let sight_side = self.number("MINIMUM", &[nearest.into(), 1.0.into()], "");
        let sides = self.number("MULTIPLY", &[sun_side.into(), sight_side.into()], "");
        // With the sun or the viewer straight above, all angles have the same light, and 0 / 0 is 0 in Blender.
        let side = self.number("DIVIDE", &[across.into(), sides.into()], "Side");
        let side = self.number("MAXIMUM", &[side.into(), (-1.0).into()], "");
        let side = self.number("MINIMUM", &[side.into(), 1.0.into()], "");
        let half = (SIDES - 1) as f64 / 2.0;
        let place = self.number("MULTIPLY_ADD", &[side.into(), half.into(), half.into()], "");
        let half = self.number("MULTIPLY", &[place.into(), 0.5.into()], "");
        let nearest = self.number("ROUND", &[half.into()], "");
        let even = self.number("MULTIPLY", &[nearest.into(), 2.0.into()], "Even Side");
        let below = self.number("FLOOR", &[half.into()], "");
        let odd = self.number("MULTIPLY_ADD", &[below.into(), 2.0.into(), 1.0.into()], "Odd Side");
        let between = self.number("SUBTRACT", &[place.into(), even.into()], "");
        ([even, odd], self.number("ABSOLUTE", &[between.into()], "Between Sides"))
    }

    /// The other way round of [`height_at`].
    pub(crate) fn sun_place(&mut self, sun_height: SocketRef) -> SocketRef {
        let size = self.number("ABSOLUTE", &[sun_height.into()], "");
        let root = self.number("SQRT", &[size.into()], "");
        let sign = self.number("SIGN", &[sun_height.into()], "");
        let half = self.number("MULTIPLY", &[sign.into(), 0.5.into()], "");
        self.number("MULTIPLY_ADD", &[root.into(), half.into(), 0.5.into()], "Sun Height")
    }

    /// From 0 to 1 between the centres of the first and the last of `texels`, in an image of `width`.
    pub(crate) fn texel_center(&mut self, place: Operand, texels: usize, width: usize, label: &str) -> SocketRef {
        self.number("MULTIPLY_ADD", &[place, ((texels - 1) as f64 / width as f64).into(), (0.5 / width as f64).into()], label)
    }

    /// The address in the middle of a band of the light image, from the top.
    fn in_band(&mut self, u: SocketRef, band: usize) -> SocketRef {
        let node = self.labelled("ShaderNodeCombineXYZ", "Light UV");
        self.link(u, (node, 0));
        self.set_input((node, 1), Constant::Float(1.0 - (band as f64 + 0.5) / BANDS as f64));
        (node, 0)
    }

    /// The Rayleigh phase and that of Cornette and Shanks, as in `planet/air.rs`.
    pub(crate) fn phases(&mut self, to_sun: SocketRef, g: f64) -> [SocketRef; 2] {
        let square = self.number("MULTIPLY_ADD", &[to_sun.into(), to_sun.into(), 1.0.into()], "");
        let rayleigh = self.number("MULTIPLY", &[square.into(), (3.0 / (16.0 * PI)).into()], "Rayleigh Phase");
        let forward = self.number("MULTIPLY_ADD", &[to_sun.into(), (-2.0 * g).into(), (1.0 + g * g).into()], "");
        let forward = self.number("POWER", &[forward.into(), (-1.5).into()], "");
        let mie = self.number("MULTIPLY", &[square.into(), (3.0 / (8.0 * PI) * (1.0 - g * g) / (2.0 + g * g)).into()], "");
        [rayleigh, self.number("MULTIPLY", &[mie.into(), forward.into()], "Mie Phase")]
    }

    /// A Vector Math node that gives a number.
    pub(crate) fn measure(&mut self, operation: &str, operands: &[Operand], label: &str) -> SocketRef {
        let (node, _) = self.vector(operation, operands, label);
        let used: Vec<usize> = (0..operands.len()).collect();
        self.use_sockets(node, &used, &[1]);
        (node, 1)
    }
}

#[cfg(test)]
mod tests;
