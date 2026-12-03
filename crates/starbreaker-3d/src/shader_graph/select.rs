//! The compiled shader of a material, and the shader source that gives the
//! parameter defaults, from the shader cache in the user's own game data.
//!
//! [`ShaderSource`] opens the cache one time for an export, and reads each
//! compiled shader one time.
//! [`ShaderSource::spirv`] gives the G-buffer pixel shader that a material
//! selects: the entry point that the binding table names, the generation
//! flags of the material ([`best_permutation`]), and no runtime flag.
//! [`ShaderSource::pixel_inputs`] says what the inputs of that pixel shader
//! are, from the vertex shaders of the family that link to it.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::rc::Rc;

use sha2::{Digest, Sha256};

use starbreaker_shadercache::defaults::param_defaults;
use starbreaker_shadercache::{
    EXT_PAK, GenMask, GenMasks, Permutation, Reflection, ShaderPak, Stage, cfxb, hlsl, read_pak_entries, reflect,
};
use starbreaker_shadergraph::Module;
use starbreaker_shadergraph::vertex::{Component, VertexLayout, bind, classify};

use super::values::ParamDefaults;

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

/// The generation flags of `want` that are in the cache key of the pixel
/// shader `entry`: those that a cache entry of `entry` has. The engine keeps
/// in the key of a shader only the flags that its code uses. A flag that
/// selects only the passes of the technique (UIMesh `%DEPTHPASS`), or that
/// only the vertex shader uses (HologramCIG `%EQUALIZER`), is not in the key
/// of the pixel shader. Proof: the engine's `Engine/ShaderList_Vulkan.txt`
/// names each UIMeshPS with `%DEPTHPASS`, and each cache entry of UIMeshPS is
/// that name without `%DEPTHPASS`, `%DISABLEDEPTHTEST` and
/// `%SINGLE_PASS_ADDITIVE_BLENDING`.
pub(crate) fn cache_key_flags<'a>(
    perms: impl Iterator<Item = &'a Permutation>,
    family: &str,
    entry: &str,
    want: u64,
) -> u64 {
    let used = perms
        .filter(|p| p.shader == family && p.stage == Stage::Pixel && p.entry == entry)
        .fold(0, |used, p| used | p.masks.gl.unwrap_or(0));
    want & used
}

/// The flags of `want` that the mask `have` does not have, in the order of
/// `want`. `flags` gives the bit of each name.
pub(crate) fn missing_flags(flags: &GenMask, want: &[String], have: u64) -> Vec<String> {
    want.iter().filter(|flag| flags.bit(flag).is_some_and(|bit| bit & have == 0)).cloned().collect()
}

/// The flag file of the runtime flags.
const RUNTIME_FLAGS: &str = "RunTime";

/// The shader cache of one game build.
pub(crate) struct ShaderSource {
    pak: ShaderPak,
    masks: GenMasks,
    /// Decoded shader source by file stem.
    decoded: RefCell<HashMap<String, Option<String>>>,
    defaults: RefCell<HashMap<(String, BTreeSet<String>), BTreeMap<String, Vec<f32>>>>,
    /// The compiled shader by family, entry point and flag mask. Many
    /// materials select the same one.
    compiled: RefCell<HashMap<(String, String, u64, u64), Result<Rc<Compiled>, String>>>,
    /// The vertex shaders of each family.
    vertex: RefCell<HashMap<String, Result<Rc<VertexShaders>, String>>>,
    /// The outputs of each vertex shader by its cache entry name. No value:
    /// it is not the shader of a static mesh.
    layouts: RefCell<HashMap<String, Result<Option<Rc<VertexLayout>>, String>>>,
}

/// The vertex shaders of one family.
struct VertexShaders {
    shaders: Vec<(Permutation, Reflection)>,
    /// The runtime flags that the names of the pixel shaders of the family use.
    pixel_rt: u64,
    /// For each vertex entry point: the runtime flags that its names use.
    entry_rt: HashMap<String, u64>,
}

/// True if a vertex shader with the runtime flags `vertex` can feed a pixel
/// shader with the runtime flags `pixel`: each flag that both know has the
/// same value. `vertex_known` are the flags of the entry point of the vertex
/// shader, and `pixel_known` are the flags of the pixel shaders. An entry
/// point does not know each flag of its family: the vertex shader of the
/// G-buffer pass has no flag for the quality of the pixel shader.
pub(crate) fn same_runtime_flags(vertex: u64, vertex_known: u64, pixel: u64, pixel_known: u64) -> bool {
    (vertex ^ pixel) & vertex_known & pixel_known == 0
}

