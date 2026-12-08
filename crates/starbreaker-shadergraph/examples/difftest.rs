//! Difference test on the user's own game data: every G-buffer pixel shader
//! of one family, translated graph against reference interpreter.
//!
//! ```text
//! cargo run -p starbreaker-shadergraph --example difftest -- <Data.p4k> \
//!     [--family HardSurface] [--entry <entry point>] [--mtl <material file inside the p4k>] \
//!     [--trials 40] [--tolerance 0] [--list]
//! ```
//!
//! The G-buffer pass of a family is its pixel entry point with `ZPassPS` in
//! the name (`HardSurfaceZPassPS`, `IlluminationZPassPS`, `ZPassPS`, ...).
//! `--entry` selects one entry point by its full name.
//!
//! Without `--mtl`: every permutation of that pass in the shader cache.
//! With `--mtl`: for each submaterial of that family, the permutations with
//! the best generation-mask fit (all their runtime variants).
//!
//! Both sides compute in 32-bit floats in the same order, so the default
//! tolerance is 0: every output must be bit-equal (or NaN on both sides).
//!
//! Cache entries with the same SPIR-V are one shader. Each shader is one of: equal, different, not supported (the
//! translator or the interpreter refused it, with the reason), or error. The
//! exit code is 1 if a shader is different or an error. A trial is set aside,
//! and another seed takes its place, when the two sides differ after the
//! shader read an array element that is out of range: that result is not defined. `--list` prints one
//! line for each shader. Nothing is written to disk.

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::sync::Mutex;

use starbreaker_p4k::MappedP4k;
use starbreaker_shadercache::{EXT_PAK, GenMasks, Permutation, ShaderPak, Stage, read_pak_entries};
use starbreaker_shadergraph::difftest::{Report, check};
use starbreaker_shadergraph::{Error as GraphError, Module};

enum Verdict {
    Equal(Report),
    Different(Report),
    NotSupported(String),
    Error(String),
}

fn judge(spirv: &[u8], trials: u64, tolerance: f32) -> Verdict {
    let report = match Module::parse(spirv).and_then(|m| check(&m, trials, tolerance)) {
        Ok(r) => r,
        Err(GraphError::Unsupported(why)) => return Verdict::NotSupported(why),
        Err(e) => return Verdict::Error(e.to_string()),
    };
    if !report.mismatches.is_empty() {
        Verdict::Different(report)
    } else if !report.equal() {
        Verdict::Error(format!(
            "only {} of {} trials were compared ({} set aside)",
            report.compared, report.trials, report.set_aside
        ))
    } else {
        Verdict::Equal(report)
    }
}

/// The permutations that the submaterials of `mtl_path` select: best
/// generation-mask fit, then every runtime variant with that mask.
fn for_material<'a>(
    pak: &'a ShaderPak,
    p4k_path: &str,
    mtl_path: &str,
    family: &str,
    in_pass: &dyn Fn(&Permutation) -> bool,
) -> Result<Vec<&'a Permutation>, Box<dyn Error>> {
    let p4k = MappedP4k::open(p4k_path)?;
    let mtl = starbreaker_3d::mtl::parse_mtl(&p4k.read_file(mtl_path)?)?;
    let ext = read_pak_entries(p4k_path, EXT_PAK)?;
    let ext_files: Vec<(String, String)> =
        ext.iter().map(|(n, d)| (n.clone(), String::from_utf8_lossy(d).into_owned())).collect();
    let masks = GenMasks::from_ext_files(ext_files.iter().map(|(n, t)| (n.as_str(), t.as_str())));
    let genmask = masks.family(family).ok_or("no .ext file for this family")?;
    let all: Vec<&Permutation> = pak.permutations().iter().filter(|p| in_pass(p)).collect();
    let mut out = Vec::new();
    for sub in mtl.materials.iter().filter(|s| s.shader_family().as_str() == family) {
        let (want, _) = genmask.mask_for(&sub.decoded_string_gen_mask().tokens);
        let fit = |p: &Permutation| {
            let gl = p.masks.gl.unwrap_or(0);
            ((want & !gl).count_ones(), (gl & !want).count_ones(), p.masks.rt, p.masks.mdv)
        };
        let Some(best) = all.iter().copied().min_by_key(|p| fit(p)) else { continue };
        out.extend(all.iter().filter(|p| p.masks.gl == best.masks.gl));
    }
    Ok(out)
}

