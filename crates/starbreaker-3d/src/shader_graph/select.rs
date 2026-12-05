//! The compiled shader of a material, and the shader source that gives the
//! parameter defaults, from the shader cache in the user's own game data.
//!
//! [`ShaderSource`] opens the cache one time for an export, and reads each
//! compiled shader one time.
//! [`ShaderSource::spirv`] gives the compiled pixel shader that a material
//! selects: the entry point that the binding table names, the generation
//! flags of the material ([`best_permutation`]), and the pass's runtime flags.
//! [`EntryError`] distinguishes an absent entry from a read or flag error,
//! preserving the diagnostic when a main-view fallback is considered.
//! [`ShaderSource::pixel_inputs`] says what the inputs of that pixel shader
//! are, from the vertex shaders of the family that link to it, or in a pass
//! with tessellation from the domain shaders that they feed. Both probe paths
//! share twin selection; [`ShaderSource::pixel_inputs_with`] repeats the probe
//! with material uniform values.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex};

use rayon::prelude::*;
use sha2::{Digest, Sha256};

use starbreaker_shadercache::defaults::{param_defaults, source_flags, texture_sources};
use starbreaker_shadercache::{
    Dependency, EXT_PAK, GenMask, GenMasks, Permutation, Reflection, ShaderPak, Stage, cfxb, hlsl, read_pak_entries_in,
    reflect,
};
use starbreaker_p4k::MappedP4k;
use starbreaker_shadergraph::Module;
use starbreaker_shadergraph::domain::{classify_tessellated, probe_tessellated};
use starbreaker_shadergraph::vertex::{
    Assumption, Component, NO_VERTEX_SHADER, Probed, UniformValue, VertexLayout, assumed, bind, classify,
};

use super::values::ParamDefaults;

/// The version of how a material gets its compiled shader and the inputs of
/// that shader, in the key of the export index. The index key has the
/// material and the identity of the shader cache files, not the compiled
/// shader, so it does not see a change to this code. A change to which
/// compiled shader a material selects (this module: [`best_permutation`],
/// the generation and runtime flags, [`ShaderSource::spirv`]) or to its pixel
/// input binding ([`ShaderSource::pixel_inputs`],
/// `starbreaker_shadergraph::vertex::{classify, bind, assumed}`,
/// `starbreaker_shadergraph::domain`, the pixel sources of the binding table)
/// or to the parameter defaults that the shader source gives
/// (`starbreaker_shadercache::defaults`, and the decoder `hlsl::render`
/// that gives it the source text) gets a new number, so that old index
/// entries are not used again.
pub(crate) const SELECT_VERSION: u32 = 13;

/// No compiled entry has the requested material flags, or selection/read
/// failed. Only absence permits the table's documented main-view fallback.
#[derive(Debug, Clone, thiserror::Error)]
pub(crate) enum EntryError {
    #[error("{0}")]
    MissingEntry(String),
    #[error("{0}")]
    Invalid(String),
}

impl From<String> for EntryError {
    fn from(why: String) -> Self {
        Self::Invalid(why)
    }
}

/// The pixel shader of `entry` whose generation flags are nearest to `want`:
/// fewest wanted flags missing, then fewest flags that are not wanted. Then
/// the same for the runtime flags `want_rt` (a runtime flag is a state of
/// the game when it draws the object; the binding table names the flags of
/// an object in the G-buffer pass). Then the lowest runtime mask and
/// vertex-format mask.
pub(crate) fn best_permutation<'a>(
    perms: impl Iterator<Item = &'a Permutation>,
    family: &str,
    entry: &str,
    want: u64,
    want_rt: u64,
) -> Option<&'a Permutation> {
    perms.filter(|p| p.shader == family && p.stage == Stage::Pixel && p.entry == entry).min_by_key(|p| {
        let (gl, rt) = (p.masks.gl.unwrap_or(0), p.masks.rt.unwrap_or(0));
        let near = |want: u64, have: u64| ((want & !have).count_ones(), (have & !want).count_ones());
        (near(want, gl), near(want_rt, rt), rt, p.masks.mdv)
    })
}

/// The generation flags of `want` that are in the cache key of a pixel
/// shader of `family`: those that a cached pixel shader of the family has.
/// The engine keeps in the key of a shader only the flags that its code
/// uses. A flag that only the vertex shader uses (HologramCIG `%EQUALIZER`)
/// is not in the key of the pixel shader. A flag of another pixel entry
/// stays (HairPBR `%HAIR_CAP` is only in HairPS): the game does not draw the
/// material in the pass of `entry`, and [`no_entry_reason`] says so.
pub(crate) fn cache_key_flags<'a>(perms: impl Iterator<Item = &'a Permutation>, family: &str, want: u64) -> u64 {
    let used =
        perms.filter(|p| p.shader == family && p.stage == Stage::Pixel).fold(0, |used, p| used | p.masks.gl.unwrap_or(0));
    want & used
}

