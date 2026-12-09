//! Audit the old Hair compatibility graph's single-pass and runtime-input gates.
//! Gate 1: instance opacity in target-one alpha (`main`). Gate 2: with the
//! owner-supplied lab opacity (WOR-1069) folded, the runtime inputs left at
//! each cap module's lit cut (`complete_inputs`). `--boundary` dumps one
//! module's cut. Reads an explicit game archive; emits metadata and
//! dependencies, never decoded game source. Neither writes graphs nor
//! enables a route.

use std::{cell::RefCell, collections::{BTreeMap, BTreeSet}};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use starbreaker_p4k::MappedP4k;
use starbreaker_shadercache::{EXT_PAK, GenMasks, ShaderPak, Stage, cfxb, hlsl, read_pak_entries};
use starbreaker_shadercache::defaults::{source_flags, texture_sources};
use starbreaker_shadergraph::{Module, cut, translate_lit};
use starbreaker_shadergraph::graph::Kind;
use starbreaker_shadergraph::variant::{Binding, Live, Unpack, specialize};

const INSTANCE_OPACITY: &str = "cbInstanceBuffer.InstanceBuffer[*].forwardInstData.opacity";
const SOFT_INTERSECTION: &str = "PER_MATERIAL.SoftIntersection";

/// Fold only an actual material's supplied SoftIntersection. All other inputs
/// remain external for this dependency audit; none acquire a guessed value.
/// `opacity` is the owner-supplied lab input of WOR-1069 (not game data, not
/// an engine rule); `None` keeps the instance field missing.
struct SuppliedSoftIntersection { soft: f32, require_instance_opacity: bool, opacity: Option<f32> }
impl Binding for SuppliedSoftIntersection {
    fn external(&self, leaf: &str) -> bool { !self.require_instance_opacity || leaf != INSTANCE_OPACITY }
    fn constant(&self, leaf: &str) -> Option<f32> {
        if leaf == SOFT_INTERSECTION { return Some(self.soft) }
        if leaf == INSTANCE_OPACITY { return self.opacity }
        None
    }
    fn value(&self, _: Kind, _: &str) -> Option<u32> { None }
    fn live(&self, leaf: &str, _: Option<(u32, u32)>, _: Unpack) -> Result<Live, String> {
        Err(format!("no supplied value for {leaf}; the dependency audit creates no material inputs"))
    }
    fn constant_texture(&self, _: &str) -> Option<[f32; 4]> { None }
}

/// The expression of `n`, `depth` levels deep (graph operations, not source).
fn expr(g: &starbreaker_shadergraph::graph::Graph, n: u32, depth: usize) -> String {
    use starbreaker_shadergraph::graph::Op;
    match &g.node(n).op {
        Op::Const(b) => return format!("{}", f32::from_bits(*b)),
        Op::Leaf(name) => return name.clone(),
        _ if depth == 0 => return format!("n{n}"),
        _ => {}
    }
    let args: Vec<String> = g.node(n).args.iter().map(|&a| expr(g, a, depth - 1)).collect();
    format!("{:?}({})", g.node(n).op, args.join(", "))
}

/// Light-free sources of `n`, without shadow/light noise.
fn short(g: &starbreaker_shadergraph::graph::Graph, w: &BTreeMap<u32, u32>, n: u32) -> String {
    cut::sources(g, w, n).into_iter().filter(|s| !s.starts_with("ForwardShadows")).collect::<Vec<_>>().join(" ")
}