fn main() -> Result<(), Box<dyn Error>> {
    let usage = "usage: difftest <Data.p4k> [--family <name>] [--entry <name>] [--mtl <path>] [--trials <n>] [--tolerance <t>] [--list]";
    let mut args = std::env::args().skip(1);
    let p4k_path = args.next().ok_or(usage)?;
    let (mut family, mut mtl, mut trials, mut list) = ("HardSurface".to_owned(), None, 40u64, false);
    let mut tolerance = 0.0f32;
    let mut entry: Option<String> = None;
    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--family" => family = args.next().ok_or(usage)?,
            "--entry" => entry = Some(args.next().ok_or(usage)?),
            "--mtl" => mtl = Some(args.next().ok_or(usage)?),
            "--trials" => trials = args.next().ok_or(usage)?.parse()?,
            "--tolerance" => tolerance = args.next().ok_or(usage)?.parse()?,
            "--list" => list = true,
            _ => return Err(usage.into()),
        }
    }
    let pak = ShaderPak::open_in_p4k(&p4k_path)?;
    let in_pass = |p: &Permutation| {
        let wanted = entry.as_ref().map_or(p.entry.contains("ZPassPS"), |e| p.entry == *e);
        p.shader == family && p.stage == Stage::Pixel && wanted
    };
    let selected: Vec<&Permutation> = match &mtl {
        Some(path) => for_material(&pak, &p4k_path, path, &family, &in_pass)?,
        None => pak.permutations().iter().filter(|p| in_pass(p)).collect(),
    };
    let entries: BTreeSet<&str> = selected.iter().map(|p| p.entry.as_str()).collect();
    let entry = format!("{family} {}", entries.into_iter().collect::<Vec<_>>().join(", "));
    // Many cache entries hold the same SPIR-V: one shader for each distinct content.
    let paths: BTreeSet<&str> = selected.iter().map(|p| p.path.as_str()).collect();
    let mut work: BTreeMap<Vec<u8>, &str> = BTreeMap::new();
    for perm in paths.iter().filter_map(|path| selected.iter().find(|p| p.path == *path)) {
        work.entry(pak.read_spirv(perm)?).or_insert(perm.path.as_str());
    }
    let work: Vec<(&Vec<u8>, &str)> = work.iter().map(|(spirv, path)| (spirv, *path)).collect();
    println!(
        "{} distinct shaders of {entry} ({} cache entries), {trials} trials each, tolerance {tolerance}",
        work.len(),
        paths.len()
    );

    // The translator recurses once for each nested construct: give it room.
    let next = Mutex::new(0usize);
    let verdicts = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..std::thread::available_parallelism().map_or(4, |n| n.get()) {
            let worker = || loop {
                let i = {
                    let mut n = next.lock().unwrap();
                    *n += 1;
                    *n - 1
                };
                let Some((spirv, path)) = work.get(i) else { break };
                verdicts.lock().unwrap().push((*path, judge(spirv, trials, tolerance)));
            };
            std::thread::Builder::new().stack_size(256 << 20).spawn_scoped(scope, worker).expect("worker thread");
        }
    });
    let mut verdicts = verdicts.into_inner().unwrap();
    verdicts.sort_by_key(|(path, _)| *path);

    let (mut equal, mut different, mut errors) = (0, 0, 0);
    let mut reasons: BTreeMap<&str, usize> = BTreeMap::new();
    let (mut worst, mut loops, mut set_aside, mut fewest) = (0.0f32, BTreeMap::new(), 0, usize::MAX);
    for (path, verdict) in &verdicts {
        match verdict {
            Verdict::Equal(r) => {
                equal += 1;
                worst = worst.max(r.worst_error);
                set_aside += r.set_aside;
                fewest = fewest.min(r.compared);
                *loops.entry((r.stats.loops, r.stats.iterations)).or_insert(0usize) += 1;
                if list {
                    println!(
                        "equal      {path}: {} compared, {} discarded, {} set aside, {} nodes",
                        r.compared, r.discarded, r.set_aside, r.live_nodes
                    );
                }
            }
            Verdict::Different(r) => {
                different += 1;
                println!("DIFFERENT  {path}: {} of {} trials; {}", r.mismatches.len(), r.compared, r.mismatches[0]);
            }
            Verdict::NotSupported(why) => {
                *reasons.entry(why).or_insert(0) += 1;
                if list {
                    println!("not supp.  {path}: {why}");
                }
            }
            Verdict::Error(why) => {
                errors += 1;
                println!("ERROR      {path}: {why}");
            }
        }
    }
    let not_supported: usize = reasons.values().sum();
    println!("equal {equal}, different {different}, not supported {not_supported}, error {errors}");
    println!("equal shaders: worst relative error {worst:e}, fewest trials compared {fewest}");
    println!("trials set aside (different after a read of an array element that is out of range): {set_aside}");
    for (why, n) in &reasons {
        println!("  not supported, {n}: {why}");
    }
    for ((n, iterations), files) in &loops {
        println!("  {files} equal shaders with {n} loops, {iterations} iterations");
    }
    std::process::exit((different + errors > 0) as i32);
}