/// The generation flags that the shader file of `family` tests: the flags of
/// all its cached shaders. The shader compiler keeps in the mask of a
/// compiled shader only the flags that the source tests. A material can name
/// a flag that the source never tests (for example a flag that the material
/// editor sets from a texture slot): no cached shader has it, and it changes
/// nothing in the shader.
pub(crate) fn tested_flags<'a>(perms: impl Iterator<Item = &'a Permutation>, family: &str) -> u64 {
    perms.filter(|p| p.shader == family).fold(0, |all, p| all | p.masks.gl.unwrap_or(0))
}

/// Why no pixel shader `entry` of `family` has the generation flags `want`.
/// Some flags take a pass out of the technique (for example the Z pass of a
/// blended overlay): the reason names the pixel shaders that the cache has
/// with those flags, so the report shows which pass draws the material.
/// Else it names how the flags of the nearest `entry` in the cache
/// ([`best_permutation`] for the flags in the cache key) differ: the flags of
/// the material that it lacks and the flags that it has in addition. `names`
/// gives the names of the flags in a mask.
pub(crate) fn no_entry_reason<'a>(
    perms: impl Iterator<Item = &'a Permutation> + Clone,
    family: &str,
    entry: &str,
    want: u64,
    names: impl Fn(u64) -> Vec<String>,
) -> String {
    let others: BTreeSet<&str> = perms
        .clone()
        .filter(|p| p.shader == family && p.stage == Stage::Pixel && p.masks.gl.unwrap_or(0) == want)
        .map(|p| p.entry.as_str())
        .collect();
    let reason = format!("the shader cache has no {entry} with the flags of the material");
    if !others.is_empty() {
        return format!(
            "{reason} (with these flags the cache has only: {})",
            others.into_iter().collect::<Vec<_>>().join(", ")
        );
    }
    let key = cache_key_flags(perms.clone(), family, want);
    let Some(near) = best_permutation(perms, family, entry, key, 0) else { return reason };
    let have = near.masks.gl.unwrap_or(0);
    let list = |mask: u64| match mask {
        0 => "nothing".to_owned(),
        _ => names(mask).join(" "),
    };
    format!("{reason} (the nearest lacks {}; it adds {})", list(key & !have), list(have & !key))
}

/// The flags of `want` that the mask `have` does not have, in the order of
/// `want`. `flags` gives the bit of each name.
pub(crate) fn missing_flags(flags: &GenMask, want: &[String], have: u64) -> Vec<String> {
    want.iter().filter(|flag| flags.bit(flag).is_some_and(|bit| bit & have == 0)).cloned().collect()
}

/// The generation mask of a material with the flags `flags`, and the flags
/// with no bit. `tested`: the flags that the family's shaders test
/// ([`tested_flags`]).
///
/// A flag that the family's flag file does not have has no bit, so the
/// engine's mask of the material does not have it either. Material files keep
/// flags of older versions of a shader (`%NORMAL_MAP` on a `HumanSkin_V2`
/// material). Only the flags that the source tests count: a material can name
/// a flag that no cached shader has and that changes nothing.
///
/// A family with no flag file (`Layer`) whose cached shaders have no
/// generation flag: its source tests no flag, so each material has the empty
/// mask. With no flag file and flags in the cache, the bits are not known.
pub(crate) fn material_mask(
    file: Option<&GenMask>,
    tested: u64,
    flags: &[String],
    family: &str,
) -> Result<(u64, Vec<String>), String> {
    match file {
        Some(file) => {
            let (want, dropped) = file.mask_for(flags);
            Ok((want & tested, dropped))
        }
        None if tested == 0 => Ok((0, Vec::new())),
        None => Err(format!("no flag file for the family {family}")),
    }
}

/// The generation flags of a material as the engine has them: the flags of
/// the material file `flags`, with the texture rules of the family's `.ext`
/// file applied ([`Dependency`]). A `DependencySet` rule adds its flag when
/// the material has the texture, a `DependencyReset` rule removes it when the
/// material does not have it. Illum `%PARALLAX_OCCLUSION_MAPPING` has
/// `DependencyReset = $TEX_Normal`: a material with the flag and no normal
/// map has no parallax, and the shader cache has its shader without the flag.
///
/// `textures`: the texture that each texture of the shader source names
/// (`BlendMapTexture` → `Opacity`). `slot`: the slot of the material file of
/// a texture of the shader (the binding table). `has`: true if the material
/// file has a texture in a slot. A rule whose texture the source does not
/// name, or names in textures of no slot or of two slots, changes nothing.
pub(crate) fn engine_flags(
    mut flags: Vec<String>,
    rules: &[Dependency],
    textures: &BTreeMap<String, String>,
    slot: impl Fn(&str) -> Option<String>,
    has: impl Fn(&str) -> bool,
) -> Vec<String> {
    for rule in rules {
        let slots: BTreeSet<String> =
            textures.iter().filter(|(_, texture)| **texture == rule.texture).filter_map(|(name, _)| slot(name)).collect();
        let [slot] = &slots.into_iter().collect::<Vec<_>>()[..] else { continue };
        let named = flags.iter().any(|f| f.eq_ignore_ascii_case(&rule.flag));
        match (rule.set, has(slot)) {
            (true, true) if !named => flags.push(rule.flag.clone()),
            (false, false) if named => flags.retain(|f| !f.eq_ignore_ascii_case(&rule.flag)),
            _ => {}
        }
    }
    flags
}

