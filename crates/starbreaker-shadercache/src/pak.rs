//! Lazy access to the shipped Vulkan shader cache.
//!
//! Nothing is extracted up front. The central directory of
//! `Engine\ShaderCache_Vulkan.pak` — a plain ZIP that `Data.p4k` stores
//! uncompressed — is parsed once with [`starbreaker_p4k::parse_entries_in_range`],
//! and individual permutations are read positionally, from the p4k itself, only
//! when asked for.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{File, OpenOptions};
use std::path::Path;

use starbreaker_p4k::{MappedP4k, P4kArchive, P4kEntry, parse_entries_in_range};

use crate::error::ShaderCacheError;
use crate::name::{self, Permutation, Stage};
use crate::reflect::{Reflection, ResourceClass};
use crate::shcb::{self, Shcb};

/// The Vulkan shader cache inside `Data.p4k`.
pub const VULKAN_PAK: &str = r"Engine\ShaderCache_Vulkan.pak";

/// Shader template property definitions inside `Data.p4k`.
pub const EXT_PAK: &str = r"Engine\ShaderCache_EXT.pak";

/// The entry of the pak `name` (`VULKAN_PAK`, `EXT_PAK`) in `Data.p4k`.
pub fn pak_entry<'a>(p4k: &'a MappedP4k, name: &str) -> Result<&'a P4kEntry, ShaderCacheError> {
    p4k.entry_case_insensitive(name)
        .or_else(|| p4k.entry_case_insensitive(&name.replace('\\', "/")))
        .ok_or_else(|| ShaderCacheError::EntryNotFound(name.to_owned()))
}

/// Read every entry of a secondary pak stored inside `Data.p4k`.
///
/// Used for the `.ext` template/property files, which carry the flag→bit table
/// for the shader generation mask.
pub fn read_pak_entries(
    p4k: impl AsRef<Path>,
    entry_name: &str,
) -> Result<Vec<(String, Vec<u8>)>, ShaderCacheError> {
    read_pak_entries_in(&MappedP4k::open(p4k)?, entry_name)
}

fn open_embedded_pak(
    p4k: &MappedP4k,
    entry: &P4kEntry,
) -> Result<(File, u64, u64), ShaderCacheError> {
    if entry.compression_method != 0 {
        return Err(ShaderCacheError::UnsupportedCompression(
            entry.compression_method,
        ));
    }
    if entry.is_encrypted {
        return Err(ShaderCacheError::MalformedZip(
            "encrypted embedded shader pak is not supported",
        ));
    }
    let file = OpenOptions::new().read(true).open(p4k.path())?;
    let base = P4kArchive::data_offset_in_file(&file, entry)?;
    Ok((file, base, entry.compressed_size))
}

/// [`read_pak_entries`] from a `Data.p4k` that is already open.
pub fn read_pak_entries_in(
    p4k: &MappedP4k,
    entry_name: &str,
) -> Result<Vec<(String, Vec<u8>)>, ShaderCacheError> {
    let entry = pak_entry(p4k, entry_name)?;
    if entry.compression_method != 0 || entry.is_encrypted {
        let bytes = p4k.read(entry)?;
        let pak = P4kArchive::from_bytes(&bytes)?;
        let mut out = Vec::with_capacity(pak.entries().len());
        for e in pak.entries() {
            if !e.name.ends_with('/') {
                out.push((e.name.clone(), pak.read(e)?));
            }
        }
        return Ok(out);
    }

    let (file, base, size) = open_embedded_pak(p4k, entry)?;
    let mut reader = file.try_clone()?;
    let entries = parse_entries_in_range(&mut reader, base, size, None)?;

    let mut out = Vec::with_capacity(entries.len());
    for e in &entries {
        if !e.name.ends_with('/') {
            out.push((e.name.clone(), P4kArchive::read_from_file_at(&file, e)?));
        }
    }
    Ok(out)
}

/// A shader cache archive with its permutations indexed.
pub struct ShaderPak {
    api: String,
    cfxib: HashMap<String, usize>,
    file: File,
    entries: Vec<P4kEntry>,
    perms: Vec<Permutation>,
    /// exact entry name -> entry index
    by_path: HashMap<String, usize>,
}

