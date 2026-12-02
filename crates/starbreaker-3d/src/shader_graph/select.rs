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
    EXT_PAK, GenMasks, Permutation, Reflection, ShaderPak, Stage, cfxb, hlsl, read_pak_entries, reflect,
};
use starbreaker_shadergraph::Module;
use starbreaker_shadergraph::vertex::{Component, VertexLayout, bind, classify};

use super::values::ParamDefaults;

/// The pixel shader of `entry` whose generation flags are nearest to `want`:
/// fewest wanted flags missing, then fewest flags that are not wanted, then
/// the lowest runtime mask and vertex-format mask (a runtime flag is a state
/// of the game at run time; the export has none).
pub(crate) fn best_permutation<'a>(
    perms: impl Iterator<Item = &'a Permutation>,
    family: &str,
    entry: &str,
    want: u64,
) -> Option<&'a Permutation> {
    perms.filter(|p| p.shader == family && p.stage == Stage::Pixel && p.entry == entry).min_by_key(|p| {
        let gl = p.masks.gl.unwrap_or(0);
        ((want & !gl).count_ones(), (gl & !want).count_ones(), p.masks.rt, p.masks.mdv)
    })
}

/// The shader cache of one game build.
pub(crate) struct ShaderSource {
    pak: ShaderPak,
    masks: GenMasks,
    /// Decoded shader source by file stem.
    decoded: RefCell<HashMap<String, Option<String>>>,
    defaults: RefCell<HashMap<(String, BTreeSet<String>), BTreeMap<String, Vec<f32>>>>,
    /// The compiled shader by family, entry point and flag mask. Many
    /// materials select the same one.
    compiled: RefCell<HashMap<(String, String, u64), Result<Rc<Compiled>, String>>>,
    /// The vertex shaders of each family.
    vertex: RefCell<HashMap<String, Result<Rc<VertexShaders>, String>>>,
    /// The outputs of each vertex shader by its cache entry name. No value:
    /// it is not the shader of a static mesh.
    layouts: RefCell<HashMap<String, Result<Option<Rc<VertexLayout>>, String>>>,
}

/// The vertex shaders of one family.
struct VertexShaders {
    shaders: Vec<(Permutation, Reflection)>,
    /// The runtime flags that the names of both stages of the family use.
    shared_rt: u64,
}

/// One compiled shader.
pub(crate) struct Compiled {
    pub spirv: Vec<u8>,
    /// SHA-256 of the SPIR-V, in hex.
    pub hash: String,
    /// The runtime flags of the cache entry.
    pub rt: u64,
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
    /// these generation flags.
    pub(crate) fn spirv(&self, family: &str, entry: &str, flags: &[String]) -> Result<Rc<Compiled>, String> {
        let genmask = self.masks.family(family).ok_or_else(|| format!("no flag file for the family {family}"))?;
        let (want, unknown) = genmask.mask_for(flags);
        if !unknown.is_empty() {
            return Err(format!("flags that the family does not have: {}", unknown.join(", ")));
        }
        let key = (family.to_owned(), entry.to_owned(), want);
        if let Some(known) = self.compiled.borrow().get(&key) {
            return known.clone();
        }
        let read = || {
            let perm = best_permutation(self.pak.permutations().iter(), family, entry, want)
                .ok_or_else(|| format!("the shader cache has no {entry}"))?;
            if perm.masks.gl.unwrap_or(0) != want {
                return Err(format!("the shader cache has no {entry} with the flags of the material"));
            }
            let spirv = self.pak.read_spirv(perm).map_err(|e| format!("{}: {e}", perm.path))?;
            let hash = Sha256::digest(&spirv).iter().map(|b| format!("{b:02x}")).collect();
            Ok(Rc::new(Compiled { spirv, hash, rt: perm.masks.rt.unwrap_or(0) }))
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
            let (mut shaders, mut pixel_rt, mut vertex_rt) = (Vec::new(), 0, 0);
            for perm in self.pak.family(family) {
                let rt = perm.masks.rt.unwrap_or(0);
                match perm.stage {
                    Stage::Pixel => pixel_rt |= rt,
                    Stage::Vertex => {
                        vertex_rt |= rt;
                        let reflection = self.pak.reflect(perm).map_err(|e| format!("{}: {e}", perm.path))?;
                        shaders.push((perm.clone(), reflection));
                    }
                    _ => {}
                }
            }
            Ok(Rc::new(VertexShaders { shaders, shared_rt: pixel_rt & vertex_rt }))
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
    /// the same value of each runtime flag that both stages know. The pair
    /// is not unique, so all of them must agree.
    pub(crate) fn pixel_inputs(&self, family: &str, pixel: &Compiled) -> Result<BTreeMap<String, Component>, String> {
        let vertex = self.vertex_shaders(family)?;
        let consumer = reflect(&pixel.spirv).map_err(|e| e.to_string())?;
        let mut layouts = Vec::new();
        for (perm, reflection) in &vertex.shaders {
            let same_flags = (perm.masks.rt.unwrap_or(0) ^ pixel.rt) & vertex.shared_rt == 0;
            if same_flags && reflection.feeds(&consumer) {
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