/// True if the vertex shader `perm` is of the vertex entry point of the pass
/// (the binding table's `vertex_entry`). The game pairs the two entry points
/// in a technique of the shader file; the cache names do not. With no entry
/// named, each vertex entry point of the family can feed the pixel shader.
pub(crate) fn of_pass(perm: &Permutation, vertex_entry: Option<&str>) -> bool {
    vertex_entry.is_none_or(|entry| perm.entry == entry)
}

/// The flag file of the runtime flags.
const RUNTIME_FLAGS: &str = "RunTime";

/// The shader cache of one game build.
pub(crate) struct ShaderSource {
    pak: ShaderPak,
    masks: GenMasks,
    /// Decoded shader source by file stem.
    decoded: Mutex<HashMap<String, Option<String>>>,
    defaults: Mutex<HashMap<(String, BTreeSet<String>), BTreeMap<String, Vec<f32>>>>,
    /// The texture that each texture of the source names, by family and flags.
    textures: Mutex<HashMap<(String, BTreeSet<String>), Arc<BTreeMap<String, String>>>>,
    /// The flags after the source's own rules, by family and flags.
    source_flags: Mutex<HashMap<(String, BTreeSet<String>), BTreeSet<String>>>,
    /// The generation flags that each family tests ([`tested_flags`]).
    tested: Mutex<HashMap<String, u64>>,
    /// The compiled shader by family, entry point and flag mask. Many
    /// materials select the same one.
    compiled: Mutex<HashMap<(String, String, u64, u64), Result<Arc<Compiled>, EntryError>>>,
    /// The vertex and domain shaders of each family.
    vertex: Mutex<HashMap<String, Result<Arc<VertexShaders>, String>>>,
    /// The outputs of each vertex shader by its cache entry name, and of each
    /// domain shader by the names of the vertex and the domain shader. No
    /// value: the vertex shader is not the shader of a static mesh.
    layouts: Mutex<HashMap<String, Result<Option<Arc<VertexLayout>>, String>>>,
    /// The translated vertex (and domain) shaders that a material probed
    /// again with its own uniform values ([`ShaderSource::pixel_inputs_with`]),
    /// by the key of `layouts`. Only those: the graphs are large.
    probed: Mutex<HashMap<String, Result<Option<Arc<Probed>>, String>>>,
}

/// The vertex and the domain shaders of one family.
struct VertexShaders {
    shaders: Vec<(Permutation, Reflection)>,
    /// The runtime flags that the names of the pixel shaders of the family use.
    pixel_rt: u64,
    flags: VertexFlags,
}

/// The flags that the vertex shaders of a family test. The engine compiles
/// the vertex and the pixel shader of a material from the same flags, and
/// the compiler keeps in each the flags that its source tests. A source can
/// test a flag only inside the `#if` of another flag. So the runtime flags
/// that a vertex shader tests are those of the shaders with its entry point
/// and its generation flags, not those of all shaders of its entry point.
/// And the generation flags of the vertex shader of a material are not the
/// material's flags that some shader of the entry point has: the Organic
/// vertex source tests `%HEIGHT_BLEND` only for `%DISPLACEMENT_MAPPING`, so
/// no vertex shader has the height blend alone ([`VertexFlags::feeds`]).
pub(crate) struct VertexFlags {
    /// For each entry point: the generation flags of each of its shaders.
    entry_gl: HashMap<String, BTreeSet<u64>>,
    /// For each entry point and generation flags: the runtime flags.
    group_rt: HashMap<(String, u64), u64>,
}

impl VertexFlags {
    pub(crate) fn new<'a>(shaders: impl Iterator<Item = &'a Permutation>) -> Self {
        let mut flags = VertexFlags { entry_gl: HashMap::new(), group_rt: HashMap::new() };
        for perm in shaders {
            let gl = perm.masks.gl.unwrap_or(0);
            flags.entry_gl.entry(perm.entry.clone()).or_default().insert(gl);
            *flags.group_rt.entry((perm.entry.clone(), gl)).or_default() |= perm.masks.rt.unwrap_or(0);
        }
        flags
    }

    /// True if the vertex shader `perm` is the one of a material with the
    /// generation flags `gl` and a pixel shader with the runtime flags `rt`.
    /// `pixel_known`: the runtime flags of the pixel shaders of the family.
    ///
    /// Its generation flags are a largest set of flags of the material that a
    /// shader of its entry point has: each other such set has a flag that it
    /// does not have, or is a part of it. If the source tests each flag of the
    /// material, that is the one set of all of them. If it tests a flag only
    /// when another flag is off, two sets can be largest; then the pixel
    /// inputs are of the vertex shaders of both, and they must agree.
    pub(crate) fn feeds(&self, perm: &Permutation, gl: u64, rt: u64, pixel_known: u64) -> bool {
        let own = perm.masks.gl.unwrap_or(0);
        let largest = own & !gl == 0
            && self
                .entry_gl
                .get(&perm.entry)
                .is_none_or(|all| !all.iter().any(|&other| other & !gl == 0 && other & own == own && other != own));
        let known = self.group_rt.get(&(perm.entry.clone(), own)).copied().unwrap_or(0);
        largest && same_runtime_flags(perm.masks.rt.unwrap_or(0), known, rt, pixel_known)
    }
}

