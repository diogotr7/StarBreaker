//! Select and translate a main-view technique, including an alpha-only pass
//! followed by additive colour. Each module keeps its own vertex bindings,
//! material probe assumptions and cache identity.

use sha2::{Digest, Sha256};
use starbreaker_shadergraph::binding::Pass;
use starbreaker_shadergraph::graph::ScalarOp;
use starbreaker_shadergraph::vertex::Component;

use super::*;

#[cfg(test)]
#[path = "passes_tests.rs"]
mod regression_tests;
#[cfg(test)]
#[path = "probe_audit.rs"]
mod probe_audit;

/// The shader modules and combined blend of a selected technique.
pub(super) struct Selected {
    pub colour: Arc<select::Compiled>,
    pub alpha: Option<Arc<select::Compiled>>,
    pub blend: Option<Blend>,
    pub vertex_entry: Option<String>,
    pub hash: String,
}

/// Pixel inputs and material assumptions for one compiled entry.
pub(super) struct Pixel {
    pub compiled: Arc<select::Compiled>,
    pub mesh: Arc<MeshBinding>,
    pub assumed: Arc<MeshAssumed>,
    pub vertex_entry: Option<String>,
    /// The pixel input leaves that a geometry shader makes for each triangle
    /// (`select::ShaderSource::per_triangle_leaves`). They are not in `mesh`:
    /// the graph has no input for them (WOR-1122).
    pub per_triangle: Arc<BTreeSet<String>>,
    /// The pixel input leaves that a vertex shader reads from textures, with
    /// those textures (`Component::VertexTexture`, WOR-1335). They are not in
    /// `mesh`: the engine binds the textures at run time. A leaf that a rule of
    /// the table replaces is not here.
    pub vertex_textures: Arc<BTreeMap<String, Vec<String>>>,
}

/// Keep module-local interpolators apart while preserving the prefix used
/// by TableBinding to recognise unbound external inputs. Uniforms and image
/// resources are shared by both modules.
pub(super) fn alpha_leaf(prefix: &str, leaf: &str) -> String {
    for prefix in [prefix] {
        if let Some(rest) = leaf.strip_prefix(prefix) {
            return format!("{prefix}alpha_pass.{rest}");
        }
    }
    leaf.to_owned()
}

/// The ordered pair identity includes the composition operation. The one
/// module path keeps its historical hash. A change to either module changes
/// the pair identity and the translation and variant cache keys.
fn identity(colour: &str, alpha: Option<&str>) -> String {
    match alpha {
        None => colour.to_owned(),
        Some(alpha) => {
            let digest = Sha256::digest(format!("alpha-then-additive-v1\n{alpha}\n{colour}\n"));
            digest.iter().map(|b| format!("{b:02x}")).collect()
        }
    }
}

impl Shared {
    fn selected(&self, source: &select::ShaderSource, table: usize, sub: &SubMaterial) -> Result<Selected, String> {
        let (flags, glass_gate_off) = self.flags_with_glass_gate(source, table, sub);
        let table = &self.tables[table];
        let pass = table
            .pass(&flags, sub.is_additive(), sub.opacity)
            .ok_or_else(|| format!("the family {} has no pass for the flags of the material", table.family))?;
        // `selected`: the pass of the technique for the flags, which the
        // table can pick by a flag; a fallback pass is not
        // (`select::cache_key_flags`).
        let read = |pass: Pass, selected: bool| -> Result<Selected, select::EntryError> {
            let mut runtime = pass.runtime_flags;
            runtime.extend(table.alpha_test_flag.iter().filter(|_| sub.alpha_test > 0.0).cloned());
            let selector = pass.selector.as_deref().filter(|_| selected);
            let spirv = |entry: &str| source.spirv_selected(&table.family, entry, &flags, glass_gate_off, &runtime, selector);
            let colour = spirv(&pass.entry)?;
            let alpha = pass
                .alpha_entry
                .as_ref()
                .map(|entry| spirv(entry))
                .transpose()?;
            let hash = identity(&colour.hash, alpha.as_ref().map(|c| c.hash.as_str()));
            Ok(Selected {
                colour,
                alpha,
                hash,
                blend: pass.blend,
                vertex_entry: pass.vertex_entry.or_else(|| table.vertex_entry.clone()),
            })
        };
        let can_fallback = pass.blend.is_none() || table.gbuffer_entry.is_none();
        let selected = read(pass, true);
        // An absent preferred entry can select its documented main-view
        // representation. fallback_pass excludes flag-selected techniques;
        // their failure cannot silently select the default technique.
        // Read, flag and table errors keep their diagnostics and cannot
        // silently select a different technique.
        let missing_entry = matches!(selected, Err(select::EntryError::MissingEntry(_)));
        if missing_entry
            && can_fallback
            && let Some(pass) = table.fallback_pass(&flags, sub.is_additive(), sub.opacity)
            && let Ok(selected) = read(pass, false)
        {
            return Ok(selected);
        }
        selected.map_err(|e| e.to_string())
    }
}