impl ShaderPak {
    fn build(file: File, base: u64, size: u64) -> Result<Self, ShaderCacheError> {
        let mut reader = file.try_clone()?;
        let entries = parse_entries_in_range(&mut reader, base, size, None)?;

        let mut perms = Vec::new();
        let mut by_path = HashMap::new();
        let mut cfxib = HashMap::new();
        let mut api = String::new();
        for (i, entry) in entries.iter().enumerate() {
            let name = entry.name.replace('\\', "/");
            if let Some(rest) = name.strip_prefix("Shaders/CFXIB/") {
                if let Some((api_dir, file)) = rest.split_once('/') {
                    if api.is_empty() {
                        api = api_dir.to_owned();
                    }
                    if let Some((stem, _ext)) = file.rsplit_once('.') {
                        cfxib.entry(stem.to_owned()).or_insert(i);
                    }
                }
                continue;
            }
            if let Some(p) = name::parse(&entry.name) {
                by_path.insert(p.path.clone(), i);
                perms.push(p);
            }
        }
        Ok(Self {
            api,
            cfxib,
            file,
            entries,
            perms,
            by_path,
        })
    }

    /// Shader API directory the cache was built for (`Vulkan`).
    pub fn api(&self) -> &str {
        &self.api
    }

    /// Names of the extracted shader-bin descriptors (`.cfxb` / `.cfib` stems).
    pub fn shader_bins(&self) -> impl Iterator<Item = &str> {
        self.cfxib.keys().map(String::as_str)
    }

    /// The extension (`cfxb` effect / `cfib` include) of shader-bin `stem`.
    /// Stems are case-sensitive: `Common` (effect) and `common` (include)
    /// are different files.
    pub fn shader_bin_ext(&self, stem: &str) -> Option<&str> {
        let idx = *self.cfxib.get(stem)?;
        self.entries[idx].name.rsplit_once('.').map(|(_, ext)| ext)
    }

    /// Read a `.cfxb` / `.cfib` descriptor by stem (e.g. `Decal`, `common`).
    /// An exact stem wins. Else the one stem that is equal with another case:
    /// a shader source can name an include with another case than the file
    /// (`#include shadeLib` for `ShadeLib`), and the game's file system does
    /// not see the case. Two such stems and no exact one: not found.
    pub fn read_shader_bin(&self, stem: &str) -> Result<Vec<u8>, ShaderCacheError> {
        let not_found = || ShaderCacheError::EntryNotFound(stem.to_owned());
        let idx = match self.cfxib.get(stem) {
            Some(&idx) => idx,
            None => {
                let mut fits = self.cfxib.iter().filter(|(name, _)| name.eq_ignore_ascii_case(stem));
                match (fits.next(), fits.next()) {
                    (Some((_, &idx)), None) => idx,
                    _ => return Err(not_found()),
                }
            }
        };
        Ok(P4kArchive::read_from_file_at(&self.file, &self.entries[idx])?)
    }