/// Print the linear light split and the cut boundary of one cached HairPS
/// module (graph operations and resource names only).
fn dump_boundary(pak: &ShaderPak, module: &str) -> Result<(), Box<dyn std::error::Error>> {
    let perm = pak.family("Hair").find(|p| p.stage == Stage::Pixel && p.path.contains(module)).ok_or("module not found")?;
    let light: Value = serde_json::from_str(include_str!("../data/HairPBR.json"))?;
    let rule: starbreaker_shadergraph::light::LightRule = serde_json::from_value(json!({"sources": light["lit"]["light"]}))?;
    let mut t = translate_lit(&Module::parse(&pak.read_spirv(perm)?)?, &rule)?;
    let first = t.outputs.iter().find(|(n, _)| n.rsplit('.').next().is_some_and(|s| s.eq_ignore_ascii_case("SV_Target0")))
        .map(|(_, v)| [v[0], v[1], v[2]]).ok_or("no target 0")?;
    let lit = cut::lit_mask(&t.graph, &rule);
    let parts = cut::split(&mut t.graph, &lit, &first);
    println!("module {}", perm.path);
    for (c, part) in parts.iter().enumerate() {
        println!("== colour {c}: {} terms; rest <- {}", part.terms.len(), short(&t.graph, &t.witness, part.rest));
        for (&term, &k) in &part.terms {
            println!("   term n{term} <- {}\n      coef = {}", short(&t.graph, &t.witness, term), expr(&t.graph, k, 5));
        }
    }
    println!("== boundary");
    let boundary = cut::boundary(&t.graph, &lit, &t.witness, &first);
    for &b in &boundary {
        println!("   n{b} <- {}\n      = {}", short(&t.graph, &t.witness, b), expr(&t.graph, b, 4));
    }
    // Lit users of the material-only boundary values (the lobe exponents and
    // colours): where the light model reads them.
    println!("== lit users of material-only boundary values");
    for &b in &boundary {
        let s = cut::sources(&t.graph, &t.witness, b);
        if !s.iter().all(|x| x.starts_with("PER_MATERIAL.")) { continue }
        for u in (0..t.graph.len() as u32).filter(|&u| t.graph.node(u).args.contains(&b) && lit[u as usize]) {
            println!("   n{b} used by n{u} = {}", expr(&t.graph, u, 3));
        }
    }
    Ok(())
}

/// The two-lobe hair cut (`tidy::hair::cut`) of one cached HairPS module,
/// with the hair roles of the compatibility table. Prints the role nodes and the
/// sources of each cut value (names only).
fn dump_cut(pak: &ShaderPak, module: &str) -> Result<(), Box<dyn std::error::Error>> {
    let perm = pak.family("Hair").find(|p| p.stage == Stage::Pixel && p.path.contains(module)).ok_or("module not found")?;
    let table: Value = serde_json::from_str(include_str!("../data/Hair.json"))?;
    let rule: starbreaker_shadergraph::light::LightRule = serde_json::from_value(json!({"sources": table["lit"]["light"]}))?;
    let roles: starbreaker_shadergraph::tidy::hair::HairRoles = serde_json::from_value(table["lit"]["roles"]["hair"].clone())?;
    let mut t = translate_lit(&Module::parse(&pak.read_spirv(perm)?)?, &rule)?;
    let first = t.outputs.iter().find(|(n, _)| n.rsplit('.').next().is_some_and(|s| s.eq_ignore_ascii_case("SV_Target0")))
        .map(|(_, v)| [v[0], v[1], v[2]]).ok_or("no target 0")?;
    let witness = std::mem::take(&mut t.witness);
    let c = starbreaker_shadergraph::tidy::hair::cut(&mut t.graph, &rule, &witness, &BTreeMap::new(), &roles, first)?;
    let none = BTreeMap::new();
    let show = |name: &str, nodes: &[u32]| {
        for &n in nodes { println!("{name:>22} n{n} <- {}", cut::sources(&t.graph, &none, n).into_iter().collect::<Vec<_>>().join(" ")) }
    };
    println!("module {}", perm.path);
    show("normal", &c.normal);
    for i in 0..2 {
        show(&format!("tangent {i}"), &c.tangent[i]);
        show(&format!("exponent {i}"), &[c.exponent[i]]);
        show(&format!("colour {i}"), &c.colour[i]);
    }
    show("albedo", &c.albedo);
    show("rest", &c.rest);
    Ok(())
}

fn assignment<'a>(text: &'a str, key: &str) -> Result<&'a str, Box<dyn std::error::Error>> {
    let marker = format!("{key} = ");
    let (_, tail) = text.split_once(&marker).ok_or_else(|| format!("missing pass state {key}"))?;
    Ok(tail.split_once(';').ok_or("unterminated pass state")?.0.trim())
}

/// The lab opacity of WOR-1069: supplied by the owner for the witness only.
const LAB_OPACITY: f32 = 1.0;