/// Combine the alpha-only pass then the additive colour pass as
/// C + (1-A)*behind. A discard affects its own pass; the combined fragment
/// is discarded only if both passes discard it. Lit cut roots keep their
/// roles and scale only the colour coefficients and emission.
fn compose(mut colour: Translated, alpha: Translated, prefix: &str) -> Result<Translated, String> {
    if alpha.lit.is_some() || alpha.hair.is_some() || alpha.roots.len() != 5 {
        return Err("an alpha-only pass needs four unlit target values and discard".into());
    }
    if colour.hair.is_some() {
        return Err("a two-lobe hair pass has no alpha-only pass".into());
    }
    if alpha.roots[..3]
        .iter()
        .any(|&n| alpha.graph.const_bits(n) != Some(0.0f32.to_bits()))
    {
        return Err("the alpha-only pass writes nonzero colour".into());
    }
    let roots = colour
        .graph
        .import(&alpha.graph, &alpha.roots, |leaf| alpha_leaf(prefix, leaf));
    let zero = colour.graph.float(0.0);
    let alpha = colour.graph.select(roots[4], zero, roots[3]);
    let discard = *colour.roots.last().ok_or("a colour pass needs a discard root")?;
    let both = colour.graph.op(ScalarOp::LAnd, &[discard, roots[4]]);
    let n = colour.roots.len();
    let opacity = n - 2;
    let colour_start = if colour.lit.is_some() { 7 } else { 0 };
    let colour_end = if colour.lit.is_some() { opacity } else { 3 };
    for root in &mut colour.roots[colour_start..colour_end] {
        *root = colour.graph.select(discard, zero, *root);
    }
    colour.roots[opacity] = alpha;
    colour.roots[n - 1] = both;
    Ok(colour)
}

impl ShaderGraphs {
    /// The compiled pixel shaders (SHA-256 in hex, SPIR-V) that `sub` selects,
    /// the colour pass first, or the reason why it selects none. For the
    /// census (`shader_variants --families`), which keeps a refused shader.
    pub fn material_spirv(&self, p4k: &MappedP4k, sub: &SubMaterial) -> Result<Vec<(String, Vec<u8>)>, String> {
        let table = self.shared.table_in_cache(p4k, sub)?;
        let selected = self.shared.selected(self.shared.source(p4k)?, table, sub)?;
        let shaders = std::iter::once(&selected.colour).chain(selected.alpha.as_ref());
        Ok(shaders.map(|s| (s.hash.clone(), s.spirv.clone())).collect())
    }

    fn pixel(
        &mut self,
        table: usize,
        compiled: Arc<select::Compiled>,
        vertex_entry: Option<String>,
    ) -> Result<Pixel, String> {
        let key = (table, compiled.hash.clone(), compiled.gl, vertex_entry.clone());
        let binding = if let Some(known) = self.mesh.get(&key) {
            known.clone()
        } else {
            let start = std::time::Instant::now();
            let t = &self.shared.tables[table];
            let source = self.shared.opened()?;
            let binding = source
                .pixel_inputs(
                    &t.family,
                    vertex_entry.as_deref(),
                    t.domain_entry.as_deref(),
                    &t.vertex_instance,
                    select::MeshRule::of(t),
                    &compiled,
                )
                // A storage buffer that the engine fills at run time
                // (`runtime_buffers` of the table): a per-vertex value.
                .map_err(|e| super::missing_data::runtime_buffer(&e, &t.runtime_buffers).unwrap_or(e))
                .and_then(|(inputs, mut assumed)| {
                    let per_triangle = source.per_triangle_leaves(&t.family, &compiled)?;
                    let mut sources = t.pixel_sources(&inputs);
                    // What the vertex shader writes there is not what the
                    // pixel shader reads: the geometry shader replaces it.
                    for leaf in per_triangle.iter() {
                        assumed.remove(leaf);
                        for key in [leaf.clone(), format!("{leaf}*mesh"), format!("{leaf}*uniforms")] {
                            sources.remove(&key);
                        }
                    }
                    let vertex_textures: BTreeMap<String, Vec<String>> = inputs
                        .iter()
                        .filter_map(|(leaf, c)| match c {
                            Component::VertexTexture(read) if !t.replaces_input(leaf) && !sources.contains_key(leaf) => {
                                Some((leaf.clone(), read.clone()))
                            }
                            _ => None,
                        })
                        .collect();
                    Ok((Arc::new(sources), Arc::new(assumed), Arc::new(per_triangle), Arc::new(vertex_textures)))
                });
            self.vertex_elapsed += start.elapsed();
            self.mesh.insert(key, binding.clone());
            binding
        }?;
        Ok(Pixel {
            compiled,
            mesh: binding.0,
            assumed: binding.1,
            vertex_entry,
            per_triangle: binding.2,
            vertex_textures: binding.3,
        })
    }