    /// Open a `.pak` that has already been extracted to disk.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, ShaderCacheError> {
        let file = OpenOptions::new().read(true).open(path)?;
        let size = file.metadata()?.len();
        Self::build(file, 0, size)
    }

    /// Open the Vulkan shader cache in place, without extracting it.
    pub fn open_in_p4k(path: impl AsRef<Path>) -> Result<Self, ShaderCacheError> {
        Self::open_in_mapped(&MappedP4k::open(path)?)
    }

    /// [`ShaderPak::open_in_p4k`] from a `Data.p4k` that is already open.
    pub fn open_in_mapped(p4k: &MappedP4k) -> Result<Self, ShaderCacheError> {
        let entry = pak_entry(p4k, VULKAN_PAK)?;
        let (file, base, size) = open_embedded_pak(p4k, entry)?;
        Self::build(file, base, size)
    }

    /// Every indexed permutation.
    pub fn permutations(&self) -> &[Permutation] {
        &self.perms
    }

    pub fn len(&self) -> usize {
        self.perms.len()
    }

    pub fn is_empty(&self) -> bool {
        self.perms.is_empty()
    }

    /// Every permutation of one shader entry point (all mask variants).
    pub fn variants<'a>(
        &'a self,
        shader: &'a str,
        entry: &'a str,
    ) -> impl Iterator<Item = &'a Permutation> + 'a {
        self.perms
            .iter()
            .filter(move |p| p.shader == shader && p.entry == entry)
    }

    /// All permutations of one shader family.
    pub fn family<'a>(&'a self, shader: &'a str) -> impl Iterator<Item = &'a Permutation> + 'a {
        self.perms.iter().filter(move |p| p.shader == shader)
    }

    /// Read the raw `SHCB` block for exactly this permutation.
    pub fn read_block(&self, perm: &Permutation) -> Result<Vec<u8>, ShaderCacheError> {
        let idx = *self
            .by_path
            .get(&perm.path)
            .ok_or_else(|| ShaderCacheError::EntryNotFound(perm.path.clone()))?;
        Ok(P4kArchive::read_from_file_at(&self.file, &self.entries[idx])?)
    }

    /// Read a permutation's SPIR-V module (validated).
    pub fn read_spirv(&self, perm: &Permutation) -> Result<Vec<u8>, ShaderCacheError> {
        let block = self.read_block(perm)?;
        let Shcb { payload, .. } = shcb::spirv_payload(&block)?;
        Ok(payload.to_vec())
    }

    /// Read and reflect one permutation.
    pub fn reflect(
        &self,
        perm: &Permutation,
    ) -> Result<crate::reflect::Reflection, ShaderCacheError> {
        let spirv = self.read_spirv(perm)?;
        crate::reflect::reflect(&spirv)
    }

    /// Pick the permutation of one stage that best matches a wanted mask.
    ///
    /// 1. **Mask fit:** fewest wanted bits missing from the permutation's `GL`
    ///    mask, then fewest extra bits.
    /// 2. **Among equally fitting entry points**, the one that reads the most
    ///    material state (per-material uniform members + per-material
    ///    textures), then the most bindings overall. A family compiles several
    ///    passes under one mask — main, depth/G-buffer, shadow, shared helpers
    ///    — and the main material pass reads the most; helpers read none. This
    ///    reflects one variant per tied entry point.
    /// 3. Entry name, only so the result is deterministic.
    ///
    /// Use it for the stage that anchors a pass (pixel, compute); pick the
    /// stages feeding it with [`Self::select_linked`]. Returns the permutation
    /// with its number of missing and extra bits.
    pub fn select_stage(
        &self,
        family: &str,
        stage: Stage,
        want: u64,
    ) -> Result<Option<(&Permutation, u32, u32)>, ShaderCacheError> {
        self.select(family, stage, want, None)
    }

    /// Pick the permutation of `stage` that feeds `consumer` — the next stage
    /// of the same pass, e.g. the vertex shader for a chosen pixel shader.
    ///
    /// Only candidates whose located outputs supply every located input of
    /// `consumer` (same location and type) qualify; a pipeline cannot link
    /// otherwise. Among those, the ranking of [`Self::select_stage`] applies,
    /// falling back to looser mask fits until one links. `None` when no
    /// permutation of `stage` links.
    pub fn select_linked(
        &self,
        family: &str,
        stage: Stage,
        want: u64,
        consumer: &Permutation,
    ) -> Result<Option<(&Permutation, u32, u32)>, ShaderCacheError> {
        let consumer = self.reflect(consumer)?;
        self.select(family, stage, want, Some(&consumer))
    }

    fn select(
        &self,
        family: &str,
        stage: Stage,
        want: u64,
        consumer: Option<&Reflection>,
    ) -> Result<Option<(&Permutation, u32, u32)>, ShaderCacheError> {
        // Fit level -> one variant per entry point (variants sharing an entry
        // and mask differ only in runtime masks).
        let mut levels: BTreeMap<(u32, u32), Vec<&Permutation>> = BTreeMap::new();
        let mut seen = HashSet::new();
        for perm in self
            .perms
            .iter()
            .filter(|p| p.shader == family && p.stage == stage)
        {
            let gl = perm.masks.gl.unwrap_or(0);
            if seen.insert((perm.entry.as_str(), gl)) {
                let fit = ((want & !gl).count_ones(), (gl & !want).count_ones());
                levels.entry(fit).or_default().push(perm);
            }
        }

        for (fit, candidates) in levels {
            let mut entries = HashSet::new();
            let mut best: Option<(&Permutation, (usize, usize))> = None;
            for perm in candidates {
                if !entries.insert(perm.entry.as_str()) {
                    continue;
                }
                let r = self.reflect(perm)?;
                if consumer.is_some_and(|c| !r.feeds(c)) {
                    continue;
                }
                let material = r
                    .uniform_blocks(ResourceClass::PerMaterial)
                    .map(|b| b.members.len())
                    .sum::<usize>()
                    + r.textures(ResourceClass::PerMaterial).count();
                let score = (material, r.bindings.len());
                let better = best.is_none_or(|(cur, cur_score)| {
                    score > cur_score || (score == cur_score && perm.entry < cur.entry)
                });
                if better {
                    best = Some((perm, score));
                }
            }
            if let Some((perm, _)) = best {
                return Ok(Some((perm, fit.0, fit.1)));
            }
        }
        Ok(None)
    }

    /// Pick the pixel permutation that best matches a wanted generation mask.
    pub fn select_pixel(
        &self,
        family: &str,
        want: u64,
    ) -> Result<Option<(&Permutation, u32, u32)>, ShaderCacheError> {
        self.select_stage(family, Stage::Pixel, want)
    }
}