/// True if a vertex shader with the generation flags `vertex` is the one
/// that the game draws with a pixel shader with the flags `pixel`. The cache
/// keeps for a vertex shader only the flags that the vertex stage uses, so
/// its flags are a part of the material's flags. Of the vertex shaders in
/// `linked` (the flags of each one that links), only those with the most
/// flags of the material fit: a vertex shader whose flags are a strict part
/// of another one's (both a part of the material's flags) is for a material
/// that does not have the other flags. Example: with the flag for vertex
/// colours, the vertex shader that passes the colour fits, and the one that
/// writes white does not.
pub(crate) fn vertex_flags_fit(vertex: u64, pixel: u64, linked: &[u64]) -> bool {
    let part = |a: u64| a & !pixel == 0;
    part(vertex) && !linked.iter().any(|&other| part(other) && other != vertex && other & vertex == vertex)
}

/// One compiled shader.
pub(crate) struct Compiled {
    pub spirv: Vec<u8>,
    /// SHA-256 of the SPIR-V, in hex.
    pub hash: String,
    /// The generation flags of the material. The cache entry has only those
    /// of them that are in its key ([`cache_key_flags`]); the vertex shader
    /// of the material can have the others ([`ShaderSource::pixel_inputs`]).
    pub gl: u64,
    /// The runtime flags of the cache entry.
    pub rt: u64,
    /// The wanted runtime flags that the cache entry does not have. Its
    /// graph then lacks what the flag gives (for example the emission).
    pub missing_runtime: Vec<String>,
}

impl ShaderSource {
    pub(crate) fn open(p4k: &Path) -> Result<Self, String> {
        let pak = ShaderPak::open_in_p4k(p4k).map_err(|e| format!("shader cache: {e}"))?;
        let ext = read_pak_entries(p4k, EXT_PAK).map_err(|e| format!("shader flag files: {e}"))?;
        let texts: Vec<(String, String)> =
            ext.iter().map(|(name, data)| (name.clone(), String::from_utf8_lossy(data).into_owned())).collect();
        let masks = GenMasks::from_ext_files(texts.iter().map(|(n, t)| (n.as_str(), t.as_str())));
        Ok(ShaderSource {
            pak,
            masks,
            decoded: RefCell::default(),
            defaults: RefCell::default(),
            compiled: RefCell::default(),
            vertex: RefCell::default(),
            layouts: RefCell::default(),
        })
    }

    /// The compiled pixel shader of `entry` for a material of `family` with
    /// these generation flags, for an object that the game draws with the
    /// runtime flags `runtime`. The shader has exactly the generation flags
    /// that are in its cache key ([`cache_key_flags`]). It has the nearest runtime flags that the cache has: the cache holds
    /// only the combinations that the game used. [`Compiled::missing_runtime`]
    /// names the wanted flags that it does not have.
    pub(crate) fn spirv(
        &self,
        family: &str,
        entry: &str,
        flags: &[String],
        runtime: &[String],
    ) -> Result<Rc<Compiled>, String> {
        let genmask = self.masks.family(family).ok_or_else(|| format!("no flag file for the family {family}"))?;
        let (want, unknown) = genmask.mask_for(flags);
        if !unknown.is_empty() {
            return Err(format!("flags that the family does not have: {}", unknown.join(", ")));
        }
        let runtime_flags =
            self.masks.family(RUNTIME_FLAGS).ok_or_else(|| format!("no flag file {RUNTIME_FLAGS}"))?;
        let (want_rt, unknown) = runtime_flags.mask_for(runtime);
        if !unknown.is_empty() {
            return Err(format!("runtime flags that the game does not have: {}", unknown.join(", ")));
        }
        let key = (family.to_owned(), entry.to_owned(), want, want_rt);
        if let Some(known) = self.compiled.borrow().get(&key) {
            return known.clone();
        }
        let read = || {
            let perms = self.pak.permutations();
            let key = cache_key_flags(perms.iter(), family, entry, want);
            let perm = best_permutation(perms.iter(), family, entry, key, want_rt)
                .ok_or_else(|| format!("the shader cache has no {entry}"))?;
            if perm.masks.gl.unwrap_or(0) != key {
                return Err(format!("the shader cache has no {entry} with the flags of the material"));
            }
            let spirv = self.pak.read_spirv(perm).map_err(|e| format!("{}: {e}", perm.path))?;
            let hash = Sha256::digest(&spirv).iter().map(|b| format!("{b:02x}")).collect();
            let rt = perm.masks.rt.unwrap_or(0);
            Ok(Rc::new(Compiled { spirv, hash, gl: want, rt, missing_runtime: missing_flags(runtime_flags, runtime, rt) }))
        };
        let result = read();
        self.compiled.borrow_mut().insert(key, result.clone());
        result
    }

