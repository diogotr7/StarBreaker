//! The compiled shader of a material, and the shader source that gives the
//! parameter defaults, from the shader cache in the user's own game data.
//!
//! [`ShaderSource`] opens the cache one time for an export, and reads each
//! compiled shader one time.
//! [`ShaderSource::spirv_selected`] gives the compiled pixel shader that a material
//! selects: the entry point that the binding table names, the generation
//! flags as the engine has them (the material's flags with the family's
//! texture rules, [`engine_flags`]; [`best_permutation`]), and the pass's
//! runtime flags.
//! [`EntryError`] distinguishes an absent entry from a read or flag error,
//! preserving the diagnostic when a main-view fallback is considered.
//! [`ShaderSource::pixel_inputs`] says what the inputs of that pixel shader
//! are, from the vertex shaders of the family that link to it, or in a pass
//! with tessellation from the domain shaders that they feed. Both probe paths
//! share twin selection; [`ShaderSource::pixel_inputs_with`] repeats the probe
//! with material uniform values. [`ShaderSource::per_triangle_leaves`] names
//! the pixel inputs that a geometry shader makes for each triangle
//! ([`geometry_made`]). [`ShaderSource::source_error`] says why a family's
//! source gives no defaults (a file that does not decode, [`family_defaults`]).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex, OnceLock};

use rayon::prelude::*;
use sha2::{Digest, Sha256};

use starbreaker_shadercache::defaults::{
    Technique, TextureDeclarations, effect_script, param_defaults, source_flag_carriers,
    source_flags, techniques, texture_declarations,
};
use starbreaker_shadercache::{
    Dependency, EXT_PAK, GenMask, GenMasks, Permutation, Reflection, ShaderPak, Stage, cfxb, hlsl, read_pak_entries_in,
    reflect,
};
use starbreaker_p4k::MappedP4k;
use starbreaker_shadergraph::Module;
use starbreaker_shadergraph::binding::Table;
use starbreaker_shadergraph::domain::{probe_tessellated, probe_tessellated_with_vertex_textures};
use starbreaker_shadergraph::vertex::{
    Assumption, Component, NO_VERTEX_SHADER, ObjectBits, Probed, UniformValue, VertexLayout, absent_streams, assumed, bind, buffers,
    textures,
};

/// Which vertex shaders a probe takes, in the order that they are tried: a
/// later one only when no vertex shader of the one before links.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Fallback {
    /// Those of a static mesh.
    Static,
    /// Also those that read a vertex stream that no mesh file has, which
    /// reads 0 ([`Probed::with_absent_streams`], WOR-1239).
    Absent,
    /// Those that read a texture: a value read from one is
    /// [`Component::VertexTexture`] ([`Probed::with_vertex_textures`],
    /// WOR-1335).
    Textured,
    /// Those of a model that is a grid of pictures, which read no vertex
    /// stream ([`Probed::of_pictures`], WOR-4939).
    Pictures,
}

/// What the table of a family says about the vertex shaders of a material.
#[derive(Clone, Copy)]
pub(crate) struct MeshRule<'t> {
    /// The textures that only move the mesh (`still_textures`), which read 0
    /// (WOR-4424).
    still: &'t BTreeMap<String, String>,
    /// The table is that of a model that is a grid of pictures
    /// (`Table::pictures`, WOR-4939).
    pictures: bool,
}

impl<'t> MeshRule<'t> {
    pub(crate) fn of(table: &'t Table) -> Self {
        MeshRule { still: &table.still_textures, pictures: table.pictures.is_some() }
    }
}

impl Fallback {
    /// The probes for a material with `rule`, in the order that they are tried.
    fn of(rule: MeshRule) -> &'static [Self] {
        if rule.pictures { &[Self::Pictures] } else { &[Self::Static, Self::Absent, Self::Textured] }
    }

    /// The vertex shader `module` ready to probe, if this fallback takes it.
    fn probe(self, module: &Module, rule: MeshRule) -> Result<Option<Probed>, starbreaker_shadergraph::Error> {
        match self {
            Self::Static => Probed::at_rest(module, false, rule.still),
            Self::Absent => Probed::at_rest(module, true, rule.still),
            Self::Textured => Probed::with_vertex_textures(module),
            Self::Pictures => Probed::of_pictures(module),
        }
    }

    /// [`Fallback::probe`] of a vertex shader that feeds the domain shader
    /// `domain`. Absent streams and still textures have no probe there, so
    /// [`Fallback::Absent`] takes the same shaders as [`Fallback::Static`].
    fn probe_tessellated(self, module: &Module, domain: &Module) -> Result<Option<Probed>, starbreaker_shadergraph::Error> {
        match self {
            Self::Static | Self::Absent => probe_tessellated(module, domain),
            Self::Textured => probe_tessellated_with_vertex_textures(module, domain),
            // One face has nothing to tessellate.
            Self::Pictures => Ok(None),
        }
    }
}

/// The words of a [`NO_VERTEX_SHADER`] refusal whose vertex shaders read a
/// texture, or a storage buffer that the engine fills at run time
/// (`runtime_buffers` of the table, `super::missing_data::runtime_buffer`;
/// Lightning `ScatteringQueryResults`, WOR-1135); `super::missing_data`
/// gives it its cause.
pub(crate) const VERTEX_TEXTURE: &str = "the vertex shaders compute a value for each vertex from a texture or a run-time buffer (";

/// The words of a [`NO_VERTEX_SHADER`] refusal whose vertex shaders read a
/// storage buffer (`starbreaker_shadergraph::vertex::buffers`), then the
/// buffers and `)`. A refusal, unless the table lists each buffer as filled
/// at run time (`super::missing_data::runtime_buffer`, WOR-1293).
pub(crate) const VERTEX_BUFFER: &str = "the vertex shaders read a storage buffer (";

/// The words of a [`NO_VERTEX_SHADER`] refusal whose vertex shaders each read
/// a vertex stream that no mesh file has
/// (`starbreaker_shadergraph::vertex::absent_streams`; `super::missing_data`
/// gives it its cause).
pub(crate) const VERTEX_STREAM: &str = "the vertex shaders read a vertex stream that no mesh file has (";

/// The words of a refusal for a graph that reads a pixel input that a
/// geometry shader makes for each triangle ([`geometry_made`];
/// `super::missing_data` gives it its cause).
pub(crate) const GEOMETRY_STAGE: &str = "the geometry shader computes pixel inputs for each triangle (";

/// The start of a refusal of the vertex stage: a vertex shader (with its
/// domain shader) that did not translate ([`ShaderSource::layout`],
/// [`ShaderSource::probed`]; `super::missing_data` reads the cause after it).
pub(crate) const VERTEX_STAGE: &str = "vertex shader ";