/// True if a vertex shader with the runtime flags `vertex` can feed a pixel
/// shader with the runtime flags `pixel`: each flag that both know has the
/// same value. `vertex_known` are the flags that the vertex shader tests
/// ([`VertexFlags`]), and `pixel_known` are the flags of the pixel shaders. An entry
/// point does not know each flag of its family: the vertex shader of the
/// G-buffer pass has no flag for the quality of the pixel shader.
pub(crate) fn same_runtime_flags(vertex: u64, vertex_known: u64, pixel: u64, pixel_known: u64) -> bool {
    (vertex ^ pixel) & vertex_known & pixel_known == 0
}

/// [`ShaderSource::twin_runtime_flags`] on the pixel shaders of one entry
/// point by (generation flags, runtime flags). `own`: the pixel shader with
/// the generation flags `key` and the runtime flags `rt`; `is_own` compares
/// a shader with it, `same` two shaders.
pub(crate) fn twin_flags<T>(
    programs: &BTreeMap<(u64, u64), T>,
    key: u64,
    rt: u64,
    mut is_own: impl FnMut(&T) -> Result<bool, String>,
    mut same: impl FnMut(&T, &T) -> Result<bool, String>,
) -> Result<Vec<u64>, String> {
    let others: BTreeSet<u64> = programs.keys().map(|&(_, r)| r).filter(|&r| r != rt).collect();
    let mut twins = Vec::new();
    'other: for other in others {
        if let Some(shader) = programs.get(&(key, other)) {
            if is_own(shader)? {
                twins.push(other);
            }
            continue;
        }
        let mut witnesses = 0;
        for (&(gl, r), shader) in programs {
            let Some(own) = programs.get(&(gl, rt)).filter(|_| r == other) else { continue };
            if !same(shader, own)? {
                continue 'other;
            }
            witnesses += 1;
        }
        if witnesses > 0 {
            twins.push(other);
        }
    }
    Ok(twins)
}

/// One compiled shader.
pub(crate) struct Compiled {
    pub spirv: Vec<u8>,
    /// SHA-256 of the SPIR-V, in hex.
    pub hash: String,
    /// The generation flags of the material that the family tests. The
    /// cache entry has only those of them that are in its key
    /// ([`cache_key_flags`]); the vertex shader of the material can have the
    /// others ([`ShaderSource::pixel_inputs`]).
    pub gl: u64,
    /// The runtime flags of the cache entry.
    pub rt: u64,
    /// The cache entry: its entry point and generation flags (the cache key,
    /// [`cache_key_flags`]). [`ShaderSource::pixel_inputs`] finds its twins.
    pub entry: String,
    pub key: u64,
    /// The wanted runtime flags that the cache entry does not have. Its
    /// graph then lacks what the flag gives (for example the emission).
    pub missing_runtime: Vec<String>,
}

impl ShaderSource {
    pub(crate) fn open(p4k: &MappedP4k) -> Result<Self, String> {
        let pak = ShaderPak::open_in_mapped(p4k).map_err(|e| format!("shader cache: {e}"))?;
        let ext = read_pak_entries_in(p4k, EXT_PAK).map_err(|e| format!("shader flag files: {e}"))?;
        let texts: Vec<(String, String)> =
            ext.iter().map(|(name, data)| (name.clone(), String::from_utf8_lossy(data).into_owned())).collect();
        let masks = GenMasks::from_ext_files(texts.iter().map(|(n, t)| (n.as_str(), t.as_str())));
        Ok(ShaderSource {
            pak,
            masks,
            decoded: Mutex::default(),
            defaults: Mutex::default(),
            textures: Mutex::default(),
            source_flags: Mutex::default(),
            tested: Mutex::default(),
            compiled: Mutex::default(),
            vertex: Mutex::default(),
            layouts: Mutex::default(),
            probed: Mutex::default(),
        })
    }

