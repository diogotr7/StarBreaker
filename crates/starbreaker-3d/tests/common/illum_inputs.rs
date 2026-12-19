//! The inputs of the `Illum` transparent-pass tests, shared by the unit tests
//! (`src/shader_graph/illum_transparent_tests.rs`) and the export test
//! (`tests/illum_transparent.rs`), each of which includes this file with
//! `#[path]`: the console material, the material-valued [`Inputs`], the
//! alpha and discard of a variant, and the `Data.p4k` gate.

use starbreaker_p4k::MappedP4k;
use starbreaker_shadergraph::difftest::RandomInputs;
use starbreaker_shadergraph::graph::{Inputs, Kind, TexRead};
use starbreaker_shadergraph::variant::Variant;

pub(crate) const CONSOLE: &str =
    "Data/Objects/buildingsets/human/lowtech/charlie/int/prop/textures/uee_lawless_prop_computerconsole_small_02_on.mtl";

/// The material's own value for each live leaf; random values in 0..1 for
/// the mesh and the view (a vertex colour is a unorm value); texture reads
/// in 0..1, with the alpha `alpha` if given.
pub(crate) struct Material<'a> {
    variant: &'a Variant,
    random: RandomInputs,
    alpha: Option<f32>,
    seed: u32,
}

impl Inputs for Material<'_> {
    fn leaf(&mut self, kind: Kind, name: &str) -> u32 {
        match self.variant.live.get(name).and_then(|v| v.value) {
            Some(value) => value.to_bits(),
            None if kind == Kind::F => (f32::from_bits(self.random.leaf(kind, name) >> 9 | 0x3f80_0000) - 1.0).to_bits(),
            None => self.random.leaf(kind, name),
        }
    }

    fn texture(&mut self, read: &TexRead, coords: &[f32], extra: Option<f32>) -> [f32; 4] {
        let raw = self.random.texture(read, coords, extra);
        self.seed = self.seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let unit = |x: f32, k: u32| (x.abs() + (self.seed >> k) as f32 / 65536.0).fract();
        [unit(raw[0], 8), unit(raw[1], 10), unit(raw[2], 12), self.alpha.unwrap_or_else(|| unit(raw[3], 14))]
    }
}

/// The alpha and the discard of the variant (its last two roots) at `seed`.
pub(crate) fn alpha_and_discard(variant: &Variant, seed: u64, alpha: Option<f32>) -> (f32, bool) {
    let [.., a, d] = variant.roots[..] else { panic!("a forward pass has an alpha and a discard root") };
    let mut inputs = Material { variant, random: RandomInputs { seed }, alpha, seed: seed as u32 };
    let v = variant.graph.evaluate(&[a, d], &mut inputs);
    (f32::from_bits(v[0]), v[1] != 0)
}

/// The installed `Data.p4k`, found as the CLI finds it; `None` (with a note) when absent.
pub(crate) fn p4k() -> Option<MappedP4k> {
    let Ok(found) = starbreaker_common::discover::find_p4k() else {
        eprintln!("skipping: no Data.p4k installed");
        return None;
    };
    Some(MappedP4k::open(found.path).expect("open p4k"))
}