    pub(super) fn prepare(&mut self, table: usize, sub: &SubMaterial) -> Result<Prepared, String> {
        let selected = self.shared.selected(self.shared.opened()?, table, sub)?;
        let pixel = self.pixel(table, selected.colour.clone(), selected.vertex_entry.clone())?;
        let alpha = selected
            .alpha
            .as_ref()
            .map(|c| self.pixel(table, c.clone(), selected.vertex_entry.clone()))
            .transpose()?;
        let flags = self.shared.flags(self.shared.opened()?, table, sub);
        let lit = self.shared.tables[table]
            .lit
            .as_ref()
            .filter(|r| selected.blend.is_some() && r.lights(&flags));
        let roles = lit.map(|_| format!("{:?} {:?}", pixel.mesh, alpha.as_ref().map(|a| &a.mesh)));
        let loop_counts = self.shared.loop_counts(self.shared.opened()?, table, sub);
        let key = (table, selected.hash.clone(), selected.blend, roles, loop_counts.clone());
        let translated = self
            .translated
            .entry(key)
            .or_insert_with(|| {
                Arc::new((|| {
                    let colour = translate_spirv(
                        &selected.colour.spirv,
                        selected.blend,
                        lit.map(|r| (r, pixel.mesh.as_ref())),
                        &loop_counts,
                    )?;
                    match &selected.alpha {
                        Some(alpha) => compose(
                            colour,
                            translate_spirv(&alpha.spirv, Some(Blend::Premultiplied), None, &loop_counts)?,
                            &self.shared.tables[table].stage_input_prefix,
                        ),
                        None => Ok(colour),
                    }
                })())
            })
            .clone();
        Ok(Prepared {
            table,
            selected,
            pixel,
            alpha,
            translated,
            loop_counts,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_modules_and_their_order_define_the_identity() {
        assert_eq!(identity("colour", None), "colour");
        assert_ne!(identity("colour", Some("alpha")), identity("colour2", Some("alpha")));
        assert_ne!(identity("colour", Some("alpha")), identity("colour", Some("alpha2")));
        assert_ne!(identity("colour", Some("alpha")), identity("alpha", Some("colour")));
    }

    #[test]
    fn system_builtins_keep_the_view_binding_shared_by_both_passes() {
        assert_eq!(alpha_leaf("in.var.", "builtin.15.x"), "builtin.15.x");
        assert_eq!(
            alpha_leaf("in.var.", "in.var.TEXCOORD0.x"),
            "in.var.alpha_pass.TEXCOORD0.x"
        );
    }

    #[test]
    fn each_pass_keeps_its_own_discard() {
        for colour_discard in [false, true] {
            for alpha_discard in [false, true] {
                let mut c = Graph::new();
                let rgb = c.float(0.375); // Synthetic premultiplied test colour.
                let z = c.float(0.0);
                let d = c.boolean(colour_discard);
                let mut a = Graph::new();
                let az = a.float(0.0);
                let opacity = a.float(0.625); // Synthetic test opacity.
                let ad = a.boolean(alpha_discard);
                let t = compose(
                    Translated {
                        graph: c,
                        roots: vec![rgb, rgb, rgb, z, d],
                        lit: None,
                        hair: None,
                    },
                    Translated {
                        graph: a,
                        roots: vec![az, az, az, opacity, ad],
                        lit: None,
                        hair: None,
                    },
                    "in.",
                )
                .unwrap();
                assert_eq!(
                    t.graph.const_bits(t.roots[0]),
                    Some(if colour_discard { 0.0f32 } else { 0.375 }.to_bits())
                );
                assert_eq!(
                    t.graph.const_bits(t.roots[3]),
                    Some(if alpha_discard { 0.0f32 } else { 0.625 }.to_bits())
                );
                assert_eq!(
                    t.graph.const_bits(t.roots[4]),
                    Some(u32::from(colour_discard && alpha_discard))
                );
            }
        }
    }

    /// A LIVE two-pass shader is checked against two independent interpreter
    /// executions and the engine blend equations, before material binding.
    #[test]
    fn the_compiled_pair_matches_the_two_spirv_passes() {
        use starbreaker_shadergraph::difftest::RandomInputs;
        use starbreaker_shadergraph::graph::{Inputs, TexRead};
        use starbreaker_shadergraph::interp::interpret;
        let path = std::env::var_os("STARBREAKER_TEST_P4K")
            .map(std::path::PathBuf::from)
            .or_else(|| starbreaker_common::discover::find_p4k().ok().map(|p| p.path));
        let Some(path) = path else { return };
        let p4k = MappedP4k::open(path).unwrap();
        let file = load_material_file(&p4k, "Materials/UI/Starmap/Asteroids/ui_sm_asteroids_1.mtl").unwrap();
        let sub = file.materials.iter().find(|s| s.shader == "UIMesh").unwrap();
        let mut graphs = ShaderGraphs::open(&p4k, None).unwrap();
        let table = graphs.shared.table(sub).unwrap();
        let p = graphs.prepare(table, sub).unwrap();
        let alpha = p.selected.alpha.as_ref().expect("General needs an alpha pass");
        assert_ne!(alpha.hash, p.selected.colour.hash);
        let alpha = Module::parse(&alpha.spirv).unwrap();
        let colour = Module::parse(&p.selected.colour.spirv).unwrap();
        let composed = p.translated.as_ref().as_ref().unwrap();
        struct Probe(u64);
        impl Inputs for Probe {
            fn leaf(&mut self, kind: Kind, name: &str) -> u32 {
                // Only zero indices/packed words, and synthetic finite float
                // probes. The alpha module has its own interpolator namespace.
                if kind != Kind::F {
                    return 0;
                }
                let name = name.replace("in.var.alpha_pass.", "in.var.");
                let bits = RandomInputs { seed: self.0 }.leaf(kind, &name);
                (0.25 + 0.5 * f32::from_bits(bits).abs().fract()).to_bits()
            }
            fn texture(&mut self, read: &TexRead, coords: &[f32], extra: Option<f32>) -> [f32; 4] {
                RandomInputs { seed: self.0 }.texture(read, coords, extra)
            }
        }
        let mut compared = 0;
        for seed in 0..64 {
            let a = interpret(&alpha, &mut Probe(seed)).unwrap();
            let c = interpret(&colour, &mut Probe(seed)).unwrap();
            if a.out_of_range != 0 || c.out_of_range != 0 {
                continue;
            }
            let mut av = Vec::new();
            let mut cv = Vec::new();
            a.outputs.values().for_each(|v| v.flatten(&mut av));
            c.outputs.values().for_each(|v| v.flatten(&mut cv));
            let got = composed.graph.evaluate(&composed.roots, &mut Probe(seed));
            let alpha = if a.discarded { 0.0 } else { f32::from_bits(av[3]) };
            for channel in 0..3 {
                let colour = if c.discarded { 0.0 } else { f32::from_bits(cv[channel]) };
                // Synthetic background; no game data value.
                let behind = 0.3125;
                let want = colour + (1.0 - alpha) * behind;
                let actual = f32::from_bits(got[channel]) + (1.0 - f32::from_bits(got[3])) * behind;
                assert!(
                    want == actual
                        || want.is_nan() && actual.is_nan()
                        || (want - actual).abs() <= 1e-3 * want.abs().max(1.0),
                    "seed {seed}, channel {channel}: {want} != {actual}"
                );
                compared += usize::from(want.is_finite() && actual.is_finite());
            }
            assert_eq!(got[4] != 0, a.discarded && c.discarded);
        }
        assert!(compared >= 32, "only {compared} finite channels compared");
    }
}