    fn vertex_shaders(&self, family: &str) -> Result<Rc<VertexShaders>, String> {
        if let Some(known) = self.vertex.borrow().get(family) {
            return known.clone();
        }
        let read = || {
            let (mut shaders, mut pixel_rt, mut entry_rt) = (Vec::new(), 0, HashMap::new());
            for perm in self.pak.family(family) {
                let rt = perm.masks.rt.unwrap_or(0);
                match perm.stage {
                    Stage::Pixel => pixel_rt |= rt,
                    Stage::Vertex => {
                        *entry_rt.entry(perm.entry.clone()).or_default() |= rt;
                        let reflection = self.pak.reflect(perm).map_err(|e| format!("{}: {e}", perm.path))?;
                        shaders.push((perm.clone(), reflection));
                    }
                    _ => {}
                }
            }
            Ok(Rc::new(VertexShaders { shaders, pixel_rt, entry_rt }))
        };
        let result = read();
        self.vertex.borrow_mut().insert(family.to_owned(), result.clone());
        result
    }

    fn layout(&self, perm: &Permutation) -> Result<Option<Rc<VertexLayout>>, String> {
        if let Some(known) = self.layouts.borrow().get(&perm.path) {
            return known.clone();
        }
        let read = || {
            let spirv = self.pak.read_spirv(perm).map_err(|e| e.to_string())?;
            let layout = super::on_translator_stack(|| {
                let module = Module::parse(&spirv).map_err(|e| e.to_string())?;
                classify(&module).map_err(|e| e.to_string())
            })?;
            Ok(layout.map(Rc::new))
        };
        let result = read().map_err(|e: String| format!("vertex shader {}: {e}", perm.path));
        self.layouts.borrow_mut().insert(perm.path.clone(), result.clone());
        result
    }

    /// What each input scalar of the pixel shader `pixel` of `family` is, by
    /// leaf name. The vertex shaders that can feed it are those of the
    /// family that give each of its inputs (same location and type), with
    /// the same value of each runtime flag that both stages know, and with
    /// the generation flags of the material ([`vertex_flags_fit`]). The pair
    /// is not unique, so all of them must agree.
    pub(crate) fn pixel_inputs(&self, family: &str, pixel: &Compiled) -> Result<BTreeMap<String, Component>, String> {
        let vertex = self.vertex_shaders(family)?;
        let consumer = reflect(&pixel.spirv).map_err(|e| e.to_string())?;
        let linked: Vec<&Permutation> = vertex
            .shaders
            .iter()
            .filter(|(perm, reflection)| {
                let known = vertex.entry_rt.get(&perm.entry).copied().unwrap_or(0);
                same_runtime_flags(perm.masks.rt.unwrap_or(0), known, pixel.rt, vertex.pixel_rt)
                    && reflection.feeds(&consumer)
            })
            .map(|(perm, _)| perm)
            .collect();
        let gls: Vec<u64> = linked.iter().map(|perm| perm.masks.gl.unwrap_or(0)).collect();
        let mut layouts = Vec::new();
        for perm in linked {
            if vertex_flags_fit(perm.masks.gl.unwrap_or(0), pixel.gl, &gls) {
                layouts.extend(self.layout(perm)?);
            }
        }
        let module = Module::parse(&pixel.spirv).map_err(|e| e.to_string())?;
        bind(&module, &layouts.iter().map(Rc::as_ref).collect::<Vec<_>>())
    }

    fn source(&self, stem: &str) -> Option<String> {
        if let Some(text) = self.decoded.borrow().get(stem) {
            return text.clone();
        }
        let text = self
            .pak
            .read_shader_bin(stem)
            .ok()
            .and_then(|bytes| cfxb::parse(&bytes).ok())
            .and_then(|bin| hlsl::decode(&bin).ok());
        self.decoded.borrow_mut().insert(stem.to_owned(), text.clone());
        text
    }
}

impl ParamDefaults for ShaderSource {
    fn defaults(&self, family: &str, flags: &BTreeSet<String>) -> BTreeMap<String, Vec<f32>> {
        let key = (family.to_owned(), flags.clone());
        if let Some(d) = self.defaults.borrow().get(&key) {
            return d.clone();
        }
        // A family whose source does not decode has no defaults: a parameter
        // that the material file does not have is then an input with no value.
        let d: BTreeMap<String, Vec<f32>> = param_defaults(family, &|stem| self.source(stem), flags)
            .map(|d| d.into_iter().map(|(name, p)| (name, p.values)).collect())
            .unwrap_or_default();
        self.defaults.borrow_mut().insert(key, d.clone());
        d
    }
}