/// The words of a refusal for an entry point that the shader cache does not
/// have ([`no_entry_reason`]); with [`FOR_THE_FLAGS`], the cache has the entry
/// but not for the flags of the material (`super::missing_data` gives it its
/// cause).
pub(crate) const NO_ENTRY: &str = "the shader cache has no ";
/// See [`NO_ENTRY`].
pub(crate) const FOR_THE_FLAGS: &str = " with the flags of the material";

use super::glass_video::{self, EMISSIVE, FAMILY as GLASS_FAMILY, VIDEO as GLASS_VIDEO_FLAG};
use super::values::ParamDefaults;

/// The version of how a material gets its compiled shader and the inputs of
/// that shader, in the key of the export index. The index key has the
/// material and the identity of the shader cache files, not the compiled
/// shader, so it does not see a change to this code. A change to which
/// compiled shader a material selects (this module: [`best_permutation`],
/// the generation and runtime flags, [`ShaderSource::spirv_selected`]) or to its pixel
/// input binding ([`ShaderSource::pixel_inputs`],
/// `starbreaker_shadergraph::vertex::{classify, bind, assumed}`,
/// `starbreaker_shadergraph::domain`, the pixel sources of the binding table)
/// or to the parameter defaults that the shader source gives
/// (`starbreaker_shadercache::defaults`, and the decoder `hlsl::render`
/// that gives it the source text) or to the material values that a binding
/// reads (`super::texmod`: which texture matrices are static, WOR-1110;
/// the cells that move with time, WOR-1111) or
/// to what an empty texture slot reads (`super::textures::EmptySlot`: the
/// engine's default texture of the slot, WOR-1109) or to the reason of a
/// refusal (17: a vertex shader that reads a texture, WOR-1112; 18: the
/// default of `$BlendDetail`, WOR-1191, and the vertex shaders of a runtime
/// flag that no pixel shader of the entry names, WOR-1112; 19: the `.ext`
/// flags with other spacing, the vertex and domain entries of the Illum
/// techniques and the vertex-to-domain link check, WOR-1194; 20: a failed
/// proof whose math is undefined with the material's values,
/// `super::missing_data::with_undefined_math`, WOR-1199; 21: a pixel input
/// that a geometry shader makes for each triangle, [`GEOMETRY_STAGE`], WOR-1122;
/// 22: a vertex stream that no mesh file has, [`VERTEX_STREAM`], WOR-1123;
/// 23: the default of a Star Engine slot by its declared `TexUsage`,
/// `starbreaker_shadergraph::binding::USAGE_DEFAULTS`, WOR-1240; 24: the
/// `Albedo` and `Normal` uses of that table, WOR-1127; 25: a stencil-only
/// pass, `super::stencil`, WOR-1272; 26: the `Height` use of that table,
/// `flatHeight_displ`, WOR-1242; 27: the bits that a flag defined by the
/// source carries ([`material_mask`]) and the flag by which the table picks a
/// pass ([`cache_key_flags`], WOR-1132; 28: a vertex-stage loop whose trip
/// count depends on the inputs,
/// `starbreaker_shadergraph::translate::LOOP_TRIP_INPUTS`, WOR-1133; 29: a
/// fallback probe where a vertex stream that no mesh file has reads 0,
/// `starbreaker_shadergraph::vertex`, WOR-1239; 30: `White` for a declaration
/// with no `TexUsage`, `NO_USAGE_DEFAULT`, WOR-1239; 31: the `NORMAL` stream,
/// the identity rigid-skin bone, an element of a texture array, a vertex
/// shader that reads a run-time buffer, [`VERTEX_TEXTURE`], and the bit of an
/// always-defined flag, [`material_mask`], WOR-1135; 32: every case of the
/// `TexUsage` switch, WOR-1287; 33: `$BlendDetail` takes the switch's
/// `Detail` case, `GreyAlpha`, WOR-1295; 34: a storage buffer that a vertex
/// shader reads is named apart from its textures, [`VERTEX_BUFFER`],
/// WOR-1293; 35: the last probe, of the vertex shaders that read a texture,
/// [`Fallback::Textured`], WOR-1335; 36: only that probe names a texture
/// read `VertexTexture`, not the domain-shader probe, WOR-1335; 37: a
/// dynamic index into a vector or a matrix, so that probe takes more vertex
/// shaders, WOR-1354; 38: a missing `LayerBlend_V2` base layer is the
/// engine's default layer, a missing wear layer the base layer of its index,
/// WOR-1421; 39: a refusal for an input or a texture of a family whose
/// shader source does not decode names the decode error,
/// [`ShaderSource::source_error`], WOR-1462; 40: an empty texture slot that
/// the add-on edits (`SubMaterial::editable`) is the material's own image
/// input, not an engine texture, WOR-1671; 44: the specular words of a metal
/// layer have the layer's tint, WOR-2860; 45: the detail tiling of a layer
/// has the layer's own tiling, WOR-2861; 46: the wind parameters stay at
/// rest in the vertex stage, `still_uniforms` of the table, WOR-4054; 47: a pixel
/// input that is a function of the view angle, `Component::Facing`,
/// WOR-4065; 48: the textures that only move the mesh read 0 in the vertex
/// stage, `still_textures` of the table, WOR-4424; 49: the last probe also
/// takes a vertex shader before a domain shader, WOR-4771; 50: a value of the
/// object found by the texture of the vertex shader, the default block of an
/// `Organic` layer entry with no file, a UV scale whose parameter is off, and
/// the values in the bits of a vertex colour, WOR-4759; 51: the size of the
/// object in a UV scale, and the channels that a file of one or two channels
/// does not have, WOR-4758; 52: the channels of an uncompressed file, and a
/// signed file in each slot, WOR-4852; 53: the build of `Vegetation` for an
/// object that a planet places, `placed_build` of the table, a value that the
/// vertex shader makes from the words of the object, `Component::OfObject`, and
/// the zone of an instance, which is not rotated in the vertex stage, WOR-4833;
/// 54: a named slot (`$Diffuse`, `$Height`) takes the default of its `TexUsage`
/// too, WOR-4784; 55: the palette number of an `Organic` object is 0, a rock
/// with no ore, WOR-4895; 56: a grid of pictures, `pictures` of the table,
/// WOR-4939) gets a new number, so that old index entries are not
/// used again.
pub(crate) const SELECT_VERSION: u32 = 56;

const GLASS_PIXEL_ENTRY: &str = "GlassPBR_PS";