    /// The flags of a material of `family` with the material file's flags
    /// `flags`, as the engine has them: the texture rules of the `.ext` file
    /// ([`engine_flags`]; `slot` and `has` as there), then the source's own
    /// flag rules ([`source_flags`]: `#undefine %FLAG` in `IllumValidations`
    /// and others). The flags keep their order; a flag that the source
    /// defines comes last.
    pub(crate) fn engine_flags(
        &self,
        family: &str,
        flags: Vec<String>,
        slot: impl Fn(&str) -> Option<String>,
        has: impl Fn(&str) -> bool,
    ) -> Vec<String> {
        let mut flags = match self.masks.family(family).map(GenMask::dependencies).filter(|r| !r.is_empty()) {
            Some(rules) => {
                let key = (family.to_owned(), flags.iter().cloned().collect::<BTreeSet<_>>());
                let known = self.textures.lock().unwrap().get(&key).cloned();
                let textures = known.unwrap_or_else(|| {
                    // A family whose source does not decode names no
                    // texture: its rules change nothing.
                    let t = Arc::new(texture_sources(family, &|stem| self.source(stem), &key.1).unwrap_or_default());
                    self.textures.lock().unwrap().insert(key, t.clone());
                    t
                });
                engine_flags(flags, rules, &textures, slot, has)
            }
            None => flags,
        };
        let key = (family.to_owned(), flags.iter().cloned().collect::<BTreeSet<_>>());
        let known = self.source_flags.lock().unwrap().get(&key).cloned();
        let after = known.unwrap_or_else(|| {
            // A family whose source does not decode or walk keeps the flags.
            let after = source_flags(family, &|stem| self.source(stem), &key.1).unwrap_or_else(|_| key.1.clone());
            self.source_flags.lock().unwrap().insert(key.clone(), after.clone());
            after
        });
        flags.retain(|f| after.contains(f));
        flags.extend(after.into_iter().filter(|f| !key.1.contains(f)));
        flags
    }

    /// True if the compiled shader has the runtime flag `name`.
    pub(crate) fn has_runtime_flag(&self, compiled: &Compiled, name: &str) -> bool {
        let Some(flags) = self.masks.family(RUNTIME_FLAGS) else { return false };
        let (bits, unknown) = flags.mask_for(&[name.to_owned()]);
        unknown.is_empty() && bits != 0 && compiled.rt & bits == bits
    }

    /// The compiled pixel shader of `entry` for a material of `family` with
    /// these generation flags, for an object that the game draws with the
    /// runtime flags `runtime`. The shader has exactly the generation flags
    /// that are in its cache key ([`cache_key_flags`]). It has the nearest
    /// runtime flags that the cache has: the cache holds only the
    /// combinations that the game used. [`Compiled::missing_runtime`] names
    /// the wanted flags that it does not have.
    pub(crate) fn spirv(
        &self,
        family: &str,
        entry: &str,
        flags: &[String],
        runtime: &[String],
    ) -> Result<Arc<Compiled>, EntryError> {
        let (want, dropped) = material_mask(self.masks.family(family), self.tested(family), flags, family)?;
        // The runtime flags below come from the binding table, so an unknown
        // one there is an error of the table.
        let runtime_flags =
            self.masks.family(RUNTIME_FLAGS).ok_or_else(|| format!("no flag file {RUNTIME_FLAGS}"))?;
        let (want_rt, unknown) = runtime_flags.mask_for(runtime);
        if !unknown.is_empty() {
            return Err(EntryError::Invalid(format!("runtime flags that the game does not have: {}", unknown.join(", "))));
        }
        let key = (family.to_owned(), entry.to_owned(), want, want_rt);
        if let Some(known) = self.compiled.lock().unwrap().get(&key) {
            return known.clone();
        }
        if !dropped.is_empty() {
            // Logged once per shader: a renamed flag of a new game build
            // would otherwise select another variant with no sign.
            log::warn!("{family} {entry}: material flags with no bit, left out: {}", dropped.join(", "));
        }
        let read = || {
            let perms = self.pak.permutations();
            let key = cache_key_flags(perms.iter(), family, want);
            let perm = best_permutation(perms.iter(), family, entry, key, want_rt)
                .ok_or_else(|| EntryError::MissingEntry(format!("the shader cache has no {entry}")))?;
            if perm.masks.gl.unwrap_or(0) != key {
                let names = |mask| self.masks.family(family).map(|f| f.names(mask)).unwrap_or_default();
                return Err(EntryError::MissingEntry(no_entry_reason(self.pak.permutations().iter(), family, entry, want, names)));
            }
            let spirv = self.pak.read_spirv(perm).map_err(|e| format!("{}: {e}", perm.path))?;
            let hash = Sha256::digest(&spirv).iter().map(|b| format!("{b:02x}")).collect();
            let rt = perm.masks.rt.unwrap_or(0);
            Ok(Arc::new(Compiled {
                spirv,
                hash,
                gl: want,
                rt,
                entry: entry.to_owned(),
                key,
                missing_runtime: missing_flags(runtime_flags, runtime, rt),
            }))
        };
        let result = read();
        self.compiled.lock().unwrap().insert(key, result.clone());
        result
    }

    fn tested(&self, family: &str) -> u64 {
        *self
            .tested
            .lock().unwrap()
            .entry(family.to_owned())
            .or_insert_with(|| tested_flags(self.pak.permutations().iter(), family))
    }

