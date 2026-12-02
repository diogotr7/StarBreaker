//! The compiled shader of a material, and the shader source that gives the
//! parameter defaults, from the shader cache in the user's own game data.
//!
//! [`ShaderSource`] opens the cache one time for an export, and reads each
//! compiled shader one time.
//! [`ShaderSource::spirv`] gives the G-buffer pixel shader that a material
//! selects: the entry point that the binding table names, the generation
//! flags of the material ([`best_permutation`]), and no runtime flag.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::rc::Rc;

use sha2::{Digest, Sha256};

use starbreaker_shadercache::defaults::param_defaults;
use starbreaker_shadercache::{EXT_PAK, GenMasks, Permutation, ShaderPak, Stage, cfxb, hlsl, read_pak_entries};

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
}

/// One compiled shader.
pub(crate) struct Compiled {
    pub spirv: Vec<u8>,
    /// SHA-256 of the SPIR-V, in hex.
    pub hash: String,
}

impl ShaderSource {
    pub(crate) fn open(p4k: &Path) -> Result<Self, String> {
        let pak = ShaderPak::open_in_p4k(p4k).map_err(|e| format!("shader cache: {e}"))?;
        let ext = read_pak_entries(p4k, EXT_PAK).map_err(|e| format!("shader flag files: {e}"))?;
        let texts: Vec<(String, String)> =
            ext.iter().map(|(name, data)| (name.clone(), String::from_utf8_lossy(data).into_owned())).collect();
        let masks = GenMasks::from_ext_files(texts.iter().map(|(n, t)| (n.as_str(), t.as_str())));
        Ok(ShaderSource { pak, masks, decoded: RefCell::default(), defaults: RefCell::default(), compiled: RefCell::default() })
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
            Ok(Rc::new(Compiled { spirv, hash }))
        };
        let result = read();
        self.compiled.borrow_mut().insert(key, result.clone());
        result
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