type CompiledKey = (String, String, u64, u64, u64, bool);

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
/// material in the pass of `entry`, and [`no_entry_reason`] says so. A flag
/// can remove an entry from the source (UIPlane `%RTT_COMPOSITE` has no
/// `UIPlanePS`), so it stays in the key of each entry.
///
/// `selected`: the pixel entry and the bits of the flag by which the binding
/// table picks its pass, as the technique does (`#if %MASK` draws
/// `ScopePBRMaskPS` in ScopePBR). The technique uses that flag, not the code
/// of the entry: when no cached shader of the entry has it, the key does not
/// either (`ScopePBRMaskPS` tests no flag, its key is empty).
pub(crate) fn cache_key_flags<'a>(
    perms: impl Iterator<Item = &'a Permutation> + Clone,
    family: &str,
    selected: Option<(&str, u64)>,
    want: u64,
) -> u64 {
    let used = |entry: Option<&str>| {
        perms
            .clone()
            .filter(|p| p.shader == family && p.stage == Stage::Pixel && entry.is_none_or(|entry| p.entry == entry))
            .fold(0, |used, p| used | p.masks.gl.unwrap_or(0))
    };
    let technique = selected.map_or(0, |(entry, bits)| bits & !used(Some(entry)));
    want & used(None) & !technique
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
/// gives the names of the flags in a mask. `selector`: the bits of the flag
/// by which the table picks the pass of `entry` ([`cache_key_flags`]).
pub(crate) fn no_entry_reason<'a>(
    perms: impl Iterator<Item = &'a Permutation> + Clone,
    family: &str,
    entry: &str,
    want: u64,
    selector: u64,
    names: impl Fn(u64) -> Vec<String>,
) -> String {
    let others: BTreeSet<&str> = perms
        .clone()
        .filter(|p| p.shader == family && p.stage == Stage::Pixel && p.masks.gl.unwrap_or(0) == want)
        .map(|p| p.entry.as_str())
        .collect();
    let reason = format!("{NO_ENTRY}{entry}{FOR_THE_FLAGS}");
    if !others.is_empty() {
        return format!(
            "{reason} (with these flags the cache has only: {})",
            others.into_iter().collect::<Vec<_>>().join(", ")
        );
    }
    let key = cache_key_flags(perms.clone(), family, Some((entry, selector)), want);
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
/// ([`tested_flags`]). `carried`: for each flag that the source defines, the
/// flags that the `#if` chains around the definition test
/// ([`source_flag_carriers`]).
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
///
/// A flag that the source defines and that has no bit of its own takes the
/// bits of the flags that the `#if` chains around its definition test: the
/// engine's mask of a defined flag is that of its conditions. ScopePBR
/// defines `%MONITOREFFECTS_HIGHTECH` under `#if !%MASK`; the flag file has
/// only `%MASK`, and the lens shader that tests the defined flag has the bit
/// of `%MASK` in its key, on a material without `%MASK`.
///
/// A flag that the source defines outside any `#if` is on for every
/// material. With no bit in the file the engine adds it with a bit of its own:
/// when it is the only such flag and the family's shaders test exactly one bit
/// that no flag of the file has, that is its bit. JumpPointTunnel defines
/// `%PN_TESSELLATION`, its flag file is empty, and each of its vertex shaders
/// has the bit 1 (WOR-1135). With more such flags or bits the bit is not known.
/// No source names that bit (the shaders only `#define` or `#undefine` the
/// flag), so the flag and the inferred bit are returned for the caller to
/// warn about (WOR-1293): a wrong guess then shows in the export log.
/// `#ifndef %FLAG` `#define %FLAG` (LayerBlend_V2
/// `%PARALLAX_OCCLUSION_MAPPING`) also defines the flag for every material.
/// When the shaders test no bit that the file does not name, such a flag
/// needs no bit and is not returned as dropped (WOR-2439). A flag that the
/// source does not define (a renamed flag) is still returned.
pub(crate) fn material_mask(
    file: Option<&GenMask>,
    tested: u64,
    flags: &[String],
    carried: &BTreeMap<String, BTreeSet<String>>,
    family: &str,
) -> Result<(u64, Vec<String>, Option<(String, u64)>), String> {
    match file {
        Some(file) => {
            let (mut want, mut dropped) = file.mask_for(flags);
            dropped.retain(|flag| {
                let conditions: Vec<String> = carried.get(flag.trim_start_matches('%')).into_iter().flatten().cloned().collect();
                let bits = file.mask_for(&conditions).0;
                want |= bits;
                bits == 0
            });
            // One flag defined outside any `#if` and one bit that the shaders
            // test and that the file names no flag for: the engine gave the
            // flag that bit (JumpPointTunnel `%PN_TESSELLATION`, WOR-1135).
            let named: Vec<String> = file.flags().into_iter().map(str::to_owned).collect();
            let unnamed = tested & !file.mask_for(&named).0;
            // Always defined: no condition, or only the flag itself
            // (`#ifndef %F` `#define %F`, LayerBlend_V2, WOR-2439).
            let always_defined = |flag: &String| {
                let name = flag.trim_start_matches('%');
                carried.get(name).is_some_and(|c| c.iter().all(|f| f == name))
            };
            let always: Vec<usize> = (0..dropped.len()).filter(|&i| always_defined(&dropped[i])).collect();
            let mut inferred = None;
            if let ([i], 1) = (always.as_slice(), unnamed.count_ones()) {
                want |= unnamed;
                inferred = Some((dropped.remove(*i), unnamed));
            } else if unnamed == 0 {
                // No bit is left for an always-defined flag: it is on in
                // every shader of the family and needs none.
                dropped.retain(|flag| !always_defined(flag));
            }
            Ok((want & tested, dropped, inferred))
        }
        None if tested == 0 => Ok((0, Vec::new(), None)),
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
    /// Decoded shader source by file stem, or why it does not decode.
    decoded: Mutex<HashMap<String, Result<String, String>>>,
    /// The parameter defaults by family and flags, or why the family's
    /// source does not give them ([`family_defaults`]).
    defaults: Mutex<HashMap<(String, BTreeSet<String>), Result<BTreeMap<String, Vec<f32>>, String>>>,
    /// The texture and the use that each texture of the source names, by family and flags.
    textures: Mutex<HashMap<(String, BTreeSet<String>), Arc<TextureDeclarations>>>,
    /// The flags after the source's own rules, by family and flags.
    source_flags: Mutex<HashMap<(String, BTreeSet<String>), BTreeSet<String>>>,
    /// The conditions of each flag that the source defines, by family and flags.
    carriers: Mutex<HashMap<(String, BTreeSet<String>), Arc<BTreeMap<String, BTreeSet<String>>>>>,
    /// The generation flags that each family tests ([`tested_flags`]).
    tested: Mutex<HashMap<String, u64>>,
    /// The compiled shader by family, entry point and flag mask. Many
    /// materials select the same one.
    /// The key also carries the pass selector and whether the glass gate is off.
    glass_video_unreachable: OnceLock<bool>,
    compiled: Mutex<HashMap<CompiledKey, Result<Arc<Compiled>, EntryError>>>,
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
    /// The same for each pixel entry point ([`feeding`]).
    entry_rt: HashMap<String, u64>,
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
    pub inactive_video_removed: bool,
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
            carriers: Mutex::default(),
            tested: Mutex::default(),
            glass_video_unreachable: OnceLock::new(),
            compiled: Mutex::default(),
            vertex: Mutex::default(),
            layouts: Mutex::default(),
            probed: Mutex::default(),
        })
    }

    /// The cache has a compiled shader of `family`. The engine looks up a
    /// shader by name without case.
    pub(crate) fn has_family(&self, family: &str) -> bool {
        self.pak.permutations().iter().any(|p| p.shader.eq_ignore_ascii_case(family))
    }

    /// The engine slot that each texture of `family` names with the flags
    /// `flags` (`Texture = $Opacity` gives `Opacity`), and the use that it
    /// states (`TexUsage = Height`; [`texture_declarations`]). A family whose
    /// source does not decode names no texture.
    pub(crate) fn texture_slots(&self, family: &str, flags: &[String]) -> Arc<TextureDeclarations> {
        let key = (family.to_owned(), flags.iter().cloned().collect::<BTreeSet<_>>());
        if let Some(known) = self.textures.lock().unwrap().get(&key) {
            return known.clone();
        }
        let t = Arc::new(texture_declarations(family, &|stem| self.source(stem), &key.1).unwrap_or_default());
        self.textures.lock().unwrap().insert(key, t.clone());
        t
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
        self.engine_flags_with_input(family, flags, slot, has).0
    }

    /// Also return the generation inputs after texture rules and before source rules.
    pub(super) fn engine_flags_with_input(
        &self,
        family: &str,
        flags: Vec<String>,
        slot: impl Fn(&str) -> Option<String>,
        has: impl Fn(&str) -> bool,
    ) -> (Vec<String>, BTreeSet<String>) {
        let mut flags = match self.masks.family(family).map(GenMask::dependencies).filter(|r| !r.is_empty()) {
            Some(rules) => {
                let textures = self.texture_slots(family, &flags);
                engine_flags(flags, rules, &textures.slots, slot, has)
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
        (flags, key.1)
    }

    /// The tags of the global script of `family` with the material's flags
    /// (`starbreaker_shadercache::defaults::effect_script`). A family whose
    /// source does not decode or walk has no tags.
    pub(crate) fn effect_script(&self, family: &str, flags: &[String]) -> Vec<String> {
        let flags: BTreeSet<String> = flags.iter().cloned().collect();
        effect_script(family, &|stem| self.source(stem), &flags).unwrap_or_default()
    }

    /// The techniques of `family` with the material's flags
    /// (`starbreaker_shadercache::defaults::techniques`). `None`: the source
    /// does not decode or walk.
    pub(crate) fn techniques(&self, family: &str, flags: &[String]) -> Option<BTreeMap<String, Technique>> {
        let flags: BTreeSet<String> = flags.iter().cloned().collect();
        techniques(family, &|stem| self.source(stem), &flags).ok()
    }

    /// True if the compiled shader has the runtime flag `name`.
    pub(crate) fn has_runtime_flag(&self, compiled: &Compiled, name: &str) -> bool {
        let Some(flags) = self.masks.family(RUNTIME_FLAGS) else { return false };
        let (bits, unknown) = flags.mask_for(&[name.to_owned()]);
        unknown.is_empty() && bits != 0 && compiled.rt & bits == bits
    }

    /// [`ShaderSource::spirv_selected`] with no selector. Only the tests use it.
    #[cfg(test)]
    pub(crate) fn spirv(
        &self,
        family: &str,
        entry: &str,
        flags: &[String],
        runtime: &[String],
    ) -> Result<Arc<Compiled>, EntryError> {
        let gate_off = !flags.iter().any(|name| glass_video::names_flag(name, EMISSIVE));
        self.spirv_selected(family, entry, flags, gate_off, runtime, None)
    }

    /// The compiled pixel shader of `entry` for a material of `family` with
    /// these generation flags, for an object that the game draws with the
    /// runtime flags `runtime`. The shader has exactly the generation flags
    /// that are in its cache key ([`cache_key_flags`]). It has the nearest
    /// runtime flags that the cache has: the cache holds only the
    /// combinations that the game used. [`Compiled::missing_runtime`] names
    /// the wanted flags that it does not have. When the binding table picks
    /// the pass by the generation flag `selector`, this picks it as the
    /// technique does ([`cache_key_flags`]).
    pub(crate) fn spirv_selected(
        &self,
        family: &str,
        entry: &str,
        flags: &[String],
        glass_gate_off: bool,
        runtime: &[String],
        selector: Option<&str>,
    ) -> Result<Arc<Compiled>, EntryError> {
        let selector = match (selector, self.masks.family(family)) {
            (Some(flag), Some(file)) => file.mask_for(&[flag.to_owned()]).0,
            _ => 0,
        };
        self.compiled_for(family, entry, flags, glass_gate_off, runtime, selector)
    }

    /// The conditions of each flag that the source of `family` defines with
    /// these flags ([`source_flag_carriers`]). A family whose source does
    /// not decode or walk defines none.
    fn carriers(&self, family: &str, flags: &[String]) -> Arc<BTreeMap<String, BTreeSet<String>>> {
        let key = (family.to_owned(), flags.iter().cloned().collect::<BTreeSet<_>>());
        if let Some(known) = self.carriers.lock().unwrap().get(&key) {
            return known.clone();
        }
        let c = Arc::new(source_flag_carriers(family, &|stem| self.source(stem), &key.1).unwrap_or_default());
        self.carriers.lock().unwrap().insert(key, c.clone());
        c
    }

    fn compiled_for(
        &self,
        family: &str,
        entry: &str,
        flags: &[String],
        glass_gate_off: bool,
        runtime: &[String],
        selector: u64,
    ) -> Result<Arc<Compiled>, EntryError> {
        let carried = self.carriers(family, flags);
        let (want, dropped, inferred) = material_mask(self.masks.family(family), self.tested(family), flags, &carried, family)?;
        // The runtime flags below come from the binding table, so an unknown
        // one there is an error of the table.
        let runtime_flags =
            self.masks.family(RUNTIME_FLAGS).ok_or_else(|| format!("no flag file {RUNTIME_FLAGS}"))?;
        let (want_rt, unknown) = runtime_flags.mask_for(runtime);
        if !unknown.is_empty() {
            return Err(EntryError::Invalid(format!("runtime flags that the game does not have: {}", unknown.join(", "))));
        }
        let allow_reduction = glass_gate_off
            && family == GLASS_FAMILY
            && entry == GLASS_PIXEL_ENTRY
            && dropped.is_empty()
            && inferred.is_none();
        let key = (family.to_owned(), entry.to_owned(), want, want_rt, selector, allow_reduction);
        if let Some(known) = self.compiled.lock().unwrap().get(&key) {
            return known.clone();
        }
        if !dropped.is_empty() {
            // Logged once per shader: a renamed flag of a new game build
            // would otherwise select another variant with no sign.
            log::warn!("{family} {entry}: material flags with no bit, left out: {}", dropped.join(", "));
        }
        if let Some((flag, bit)) = &inferred {
            // No source names this bit ([`material_mask`]): say which one was taken.
            log::warn!("{family} {entry}: {flag} has no bit in the flag file; took the one unnamed tested bit {bit:#x}");
        }
        let read = || {
            let perms = self.pak.permutations();
            let projected = cache_key_flags(perms.iter(), family, Some((entry, selector)), want);
            let nearest = best_permutation(perms.iter(), family, entry, projected, want_rt)
                .ok_or_else(|| EntryError::MissingEntry(format!("{NO_ENTRY}{entry}")))?;
            let perm = Some(nearest)
                .filter(|perm| perm.masks.gl.unwrap_or(0) == projected)
                .or_else(|| {
                    allow_reduction.then(|| self.proven_glass_variant(want, projected, selector, want_rt)).flatten()
                })
                .ok_or_else(|| {
                    let names = |mask| self.masks.family(family).map(|f| f.names(mask)).unwrap_or_default();
                    EntryError::MissingEntry(no_entry_reason(perms.iter(), family, entry, want, selector, names))
                })?;
            let spirv = self.pak.read_spirv(perm).map_err(|e| format!("{}: {e}", perm.path))?;
            let hash = Sha256::digest(&spirv).iter().map(|b| format!("{b:02x}")).collect();
            let rt = perm.masks.rt.unwrap_or(0);
            Ok(Arc::new(Compiled {
                spirv,
                hash,
                gl: want,
                rt,
                entry: entry.to_owned(),
                key: perm.masks.gl.unwrap_or(0),
                inactive_video_removed: perm.masks.gl.unwrap_or(0) != projected,
                missing_runtime: missing_flags(runtime_flags, runtime, rt),
            }))
        };
        let result = read();
        self.compiled.lock().unwrap().insert(key, result.clone());
        result
    }

    /// Select the exact reduced key if every runtime branch leaves video inactive.
    fn proven_glass_variant(&self, want: u64, projected: u64, selector: u64, want_rt: u64) -> Option<&Permutation> {
        let mask = self.masks.family(GLASS_FAMILY)?;
        let video = mask.bit(GLASS_VIDEO_FLAG)?;
        let emissive = mask.bit(EMISSIVE)?;
        let key = projected & !video;
        if !video.is_power_of_two() || !emissive.is_power_of_two() || video == emissive
            || projected & video == 0 || selector & video != 0
            || self.tested(GLASS_FAMILY) & emissive == 0 || (want | key) & emissive != 0
            || mask.dependencies().iter().any(|rule| {
                rule.set && glass_video::names_flag(&rule.flag, EMISSIVE) && rule.texture != "DecalOverlay"
            })
        {
            return None;
        }
        let reduced = best_permutation(self.pak.family(GLASS_FAMILY), GLASS_FAMILY, GLASS_PIXEL_ENTRY, key, want_rt)
            .filter(|perm| perm.masks.gl.unwrap_or(0) == key)?;
        self.glass_video_unreachable.get_or_init(|| glass_video::video_unreachable(&|stem| self.source(stem)))
            .then_some(reduced)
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
            let (mut pixel_rt, mut entry_rt) = (0, HashMap::<String, u64>::new());
            for p in self.pak.family(family).filter(|p| p.stage == Stage::Pixel) {
                pixel_rt |= p.masks.rt.unwrap_or(0);
                *entry_rt.entry(p.entry.clone()).or_default() |= p.masks.rt.unwrap_or(0);
            }
            // Each vertex shader of the family is read; on all threads.
            let vertex: Vec<&Permutation> = self
                .pak
                .family(family)
                .filter(|p| matches!(p.stage, Stage::Vertex | Stage::Domain | Stage::Geometry))
                .collect();
            let shaders = vertex
                .par_iter()
                .map(|perm| Ok(((*perm).clone(), self.pak.reflect(perm).map_err(|e| format!("{}: {e}", perm.path))?)))
                .collect::<Vec<Result<_, String>>>()
                // The first error in the order of the shaders, as on one thread.
                .into_iter()
                .collect::<Result<Vec<_>, String>>()?;
            let flags = VertexFlags::new(shaders.iter().map(|(perm, _)| perm));
            Ok(Arc::new(VertexShaders { shaders, pixel_rt, entry_rt, flags }))
        };
        let result = read();
        self.vertex.lock().unwrap().insert(family.to_owned(), result.clone());
        result
    }

    /// The outputs of the vertex shader `perm`, or with `domain` those of
    /// that domain shader when `perm` feeds it.
    /// `fallback` says which vertex shaders are probed ([`Fallback`]; a
    /// later one only for a pixel shader that no vertex shader of the one
    /// before feeds, [`ShaderSource::pixel_inputs`]). `rule` is that of the
    /// family of `perm`, or of its pictures, which have their own fallback, so
    /// it is not in the cache key.
    fn layout(
        &self,
        perm: &Permutation,
        domain: Option<&Permutation>,
        fallback: Fallback,
        rule: MeshRule,
    ) -> Result<Option<Arc<VertexLayout>>, String> {
        let key = fallback_key(layout_key(perm, domain), fallback);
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
                        fallback.probe_tessellated(&module, &domain).map(|p| p.map(|p| p.layout())).map_err(|e| e.to_string())
                    }
                    None => fallback.probe(&module, rule).map(|p| p.map(|p| p.layout())).map_err(|e| e.to_string()),
                }
            })?;
            Ok(layout.map(Arc::new))
        };
        let result = read().map_err(|e: String| match domain {
            Some(domain) => format!("{VERTEX_STAGE}{} with domain shader {}: {e}", perm.path, domain.path),
            None => format!("{VERTEX_STAGE}{}: {e}", perm.path),
        });
        self.layouts.lock().unwrap().insert(key, result.clone());
        result
    }

    /// The vertex shader `perm` (with `domain`, that domain shader when
    /// `perm` feeds it) translated and ready to probe; cached as
    /// [`ShaderSource::layout`] (also `fallback`).
    fn probed(
        &self,
        perm: &Permutation,
        domain: Option<&Permutation>,
        fallback: Fallback,
        rule: MeshRule,
    ) -> Result<Option<Arc<Probed>>, String> {
        let key = fallback_key(layout_key(perm, domain), fallback);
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
                        fallback.probe_tessellated(&module, &domain).map_err(|e| e.to_string())
                    }
                    None => fallback.probe(&module, rule).map_err(|e| e.to_string()),
                }
            })?;
            Ok(probed.map(Arc::new))
        };
        let result = read().map_err(|e: String| format!("{VERTEX_STAGE}{key}: {e}"));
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
        rule: MeshRule,
        pixel: &Compiled,
        uniform: UniformValue,
        moving: &dyn Fn(&str) -> bool,
        of_object: ObjectBits,
    ) -> Result<BTreeMap<String, Component>, String> {
        with_vertex_twins(pixel.rt, || self.twin_runtime_flags(family, pixel), |rt| {
            let vertex = self.vertex_shaders(family)?;
            let pairs = feeding(&vertex, vertex_entry, domain_entry, pixel, rt)?;
            let mut layouts = Vec::new();
            // As `pixel_inputs_for`: each fallback only when no vertex
            // shader of the one before links.
            for &fallback in Fallback::of(rule) {
                for (perm, domain) in &pairs {
                    if let Some(probed) = self.probed(perm, *domain, fallback, rule)? {
                        layouts.push(probed.layout_of_object(uniform, moving, of_object));
                    }
                }
                if !layouts.is_empty() {
                    break;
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
    /// ([`Fallback::probe_tessellated`]). The runtime flag of the tessellation keeps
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
        rule: MeshRule,
        pixel: &Compiled,
    ) -> Result<(BTreeMap<String, Component>, BTreeMap<String, Vec<Assumption>>), String> {
        with_vertex_twins(pixel.rt, || self.twin_runtime_flags(family, pixel), |rt| {
            self.pixel_inputs_for(family, vertex_entry, domain_entry, pixel, vertex_instance, rule, rt)
        })
    }

    /// The SPIR-V of the vertex shaders that feed `pixel`, for a test that runs them.
    #[cfg(test)]
    pub(crate) fn feeding_spirv(&self, family: &str, vertex_entry: Option<&str>, pixel: &Compiled) -> Vec<Vec<u8>> {
        let vertex = self.vertex_shaders(family).unwrap();
        let pairs = feeding(&vertex, vertex_entry, None, pixel, pixel.rt).unwrap();
        pairs.iter().map(|(perm, _)| self.pak.read_spirv(perm).unwrap()).collect()
    }

    /// The pixel input leaves of `pixel` that a geometry shader makes for each
    /// triangle ([`geometry_made`]); empty when no geometry shader feeds it.
    /// The vertex probe binds them to what the vertex shader writes there,
    /// which the geometry stage replaces, so they have no binding.
    pub(crate) fn per_triangle_leaves(&self, family: &str, pixel: &Compiled) -> Result<BTreeSet<String>, String> {
        let vertex = self.vertex_shaders(family)?;
        let consumer = reflect(&pixel.spirv).map_err(|e| e.to_string())?;
        let entry_known = vertex.entry_rt.get(&pixel.entry).copied().unwrap_or(0);
        let made = [vertex.pixel_rt, entry_known]
            .into_iter()
            .find_map(|known| geometry_made(&vertex.shaders, &vertex.flags, pixel.gl, pixel.rt, known, &consumer));
        let Some(made) = made else { return Ok(BTreeSet::new()) };
        let module = Module::parse(&pixel.spirv).map_err(|e| e.to_string())?;
        let inputs = starbreaker_shadergraph::vertex::pixel_inputs(&module).map_err(|e| e.to_string())?;
        Ok(inputs
            .iter()
            .filter(|(location, _, _)| made.contains(location))
            .flat_map(|(_, name, count)| (0..*count).map(move |i| starbreaker_shadergraph::vertex::input_leaf(name, *count, i)))
            .collect())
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
        rule: MeshRule,
        rt: u64,
    ) -> Result<(BTreeMap<String, Component>, BTreeMap<String, Vec<Assumption>>), String> {
        let vertex = self.vertex_shaders(family)?;
        let pairs = feeding(&vertex, vertex_entry, domain_entry, pixel, rt)?;
        // The layout of each, on all threads, in the order of the shaders.
        let layouts_of = |fallback: Fallback| -> Result<Vec<Arc<VertexLayout>>, String> {
            Ok(pairs
                .par_iter()
                .map(|(perm, domain)| self.layout(perm, *domain, fallback, rule))
                .collect::<Vec<_>>()
                .into_iter()
                .collect::<Result<Vec<_>, String>>()?
                .into_iter()
                .flatten()
                .collect())
        };
        // No vertex shader of a static mesh links: those that read a stream
        // that no mesh file has, which reads 0 (`starbreaker_shadergraph::vertex`,
        // WOR-1239); if none links either, those that read a texture, whose
        // values from it have no binding (WOR-1335). A pixel shader with a
        // static vertex shader never gets here.
        let mut layouts = Vec::new();
        for &fallback in Fallback::of(rule) {
            layouts = layouts_of(fallback)?;
            if !layouts.is_empty() || pairs.is_empty() {
                break;
            }
        }
        if layouts.is_empty() && !pairs.is_empty() {
            return Err(self.no_static_vertex_shader(&pairs)?);
        }
        let module = Module::parse(&pixel.spirv).map_err(|e| e.to_string())?;
        let layouts: Vec<&VertexLayout> = layouts.iter().map(Arc::as_ref).collect();
        Ok((bind(&module, &layouts, vertex_instance)?, assumed(&module, &layouts)?))
    }

    /// Why no vertex shader of `pairs` (each links to the pixel shader) is
    /// that of a static mesh: [`NO_VERTEX_SHADER`], and the textures and
    /// run-time buffers that they read if one reads one. Such a shader computes a value for
    /// each vertex from a texture (`%TERRAIN_BLENDING` of Illum: the colour of
    /// the planet's ground under the vertex, from the planet's textures), and
    /// the graph has no per-vertex input for it. Else, when each of them reads
    /// a vertex stream that no mesh file has ([`absent_streams`]; UIPlane
    /// `AACOORDS`), those streams: the game data has no value for them.
    fn no_static_vertex_shader(&self, pairs: &[(&Permutation, Option<&Permutation>)]) -> Result<String, String> {
        let (mut read, mut buffers_read, mut absent, mut each_absent) =
            (BTreeSet::new(), BTreeSet::new(), BTreeSet::new(), true);
        for (perm, _) in pairs {
            let spirv = self.pak.read_spirv(perm).map_err(|e| e.to_string())?;
            let module = Module::parse(&spirv).map_err(|e| e.to_string())?;
            read.extend(textures(&module).map_err(|e| e.to_string())?);
            buffers_read.extend(buffers(&module).map_err(|e| e.to_string())?);
            let streams = absent_streams(&module);
            each_absent &= !streams.is_empty();
            absent.extend(streams);
        }
        Ok(no_static_reason(&read, &buffers_read, each_absent.then_some(&absent)))
    }

    fn source(&self, stem: &str) -> Option<String> {
        self.decoded(stem).ok()
    }

    /// The decoded source of the bin `stem`, or why it does not read or decode.
    fn decoded(&self, stem: &str) -> Result<String, String> {
        if let Some(text) = self.decoded.lock().unwrap().get(stem) {
            return text.clone();
        }
        let text = self
            .pak
            .read_shader_bin(stem)
            .map_err(|e| e.to_string())
            .and_then(|bytes| cfxb::parse(&bytes).map_err(|e| e.to_string()))
            .and_then(|bin| hlsl::decode(&bin).map_err(|e| e.to_string()));
        self.decoded.lock().unwrap().insert(stem.to_owned(), text.clone());
        text
    }

    /// The parameter defaults of `family` with `flags`, or why its source
    /// does not give them ([`family_defaults`]).
    fn family_defaults(&self, family: &str, flags: &BTreeSet<String>) -> Result<BTreeMap<String, Vec<f32>>, String> {
        let key = (family.to_owned(), flags.clone());
        if let Some(d) = self.defaults.lock().unwrap().get(&key) {
            return d.clone();
        }
        let d = family_defaults(family, &|stem| self.decoded(stem), flags);
        self.defaults.lock().unwrap().insert(key, d.clone());
        d
    }

    /// Why the source of `family` with `flags` gives no defaults, texture
    /// declarations or flag rules: a file that does not decode (a new
    /// shader cache version, WOR-1455) or that the walk does not read. `None`:
    /// the source walks.
    pub(crate) fn source_error(&self, family: &str, flags: &BTreeSet<String>) -> Option<String> {
        self.family_defaults(family, flags).err()
    }
}

/// The parameter defaults of `family` with `flags` ([`param_defaults`]) from
/// the files that `decode` gives. On failure, the reason names the first
/// file that does not decode and its error, else the walk's error.
pub(crate) fn family_defaults(
    family: &str,
    decode: &dyn Fn(&str) -> Result<String, String>,
    flags: &BTreeSet<String>,
) -> Result<BTreeMap<String, Vec<f32>>, String> {
    let failed: Mutex<Option<(String, String)>> = Mutex::default();
    let sources = |stem: &str| {
        decode(stem)
            .map_err(|why| {
                failed.lock().unwrap().get_or_insert((stem.to_owned(), why));
            })
            .ok()
    };
    match param_defaults(family, &sources, flags) {
        Ok(d) => Ok(d.into_iter().map(|(name, p)| (name, p.values)).collect()),
        Err(e) => Err(match failed.into_inner().unwrap() {
            Some((stem, why)) if stem == family => format!("the {family} shader source does not decode: {why}"),
            Some((stem, why)) => format!("the {family} shader source does not decode: its include {stem}: {why}"),
            None => format!("the {family} shader source does not walk: {e}"),
        }),
    }
}

/// The words of [`ShaderSource::no_static_vertex_shader`]: the storage
/// buffers that the vertex shaders read ([`VERTEX_BUFFER`]), else the
/// textures that they `read`, else the vertex streams that no mesh file has
/// (`absent`, when each vertex shader reads one), else [`NO_VERTEX_SHADER`].
pub(crate) fn no_static_reason(
    read: &BTreeSet<String>,
    buffers: &BTreeSet<String>,
    absent: Option<&BTreeSet<String>>,
) -> String {
    let list = |names: &BTreeSet<String>| names.iter().map(String::as_str).collect::<Vec<_>>().join(", ");
    match absent {
        _ if !buffers.is_empty() => format!("{NO_VERTEX_SHADER}: {VERTEX_BUFFER}{})", list(buffers)),
        _ if !read.is_empty() => format!("{NO_VERTEX_SHADER}: {VERTEX_TEXTURE}{})", list(read)),
        Some(absent) => format!("{NO_VERTEX_SHADER}: {VERTEX_STREAM}{})", list(absent)),
        None => NO_VERTEX_SHADER.to_owned(),
    }
}

/// The refusal of a graph that, with the material's values, still reads a
/// value that a vertex shader reads from the textures `read`
/// ([`Component::VertexTexture`], WOR-1335): the words of
/// [`ShaderSource::no_static_vertex_shader`] for those textures, so it has
/// the same cause (`per_vertex_value`).
pub(crate) fn vertex_texture_reason(read: &[String]) -> String {
    no_static_reason(&read.iter().cloned().collect(), &BTreeSet::new(), None)
}

/// The cache key of a probe of `fallback`.
fn fallback_key(key: String, fallback: Fallback) -> String {
    match fallback {
        Fallback::Static => key,
        Fallback::Absent => format!("{key} [absent streams read 0]"),
        Fallback::Textured => format!("{key} [vertex textures]"),
        Fallback::Pictures => format!("{key} [pictures]"),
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

/// The locations that a geometry shader of `shaders` makes for a pixel shader
/// with the inputs `consumer`, compiled from the same material flags `gl`
/// (with the pixel's runtime flags `rt`; `pixel_known` as in
/// [`VertexFlags::feeds`]): its outputs at a location that it has no input
/// for. The technique binds a geometry stage only under some flags (UIMesh:
/// `#if (%OPAQUE_WIREFRAME || %VERT_DOTS) GeometryShader = UIMeshGS`), so the
/// cache has one only for those flags. `UIMeshGS` passes each vertex output
/// through and adds the three corners of the triangle (`TRI_POS_OS_*`,
/// `nointerpolation`): one value for each triangle, which replaces what the
/// vertex shader writes at those locations. `None`: no geometry shader feeds it.
pub(crate) fn geometry_made(
    shaders: &[(Permutation, Reflection)],
    flags: &VertexFlags,
    gl: u64,
    rt: u64,
    pixel_known: u64,
    consumer: &Reflection,
) -> Option<BTreeSet<u32>> {
    let (_, geometry) = shaders.iter().find(|(perm, reflection)| {
        perm.stage == Stage::Geometry && flags.feeds(perm, gl, rt, pixel_known) && reflection.feeds(consumer)
    })?;
    let passed: BTreeSet<u32> = geometry.inputs.iter().map(|i| i.location).collect();
    Some(geometry.outputs.iter().map(|o| o.location).filter(|l| !passed.contains(l)).collect())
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
    let found = feeding_known(vertex, vertex_entry, domain_entry, pixel, &consumer, rt, vertex.pixel_rt);
    if !found.is_empty() {
        return Ok(found);
    }
    // A runtime flag that no pixel shader of this entry point has in its
    // name does not tell the draw's value. The cache holds only what the
    // game drew: when only vertex shaders with such a flag set link, the game
    // drew the material with it (Illum: `%_RT_ALPHABLEND`, which no
    // `IlluminationPS` names, WOR-1112). They must still agree.
    let entry_known = vertex.entry_rt.get(&pixel.entry).copied().unwrap_or(0);
    Ok(feeding_known(vertex, vertex_entry, domain_entry, pixel, &consumer, rt, entry_known))
}

/// [`feeding`] with the runtime flags `pixel_known` of the pixel shaders.
fn feeding_known<'v>(
    vertex: &'v VertexShaders,
    vertex_entry: Option<&str>,
    domain_entry: Option<&str>,
    pixel: &Compiled,
    consumer: &Reflection,
    rt: u64,
    pixel_known: u64,
) -> Vec<(&'v Permutation, Option<&'v Permutation>)> {
    let same_flags = |perm: &Permutation| vertex.flags.feeds(perm, pixel.gl, rt, pixel_known);
    let domains: Vec<&(Permutation, Reflection)> = vertex
        .shaders
        .iter()
        .filter(|(perm, reflection)| {
            perm.stage == Stage::Domain
                && domain_entry.is_some_and(|entry| perm.entry == entry)
                && same_flags(perm)
                && reflection.feeds(consumer)
        })
        .collect();
    // With a domain stage the vertex shader links to the hull shader,
    // not to the pixel shader.
    let feeding: Vec<&(Permutation, Reflection)> = vertex
        .shaders
        .iter()
        .filter(|(perm, reflection)| {
            perm.stage == Stage::Vertex
                && of_pass(perm, vertex_entry)
                && same_flags(perm)
                && (!domains.is_empty() || reflection.feeds(consumer))
        })
        .collect();
    if domains.is_empty() {
        feeding.iter().map(|(v, _)| (v, None)).collect()
    } else {
        // A pair links only if the vertex shader gives each control point
        // that the domain shader reads. Both techniques of Illum draw with
        // `IllumDS`, so the cache name does not tell the vertex shader of a
        // domain shader: the `IllumDS` of `%_RT_OBJECT_TINT` reads a tint
        // that the `IlluminationVS` without the flag does not write (WOR-1194).
        domains
            .iter()
            .flat_map(|(d, dr)| {
                feeding.iter().filter(|(_, vr)| vr.feeds_patch(dr)).map(move |(v, _)| (v, Some(d)))
            })
            .collect()
    }
}

impl ParamDefaults for ShaderSource {
    fn defaults(&self, family: &str, flags: &BTreeSet<String>) -> BTreeMap<String, Vec<f32>> {
        // A family whose source does not walk has no defaults: a parameter
        // that the material file does not have is then an input with no
        // value, and its refusal names why ([`ShaderSource::source_error`],
        // `super::Shared::with_source_reason`).
        self.family_defaults(family, flags).unwrap_or_default()
    }
}

/// Retry only a missing static vertex binding (also one whose vertex shaders
/// read a texture) with pixel programs proved to be twins. A different
/// binding error must remain visible.
fn with_vertex_twins<T>(
    rt: u64,
    twins: impl FnOnce() -> Result<Vec<u64>, String>,
    mut inputs: impl FnMut(u64) -> Result<T, String>,
) -> Result<T, String> {
    let first = inputs(rt);
    let missing = |r: &Result<T, String>| r.as_ref().is_err_and(|e| e.starts_with(NO_VERTEX_SHADER));
    if missing(&first) {
        for rt in twins()? {
            let twin = inputs(rt);
            if !missing(&twin) {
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
    #[ignore = "requires the LIVE shader cache in SC_DATA_P4K"]
    fn live_glass_selects_the_proven_variant() {
        let path = std::env::var_os("SC_DATA_P4K").expect("set SC_DATA_P4K to the LIVE archive");
        let p4k = MappedP4k::open(path).expect("open LIVE archive");
        let source = ShaderSource::open(&p4k).expect("open LIVE shader cache");
        let generation = source.masks.family(GLASS_FAMILY).unwrap();
        let names = |mask| {
            generation.names(mask).into_iter().map(|name| name.trim_start_matches('%').to_owned()).collect::<Vec<_>>()
        };
        // 19 Dec LIVE keys for Gladiator (WOR-2989) and Terrapin (WOR-3032).
        for (material, reduced) in [(0xb20600, 0x920600), (0x302201, 0x102201)] {
            let flags = names(material);
            let pixel = source.spirv(GLASS_FAMILY, GLASS_PIXEL_ENTRY, &flags, &[]).unwrap();
            assert_eq!(pixel.gl, material);
            assert_eq!(pixel.key, reduced);
            assert!(pixel.inactive_video_removed);

            // Closing the gate proof must not reuse the compiled memo entry.
            assert!(matches!(
                source.spirv_selected(GLASS_FAMILY, GLASS_PIXEL_ENTRY, &flags, false, &[], None),
                Err(EntryError::MissingEntry(_))
            ));
        }

        let video = generation.bit(GLASS_VIDEO_FLAG).unwrap();
        let exact = source.pak.family(GLASS_FAMILY)
            .filter(|perm| perm.stage == Stage::Pixel && perm.entry == GLASS_PIXEL_ENTRY)
            .filter_map(|perm| perm.masks.gl)
            .find(|mask| mask & video != 0)
            .expect("LIVE cache has a compiled video variant");
        let exact_pixel = source.spirv(GLASS_FAMILY, GLASS_PIXEL_ENTRY, &names(exact), &[]).unwrap();
        assert_eq!(exact_pixel.key, exact);
        assert!(!exact_pixel.inactive_video_removed);
    }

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

    fn stage_var(location: u32) -> starbreaker_shadercache::reflect::StageVar {
        starbreaker_shadercache::reflect::StageVar { location, name: format!("var{location}"), ty: "float3".to_owned() }
    }

    fn reflection(inputs: &[u32], outputs: &[u32]) -> Reflection {
        Reflection {
            entry_points: Vec::new(),
            bindings: Vec::new(),
            inputs: inputs.iter().copied().map(stage_var).collect(),
            outputs: outputs.iter().copied().map(stage_var).collect(),
        }
    }

    fn shader(entry: &str, stage: Stage, gl: u64) -> Permutation {
        Permutation {
            path: format!("Demo@{entry}({gl:x})"),
            shader: "Demo".to_owned(),
            entry: entry.to_owned(),
            stage,
            api: "Vulkan".to_owned(),
            masks: starbreaker_shadercache::Masks { gl: Some(gl), rt: Some(0), mdv: None },
        }
    }

    #[test]
    fn a_geometry_shader_of_the_material_flags_makes_the_inputs_that_it_does_not_pass_through() {
        // Synthetic flags: generation flag 1 binds a geometry stage (as
        // UIMesh `%OPAQUE_WIREFRAME` binds `UIMeshGS`). It writes the pixel
        // input at location 3, one value for each triangle.
        let shaders = vec![
            (shader("DemoVS", Stage::Vertex, 0), reflection(&[], &[0, 1])),
            (shader("DemoVS", Stage::Vertex, 1), reflection(&[], &[0, 1])),
            (shader("DemoGS", Stage::Geometry, 1), reflection(&[0, 1], &[0, 1, 3])),
        ];
        let flags = VertexFlags::new(shaders.iter().map(|(p, _)| p));
        let with_triangle = reflection(&[0, 1, 3], &[]);
        let made = geometry_made(&shaders, &flags, 1, 0, 0, &with_triangle);
        assert_eq!(made, Some(BTreeSet::from([3])));
        // Without the flag the pass has no geometry stage.
        assert_eq!(geometry_made(&shaders, &flags, 0, 0, 0, &reflection(&[0, 1], &[])), None);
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