/// The inputs of one cap module after the light cut, with SoftIntersection
/// and the supplied lab opacity folded. `runtime_inputs` are the colour
/// boundary's sources that are neither light, mesh interpolators, material
/// constants nor the four material textures: scene/instance state that a lab
/// state or a verified engine rule must supply. A specialisation refusal is
/// reported, not hidden.
fn complete_inputs(t: &mut starbreaker_shadergraph::Translation, rule: &starbreaker_shadergraph::light::LightRule, soft: f32) -> Result<Value, Box<dyn std::error::Error>> {
    let target = |sem: &str| t.outputs.iter().find(|(n, _)| n.rsplit('.').next().is_some_and(|s| s.eq_ignore_ascii_case(sem))).map(|(_, v)| v.clone());
    let colour = target("SV_Target0").ok_or("target zero absent")?;
    let alpha = *target("SV_Target1").ok_or("target one absent")?.get(3).ok_or("target-one alpha absent")?;
    // The light cut runs first, as on the export route; only the boundary
    // (the per-pixel surface values) and the alpha are specialised.
    let witness = t.witness.clone();
    let g = &mut t.graph;
    let lit = cut::lit_mask(g, rule);
    let rgb = [colour[0], colour[1], colour[2]];
    let parts = cut::split(g, &lit, &rgb);
    let lit = cut::lit_mask(g, rule);
    let mut roots = cut::boundary(g, &lit, &witness, &rgb);
    let n = roots.len();
    // Runtime (non-surface, non-light) inputs of the cut: what a lab state
    // or a verified engine rule would have to supply before binding.
    let surface = |s: &str| s.starts_with("in.var.") || s.starts_with("PER_MATERIAL.")
        || ["tex:diffuseMap", "tex:normalMap", "tex:specularMap", "tex:DirectionMap"].contains(&s);
    let runtime: BTreeSet<String> = roots.iter().flat_map(|&b| cut::sources(g, &witness, b))
        .filter(|s| !surface(s)).collect();
    roots.extend(parts.iter().map(|p| p.rest));
    roots.push(alpha);
    let v = match specialize(g, &roots, &SuppliedSoftIntersection { soft, require_instance_opacity: false, opacity: Some(LAB_OPACITY) }) {
        Ok(v) => v,
        Err(e) => return Ok(json!({"runtime_inputs": runtime, "first_refusal": e.to_string()})),
    };
    let none = BTreeMap::new();
    let boundary: Vec<_> = (0..n).map(|i| json!({"node": roots[i], "op": format!("{:?}", v.graph.node(v.roots[i]).op), "sources": cut::sources(&v.graph, &none, v.roots[i])})).collect();
    let rest: Vec<_> = parts.iter().enumerate().map(|(i, p)| json!({"terms": p.terms.len(), "rest_sources": cut::sources(&v.graph, &none, v.roots[n + i])})).collect();
    let alpha = v.roots[n + parts.len()];
    Ok(json!({
        "runtime_inputs": runtime,
        "supplied": {"forwardInstData.opacity": LAB_OPACITY, "provenance": "owner-supplied lab input (WOR-1069), not game data or an engine rule", "SoftIntersection": soft},
        "colour_linear_split": rest, "colour_lit_boundary": boundary,
        "alpha_sources": cut::sources(&v.graph, &none, alpha),
        "live": v.live.keys().collect::<Vec<_>>(), "folded": v.folded, "structural": v.structural,
    }))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let (path, boundary_of) = match args.as_slice() {
        [path] => (path, None),
        [path, flag, module] if flag == "--boundary" || flag == "--cut" => (path, Some((flag.clone(), module.clone()))),
        _ => return Err("hair_compat_gate <Data.p4k> [--boundary|--cut <cache entry substring>]".into()),
    };
    let p4k = MappedP4k::open(path)?;
    let pak = ShaderPak::open_in_mapped(&p4k)?;
    if let Some((flag, module)) = boundary_of {
        return if flag == "--cut" { dump_cut(&pak, &module) } else { dump_boundary(&pak, &module) };
    }
    let ext = read_pak_entries(path, EXT_PAK)?;
    let texts: Vec<_> = ext.iter().map(|(n, b)| (n.as_str(), String::from_utf8_lossy(b))).collect();
    let masks = GenMasks::from_ext_files(texts.iter().map(|(n, s)| (*n, s.as_ref())));
    let gl = masks.family("Hair").ok_or("Hair flags absent")?;
    let rt = masks.family("RunTime").ok_or("RunTime flags absent")?;
    let cap = gl.bit("HAIR_CAP").ok_or("HAIR_CAP absent")?;
    let cache = RefCell::new(BTreeMap::<String, String>::new());
    let read = |stem: &str| {
        if let Some(s) = cache.borrow().get(stem) { return Some(s.clone()) }
        // Includes must resolve to .cfib: Common.cfxb is a separate effect
        // from common.cfib. A missing/ambiguous include stays an error.
        let ext = if stem == "Hair" { "cfxb" } else { "cfib" };
        let fits: Vec<_> = pak.shader_bins().filter(|s| s.eq_ignore_ascii_case(stem) && pak.shader_bin_ext(s) == Some(ext)).collect();
        let [name] = fits.as_slice() else { return None };
        let s = hlsl::decode(&cfxb::parse(&pak.read_shader_bin(name).ok()?).ok()?).ok()?;
        cache.borrow_mut().insert(stem.to_owned(), s.clone());
        Some(s)
    };
    let hair_source = read("Hair").ok_or("Hair source absent")?;
    let general = hair_source.split_once("technique General").ok_or("General technique absent")?.1;
    let cap_branch = general.split_once("#if %HAIR_CAP").ok_or("cap branch absent")?.1
        .split_once("#elif %UNSORTED").ok_or("unsorted branch absent")?.0;
    let pass: BTreeMap<_, _> = ["VertexShader", "PixelShader", "AlphaBlendEnable", "SrcBlend", "DestBlend", "IgnoreMaterialState"]
        .into_iter().map(|key| assignment(cap_branch, key).map(|value| (key, value))).collect::<Result<_, _>>()?;
    if pass["SrcBlend"] != "SRC1_ALPHA" || pass["DestBlend"] != "ONE_MINUS_SRC1_ALPHA"
        || pass["AlphaBlendEnable"] != "true" || pass["IgnoreMaterialState"] != "true" {
        return Err("the cap pass no longer has the audited source-one-alpha blend".into());
    }
    let entry = pass["PixelShader"].split_whitespace().next().ok_or("pixel entry absent")?;
    let used = pak.family("Hair").filter(|p| p.stage == Stage::Pixel).fold(0, |all, p| all | p.masks.gl.unwrap_or(0));
    let mut counts = BTreeMap::<String, usize>::new();
    let mut unreadable = Vec::new();
    let mut representative = None;
    let mut texture_cache = BTreeMap::new();
    let mut flag_cache = BTreeMap::new();
    for e in p4k.entries().iter().filter(|e| e.name.to_ascii_lowercase().ends_with(".mtl")) {
        *counts.entry("material_files".into()).or_default() += 1;
        let Some(mtl) = starbreaker_3d::shader_graph::load_material_file(&p4k, &e.name) else {
            unreadable.push(&e.name);
            continue;
        };
        for sub in mtl.materials.iter().filter(|s| s.shader == "Hair") {
            *counts.entry("hair_rows".into()).or_default() += 1;
            let mut flags: BTreeSet<_> = sub.decoded_string_gen_mask().tokens.into_iter().collect();
            if !texture_cache.contains_key(&flags) {
                texture_cache.insert(flags.clone(), texture_sources("Hair", &read, &flags)?);
            }
            let textures = &texture_cache[&flags];
            for dependency in gl.dependencies() {
                // These are the shader slot semantics, not image defaults.
                let slots: BTreeSet<_> = textures.iter().filter(|(_, tex)| **tex == dependency.texture)
                    .map(|(name, _)| match name.as_str() {
                        "normalMap" => Ok("TexSlot2"), "DirectionMap" => Ok("TexSlot6"),
                        _ => Err(format!("unproved dependency slot for {name}")),
                    }).collect::<Result<_, _>>()?;
                let [slot] = slots.into_iter().collect::<Vec<_>>()[..] else { return Err("ambiguous dependency slot".into()) };
                let has = sub.texture_slots.iter().any(|t| t.slot == slot && !t.path.trim().is_empty());
                if dependency.set && has { flags.insert(dependency.flag.clone()); }
                if !dependency.set && !has { flags.remove(&dependency.flag); }
            }
            if !flag_cache.contains_key(&flags) {
                flag_cache.insert(flags.clone(), source_flags("Hair", &read, &flags)?);
            }
            let flags = &flag_cache[&flags];
            let category = if flags.contains("HAIR_CAP") { "cap_rows" }
                else if flags.contains("UNSORTED") { "unsorted_rows" } else { "sorted_rows" };
            *counts.entry(category.into()).or_default() += 1;
            if category != "cap_rows" { continue }
            let (mask, _) = gl.mask_for(&flags.iter().cloned().collect::<Vec<_>>());
            let key = mask & used;
            let has_cached = pak.family("Hair").any(|p| p.stage == Stage::Pixel && p.entry == entry && p.masks.gl == Some(key));
            *counts.entry(if has_cached { "cap_rows_with_cached_entry" } else { "cap_rows_without_cached_entry" }.into()).or_default() += 1;
            let soft = sub.public_params.iter().find(|p| p.name == "SoftIntersection").map(|p| p.value.parse::<f32>()).transpose()?;
            let slots: BTreeSet<_> = sub.texture_slots.iter().filter(|t| !t.path.trim().is_empty()).map(|t| t.slot.as_str()).collect();
            if representative.is_none() && has_cached && soft == Some(0.0)
                && ["TexSlot1", "TexSlot2", "TexSlot4", "TexSlot6"].iter().all(|s| slots.contains(s)) {
                representative = Some((key, soft.ok_or("missing supplied SoftIntersection")?, json!({
                    "material_file": e.name, "submaterial": sub.name, "flags": flags,
                    "pixel_generation_key": format!("{key:x}"), "soft_intersection": soft,
                    "note": "authored slot presence only; not a complete material/input proof",
                })));
            }
        }
    }
    let (representative_key, soft, representative) = representative.ok_or("no cap witness with authored zero SoftIntersection and all four slots")?;
    let light: Value = serde_json::from_str(include_str!("../data/HairPBR.json"))?;
    let rule = serde_json::from_value(json!({"sources": light["lit"]["light"]}))?;
    let mut modules = Vec::new();
    for perm in pak.family("Hair").filter(|p| p.stage == Stage::Pixel && p.entry == entry && p.masks.gl.is_some_and(|g| g & cap != 0)) {
        let bytes = pak.read_spirv(perm)?;
        let mut t = translate_lit(&Module::parse(&bytes)?, &rule)?;
        let alpha = t.outputs.iter().find(|(n, _)| n.rsplit('.').next().is_some_and(|s| s.eq_ignore_ascii_case("SV_Target1")))
            .and_then(|(_, v)| v.get(3)).copied().ok_or("target-one alpha absent")?;
        let v = specialize(&t.graph, &[alpha], &SuppliedSoftIntersection { soft, require_instance_opacity: false, opacity: None })?;
        let sources = cut::sources(&v.graph, &BTreeMap::new(), v.roots[0]);
        if !sources.contains(INSTANCE_OPACITY) { return Err(format!("{} lacks the expected runtime opacity dependency", perm.path).into()) }
        if sources.contains("tex:sceneDepthMap") { return Err("zero SoftIntersection did not remove the depth dependency".into()) }
        let refusal = specialize(&v.graph, &v.roots, &SuppliedSoftIntersection { soft, require_instance_opacity: true, opacity: None })
            .err().ok_or("missing instance opacity unexpectedly specialised")?.to_string();
        if !refusal.contains(INSTANCE_OPACITY) { return Err(format!("unexpected input gate refusal: {refusal}").into()) }
        // Every cap module, not only the witness key: the remaining inputs
        // must hold for the whole single-pass candidate set.
        let witness_inputs = Some(complete_inputs(&mut t, &rule, soft).unwrap_or_else(|e| json!({"error": e.to_string()})));
        modules.push(json!({
            "inputs_with_supplied_lab_opacity": witness_inputs,
            "cache_entry": perm.path, "spirv_sha256": Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect::<String>(),
            "generation_flags": gl.names(perm.masks.gl.ok_or("missing generation mask")?),
            "runtime_flags": rt.names(perm.masks.rt.ok_or("missing runtime mask")?),
            "matches_representative_generation_key": perm.masks.gl == Some(representative_key),
            "target_one_alpha_sources_after_supplied_soft_intersection": sources,
            "refusal_without_instance_state": refusal,
        }));
    }
    if modules.is_empty() { return Err("no cap module audited".into()) }
    println!("{}", serde_json::to_string_pretty(&json!({
        "counts": counts, "unreadable_materials": unreadable, "cap_pass_from_source": pass,
        "representative": representative, "modules": modules,
        "required_unsupplied_input": INSTANCE_OPACITY,
        "scope": "dependency gate only; no graph, compatibility coverage or complete input claim",
    }))?);
    Ok(())
}
