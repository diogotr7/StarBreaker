//! Difference test: the translated graph against the reference interpreter.
//!
//! [`check`] runs both on the same pseudo-random inputs and reports where
//! they differ ([`Report`]). [`RandomInputs`] makes every input a function of
//! a seed and the input's name, so that both sides see the same values. It
//! knows no shader: integer words get a mix of small bytes (so that
//! enumeration and index fields hit their cases), pairs of half floats and
//! plain random bits.

use crate::graph::{Inputs, Kind, TexMode, TexRead};
use crate::interp::{Outcome, interpret};
use crate::module::Module;
use crate::translate::{Stats, translate};
use crate::Error;

/// Inputs that are a pure function of `seed` and the input's name.
#[derive(Debug, Clone, Copy)]
pub struct RandomInputs {
    pub seed: u64,
}

/// SplitMix64 generator, seeded from a hash of the seed and a name.
struct Rng(u64);

impl Rng {
    fn new(seed: u64, name: &str) -> Self {
        // FNV-1a over the name, mixed with the seed.
        let mut h = 0xCBF2_9CE4_8422_2325u64 ^ seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        for b in name.bytes() {
            h = (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01B3);
        }
        Rng(h)
    }

    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    fn uniform(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * ((self.next() >> 40) as f32 / (1u64 << 24) as f32)
    }
}

/// The bits of the half float nearest below a float in the half's normal range.
fn half_bits(v: f32) -> u32 {
    let bits = v.to_bits();
    let exponent = ((bits >> 23) & 0xFF) as i32 - 127 + 15;
    ((exponent.clamp(1, 30) as u32) << 10) | ((bits >> 13) & 0x3FF)
}

impl Inputs for RandomInputs {
    fn leaf(&mut self, kind: Kind, name: &str) -> u32 {
        let mut r = Rng::new(self.seed, name);
        match kind {
            Kind::B => (r.below(2) == 1) as u32,
            Kind::F | Kind::Tex => match r.below(5) {
                0 => 0.0f32,
                1 => 1.0,
                2 => r.uniform(0.0, 1.0),
                3 => r.uniform(0.0, 4.0),
                _ => r.uniform(-1.0, 1.0),
            }
            .to_bits(),
            Kind::I => match r.below(20) {
                0..=9 => {
                    const BYTES: [u32; 11] = [0, 0, 1, 2, 3, 4, 5, 6, 8, 128, 255];
                    (0..4).fold(0, |w, i| w | BYTES[r.below(11) as usize] << (8 * i))
                }
                10..=13 => half_bits(r.uniform(0.25, 8.0)) | half_bits(r.uniform(0.25, 8.0)) << 16,
                14..=16 => r.below(8) as u32,
                _ => r.next() as u32,
            },
        }
    }

    fn texture(&mut self, read: &TexRead, coords: &[f32], extra: Option<f32>) -> [f32; 4] {
        let k = Rng::new(self.seed, &read.image).below(1000) as f32 / 100.0;
        let mode = match read.mode {
            TexMode::Auto => 0.0,
            TexMode::Lod => 0.37,
            TexMode::Bias => 0.71,
            TexMode::Fetch => 0.53,
            TexMode::Footprint => 0.29,
        };
        // A texture holds finite values wherever it is read: a coordinate, a
        // level or a bias that is not finite counts as 0.
        let finite = |x: f32| if x.is_finite() { x } else { 0.0 };
        let mut s = mode + 0.19 * finite(extra.unwrap_or(0.0));
        for (i, c) in coords.iter().enumerate() {
            s += (i as f32 + 1.3) * finite(*c);
        }
        std::array::from_fn(|j| 0.5 + 0.5 * (k + s * (3.1 + j as f32) + j as f32).sin())
    }
}

/// Trials set aside for each trial asked for, before [`check`] stops.
pub const MAX_SET_ASIDE: u64 = 10;