    fn vertex_shaders(&self, family: &str) -> Result<Arc<VertexShaders>, String> {
        if let Some(known) = self.vertex.lock().unwrap().get(family) {
            return known.clone();
        }
        let read = || {
            let pixel_rt = self.pak.family(family).filter(|p| p.stage == Stage::Pixel).fold(0, |rt, p| rt | p.masks.rt.unwrap_or(0));
            // Each vertex shader of the family is read; on all threads.
            let vertex: Vec<&Permutation> =
                self.pak.family(family).filter(|p| matches!(p.stage, Stage::Vertex | Stage::Domain)).collect();
            let shaders = vertex
                .par_iter()
                .map(|perm| Ok(((*perm).clone(), self.pak.reflect(perm).map_err(|e| format!("{}: {e}", perm.path))?)))
                .collect::<Vec<Result<_, String>>>()
                // The first error in the order of the shaders, as on one thread.
                .into_iter()
                .collect::<Result<Vec<_>, String>>()?;
            let flags = VertexFlags::new(shaders.iter().map(|(perm, _)| perm));
            Ok(Arc::new(VertexShaders { shaders, pixel_rt, flags }))
        };
        let result = read();
        self.vertex.lock().unwrap().insert(family.to_owned(), result.clone());
        result
    }

    /// The outputs of the vertex shader `perm`, or with `domain` those of
    /// that domain shader when `perm` feeds it.
    fn layout(&self, perm: &Permutation, domain: Option<&Permutation>) -> Result<Option<Arc<VertexLayout>>, String> {
        let key = layout_key(perm, domain);
        if let Some(known) = self.layouts.lock().unwrap().get(&key) {
            return known.clone();
        }
        let read = || {
            let spirv = self.pak.read_spirv(perm).map_err(|e| e.to_string())?;
            let domain_spirv = domain.map(|d| self.pak.read_spirv(d)).transpose().map_err(|e| e.to_string())?;
            let layout = super::on_translator_stack(|| {
                let module = Module::parse(&spirv).map_err(|e| e.to_string())?;
                match &domain_spirv {
                    Some(d) => {
                        let domain = Module::parse(d).map_err(|e| e.to_string())?;
                        classify_tessellated(&module, &domain).map_err(|e| e.to_string())
                    }
                    None => classify(&module).map_err(|e| e.to_string()),
                }
            })?;
            Ok(layout.map(Arc::new))
        };
        let result = read().map_err(|e: String| match domain {
            Some(domain) => format!("vertex shader {} with domain shader {}: {e}", perm.path, domain.path),
            None => format!("vertex shader {}: {e}", perm.path),
        });
        self.layouts.lock().unwrap().insert(key, result.clone());
        result
    }

    /// The vertex shader `perm` (with `domain`, that domain shader when
    /// `perm` feeds it) translated and ready to probe; cached as
    /// [`ShaderSource::layout`].
    fn probed(&self, perm: &Permutation, domain: Option<&Permutation>) -> Result<Option<Arc<Probed>>, String> {
        let key = layout_key(perm, domain);
        if let Some(known) = self.probed.lock().unwrap().get(&key) {
            return known.clone();
        }
        let read = || {
            let spirv = self.pak.read_spirv(perm).map_err(|e| e.to_string())?;
            let domain_spirv = domain.map(|d| self.pak.read_spirv(d)).transpose().map_err(|e| e.to_string())?;
            let probed = super::on_translator_stack(|| {
                let module = Module::parse(&spirv).map_err(|e| e.to_string())?;
                match &domain_spirv {
                    Some(d) => {
                        let domain = Module::parse(d).map_err(|e| e.to_string())?;
                        probe_tessellated(&module, &domain).map_err(|e| e.to_string())
                    }
                    None => Probed::new(&module).map_err(|e| e.to_string()),
                }
            })?;
            Ok(probed.map(Arc::new))
        };
        let result = read().map_err(|e: String| format!("vertex shader {key}: {e}"));
        self.probed.lock().unwrap().insert(key, result.clone());
        result
    }

    /// As [`ShaderSource::pixel_inputs`], with the value `uniform` gives
    /// each uniform of the vertex shaders that it has one for: the material's
    /// own values in place of the probe's (WOR-975). Both probe paths use
    /// [`with_vertex_twins`] to select the same feeding vertex shaders.
    pub(crate) fn pixel_inputs_with(
        &self,
        family: &str,
        vertex_entry: Option<&str>,
        domain_entry: Option<&str>,
        vertex_instance: &BTreeMap<String, String>,
        pixel: &Compiled,
        uniform: UniformValue,
    ) -> Result<BTreeMap<String, Component>, String> {
        with_vertex_twins(pixel.rt, || self.twin_runtime_flags(family, pixel), |rt| {
            let vertex = self.vertex_shaders(family)?;
            let mut layouts = Vec::new();
            for (perm, domain) in feeding(&vertex, vertex_entry, domain_entry, pixel, rt)? {
                if let Some(probed) = self.probed(perm, domain)? {
                    layouts.push(probed.layout_with(uniform));
                }
            }
            let module = Module::parse(&pixel.spirv).map_err(|e| e.to_string())?;
            bind(&module, &layouts.iter().collect::<Vec<_>>(), vertex_instance)
        })
    }