/// The result of [`check`] for one module.
#[derive(Debug, Clone, Default)]
pub struct Report {
    /// Trials asked for.
    pub trials: usize,
    /// Trials that count: equal, or different with every read in range.
    pub compared: usize,
    /// Of those, trials where both sides discarded the pixel.
    pub discarded: usize,
    /// Trials set aside: the two sides differ, and the interpreter read an
    /// array element that is out of range. Such a result is not defined.
    pub set_aside: usize,
    /// One line for each compared trial that differs.
    pub mismatches: Vec<String>,
    /// The largest relative error of a trial that passed.
    pub worst_error: f32,
    pub stats: Stats,
    /// Nodes that the outputs and the discard depend on.
    pub live_nodes: usize,
}

impl Report {
    /// True if no compared trial differs and every trial asked for was
    /// compared. A report that ran short, because too many trials were set
    /// aside, is not equal.
    pub fn equal(&self) -> bool {
        self.mismatches.is_empty() && self.trials > 0 && self.compared == self.trials
    }
}

/// One trial: the largest relative error, or how the two sides differ.
fn compare(kinds: &[Kind], got: &[u32], want: &Outcome, tolerance: f32) -> Result<f32, String> {
    let discard = got.last().is_some_and(|&d| d != 0);
    if discard != want.discarded {
        return Err(format!("discard is {discard}, interpreter {}", want.discarded));
    }
    if discard {
        return Ok(0.0);
    }
    let mut flat = Vec::new();
    want.outputs.values().for_each(|v| v.flatten(&mut flat));
    if flat.len() + 1 != got.len() {
        return Err(format!("{} output scalars, interpreter {}", got.len() - 1, flat.len()));
    }
    let mut worst = 0.0f32;
    for (i, (&w, &g)) in flat.iter().zip(got).enumerate() {
        if kinds[i] != Kind::F {
            if w != g {
                return Err(format!("output scalar {i} is {g}, interpreter {w}"));
            }
            continue;
        }
        let (w, g) = (f32::from_bits(w), f32::from_bits(g));
        // Equal values first: the difference of two equal infinities is NaN.
        let error = if w == g || (w.is_nan() && g.is_nan()) { 0.0 } else { (w - g).abs() / w.abs().max(1.0) };
        // `!(error <= tolerance)` also catches a NaN on one side only.
        if !(error <= tolerance) {
            return Err(format!("output scalar {i} is {g}, interpreter {w}"));
        }
        worst = worst.max(error);
    }
    Ok(worst)
}

/// Translate `module`, then compare graph and interpreter on `trials` seeds.
/// A float output passes when its relative error is at most `tolerance`
/// (absolute below 1), or when both sides are NaN. Integers and booleans must
/// be equal. A trial that differs after an out-of-range read is set aside and
/// replaced by the next seed, up to [`MAX_SET_ASIDE`] times `trials`. An
/// error from the translator or the interpreter is returned.
pub fn check(module: &Module, trials: u64, tolerance: f32) -> Result<Report, Error> {
    let t = translate(module)?;
    let roots = t.roots();
    let kinds: Vec<Kind> = roots.iter().map(|&r| t.graph.node(r).kind).collect();
    let mut report = Report { trials: trials as usize, stats: t.stats, live_nodes: t.graph.live(&roots).len(), ..Report::default() };
    for seed in 0.. {
        if report.compared as u64 == trials || report.set_aside as u64 == trials * MAX_SET_ASIDE {
            break;
        }
        let want = interpret(module, &mut RandomInputs { seed })?;
        let got = t.graph.evaluate(&roots, &mut RandomInputs { seed });
        match compare(&kinds, &got, &want, tolerance) {
            Err(_) if want.out_of_range > 0 => report.set_aside += 1,
            Err(how) => {
                report.compared += 1;
                report.mismatches.push(format!("seed {seed}: {how}"));
            }
            Ok(error) => {
                report.compared += 1;
                report.discarded += want.discarded as usize;
                report.worst_error = report.worst_error.max(error);
            }
        }
    }
    Ok(report)
}