    /// What each input scalar of the pixel shader `pixel` of `family` is, by
    /// leaf name. The vertex shaders that can feed it are those of the
    /// family that were compiled from the same material flags
    /// ([`VertexFlags::feeds`]) and give each of its inputs (same location
    /// and type). The pair is not unique, so all of them must agree.
    ///
    /// A pass with tessellation: when a domain shader of `domain_entry` with
    /// the same material flags links to the pixel shader, the inputs come
    /// from the domain shaders, each fed by each such vertex shader
    /// ([`classify_tessellated`]). The runtime flag of the tessellation keeps
    /// the two passes apart: each domain shader has it, so a pixel shader
    /// without it has no domain shader.
    ///
    /// The runtime flags of the vertex shaders are those of the pixel shader,
    /// or, when no vertex shader has them, those of a twin
    /// ([`ShaderSource::twin_runtime_flags`]). The cache names a pixel shader
    /// with each runtime flag of the draw, also one that its code does not
    /// test: `HumanSkin_V2` has one pixel program for `%_RT_SKELETON_SSD` and
    /// for `%_RT_SKINNING_COMPUTE`. The vertex shader of the first reads the
    /// bones, which the probe cannot; that of the second reads the
    /// compute-skinned vertex (`vertex.rs`).
    pub(crate) fn pixel_inputs(
        &self,
        family: &str,
        vertex_entry: Option<&str>,
        domain_entry: Option<&str>,
        vertex_instance: &BTreeMap<String, String>,
        pixel: &Compiled,
    ) -> Result<(BTreeMap<String, Component>, BTreeMap<String, Vec<Assumption>>), String> {
        with_vertex_twins(pixel.rt, || self.twin_runtime_flags(family, pixel), |rt| {
            self.pixel_inputs_for(family, vertex_entry, domain_entry, pixel, vertex_instance, rt)
        })
    }

    /// The runtime flags `r` (other than those of `pixel`, lowest first) for
    /// which the pixel program of the entry point and the generation flags of
    /// `pixel` is the same as for the flags of `pixel`:
    ///
    /// - the cache has the pixel shader of `r` with those generation flags,
    ///   and its SPIR-V is that of `pixel`; or
    /// - the cache does not have it, and for each other set of generation
    ///   flags with a pixel shader of both runtime flags, the two have the
    ///   same SPIR-V (at least one such set). The game compiles one source
    ///   for all of them, so a runtime flag that changes no compiled pixel
    ///   shader is not tested by the pixel code.
    fn twin_runtime_flags(&self, family: &str, pixel: &Compiled) -> Result<Vec<u64>, String> {
        let mut programs: BTreeMap<(u64, u64), &Permutation> = BTreeMap::new();
        for perm in self.pak.family(family).filter(|p| p.stage == Stage::Pixel && p.entry == pixel.entry) {
            programs.entry((perm.masks.gl.unwrap_or(0), perm.masks.rt.unwrap_or(0))).or_insert(perm);
        }
        let read = |perm: &Permutation| self.pak.read_spirv(perm).map_err(|e| format!("{}: {e}", perm.path));
        twin_flags(&programs, pixel.key, pixel.rt, |perm| Ok(read(perm)? == pixel.spirv), |a, b| Ok(read(a)? == read(b)?))
    }

    /// [`ShaderSource::pixel_inputs`] with the vertex shaders of the runtime
    /// flags `rt`.
    fn pixel_inputs_for(
        &self,
        family: &str,
        vertex_entry: Option<&str>,
        domain_entry: Option<&str>,
        pixel: &Compiled,
        vertex_instance: &BTreeMap<String, String>,
        rt: u64,
    ) -> Result<(BTreeMap<String, Component>, BTreeMap<String, Vec<Assumption>>), String> {
        let vertex = self.vertex_shaders(family)?;
        let pairs = feeding(&vertex, vertex_entry, domain_entry, pixel, rt)?;
        // The layout of each, on all threads, in the order of the shaders.
        let layouts: Vec<Arc<VertexLayout>> = pairs
            .par_iter()
            .map(|(perm, domain)| self.layout(perm, *domain))
            .collect::<Vec<_>>()
            .into_iter()
            .collect::<Result<Vec<_>, String>>()?
            .into_iter()
            .flatten()
            .collect();
        let module = Module::parse(&pixel.spirv).map_err(|e| e.to_string())?;
        let layouts: Vec<&VertexLayout> = layouts.iter().map(Arc::as_ref).collect();
        Ok((bind(&module, &layouts, vertex_instance)?, assumed(&module, &layouts)?))
    }

    fn source(&self, stem: &str) -> Option<String> {
        if let Some(text) = self.decoded.lock().unwrap().get(stem) {
            return text.clone();
        }
        let text = self
            .pak
            .read_shader_bin(stem)
            .ok()
            .and_then(|bytes| cfxb::parse(&bytes).ok())
            .and_then(|bin| hlsl::decode(&bin).ok());
        self.decoded.lock().unwrap().insert(stem.to_owned(), text.clone());
        text
    }
}

/// The key of a vertex shader, or of a domain shader fed by one, in the
/// caches of [`ShaderSource`].
fn layout_key(perm: &Permutation, domain: Option<&Permutation>) -> String {
    match domain {
        Some(domain) => format!("{} -> {}", perm.path, domain.path),
        None => perm.path.clone(),
    }
}

/// The vertex shaders, each with its domain shader if the pass has one, that
/// can feed the pixel shader `pixel` (see [`ShaderSource::pixel_inputs`]).
fn feeding<'v>(
    vertex: &'v VertexShaders,
    vertex_entry: Option<&str>,
    domain_entry: Option<&str>,
    pixel: &Compiled,
    rt: u64,
) -> Result<Vec<(&'v Permutation, Option<&'v Permutation>)>, String> {
    let consumer = reflect(&pixel.spirv).map_err(|e| e.to_string())?;
    let same_flags = |perm: &Permutation| vertex.flags.feeds(perm, pixel.gl, rt, vertex.pixel_rt);
    let domains: Vec<&Permutation> = vertex
        .shaders
        .iter()
        .filter(|(perm, reflection)| {
            perm.stage == Stage::Domain
                && domain_entry.is_some_and(|entry| perm.entry == entry)
                && same_flags(perm)
                && reflection.feeds(&consumer)
        })
        .map(|(perm, _)| perm)
        .collect();
    // With a domain stage the vertex shader links to the hull shader,
    // not to the pixel shader.
    let feeding: Vec<&Permutation> = vertex
        .shaders
        .iter()
        .filter(|(perm, reflection)| {
            perm.stage == Stage::Vertex
                && of_pass(perm, vertex_entry)
                && same_flags(perm)
                && (!domains.is_empty() || reflection.feeds(&consumer))
        })
        .map(|(perm, _)| perm)
        .collect();
    Ok(if domains.is_empty() {
        feeding.iter().map(|&v| (v, None)).collect()
    } else {
        domains.iter().flat_map(|&d| feeding.iter().map(move |&v| (v, Some(d)))).collect()
    })
}

impl ParamDefaults for ShaderSource {
    fn defaults(&self, family: &str, flags: &BTreeSet<String>) -> BTreeMap<String, Vec<f32>> {
        let key = (family.to_owned(), flags.clone());
        if let Some(d) = self.defaults.lock().unwrap().get(&key) {
            return d.clone();
        }
        // A family whose source does not decode has no defaults: a parameter
        // that the material file does not have is then an input with no value.
        let d: BTreeMap<String, Vec<f32>> = param_defaults(family, &|stem| self.source(stem), flags)
            .map(|d| d.into_iter().map(|(name, p)| (name, p.values)).collect())
            .unwrap_or_default();
        self.defaults.lock().unwrap().insert(key, d.clone());
        d
    }
}

/// Retry only a missing static vertex binding with pixel programs proved to be
/// twins. A different binding error must remain visible.
fn with_vertex_twins<T>(
    rt: u64,
    twins: impl FnOnce() -> Result<Vec<u64>, String>,
    mut inputs: impl FnMut(u64) -> Result<T, String>,
) -> Result<T, String> {
    let first = inputs(rt);
    if first.as_ref().is_err_and(|e| e == NO_VERTEX_SHADER) {
        for rt in twins()? {
            let twin = inputs(rt);
            if !twin.as_ref().is_err_and(|e| e == NO_VERTEX_SHADER) {
                return twin;
            }
        }
    }
    first
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vertex_twins_retry_missing_static_bindings_with_material_values() {
        // Synthetic flags and bindings: the first stage reads bones and has
        // no static layout; its twin has a compute-skinned static layout.
        for material_value in [None, Some(0.75_f32)] {
            let mut tried = Vec::new();
            let result = with_vertex_twins(1, || Ok(vec![2, 4]), |rt| {
                tried.push(rt);
                match rt {
                    4 => Ok(Component::Constant(material_value.unwrap_or(0.0))),
                    _ => Err(NO_VERTEX_SHADER.to_owned()),
                }
            });
            assert_eq!(tried, [1, 2, 4]);
            assert_eq!(result, Ok(Component::Constant(material_value.unwrap_or(0.0))));
        }
    }

    #[test]
    fn vertex_twins_preserve_success_and_other_errors() {
        for first in [Ok(3), Err("invalid vertex shader".to_owned())] {
            let result = with_vertex_twins(1, || panic!("must not look for twins"), |_| first.clone());
            assert_eq!(result, first);
        }
        let result: Result<(), _> = with_vertex_twins(1, || Ok(vec![2]), |_| Err(NO_VERTEX_SHADER.to_owned()));
        assert_eq!(result, Err(NO_VERTEX_SHADER.to_owned()));
    }
}
