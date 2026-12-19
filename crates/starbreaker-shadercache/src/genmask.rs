//! Shader generation-mask bits, read from the shipped `.ext` property files.
//!
//! Every shader template ships a `<Family>.ext` describing its material
//! properties and the bit each one occupies in that family's generation mask:
//!
//! ```text
//! Property
//! {
//!     Name = %NORMAL_MAP
//!     Mask = 0x1
//!     …
//! }
//! ```
//!
//! Bits are **per family**: the same flag name sits on different bits in
//! different templates (e.g. `%ANIM_GLOW` is one bit in HardSurface and another
//! in Illum), so tables are never merged. [`GenMasks`] holds one [`GenMask`] per
//! `.ext` file, looked up by family name.
//!
//! A property can also carry a texture rule ([`Dependency`]):
//! `DependencySet = $TEX_<texture>` turns the flag on when the material has
//! that texture, `DependencyReset = $TEX_<texture>` turns it off when it does
//! not. [`GenMask`] keeps them in the order of the file.
//!
//! `.ext` files live in `Engine\ShaderCache_EXT.pak` inside `Data.p4k`, so the
//! flag→bit tables are data the user already owns; nothing is baked in.

use std::collections::HashMap;

/// One shader family's flag name → mask bit table.
#[derive(Debug, Clone, Default)]
pub struct GenMask {
    bits: HashMap<String, u64>,
    /// The texture rules of the flags, in the order of the file.
    dependencies: Vec<Dependency>,
}

/// A flag that a texture of the material sets or clears. The property of
/// the flag in the `.ext` file has `DependencySet = $TEX_<texture>` (the
/// engine sets the flag when the material has that texture) or
/// `DependencyReset = $TEX_<texture>` (the engine clears it when the material
/// does not have that texture). `<texture>` is the name that a texture of
/// the shader source names in `Texture = $<texture>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dependency {
    /// The flag, without `%`.
    pub flag: String,
    /// The texture, without `$TEX_`.
    pub texture: String,
    /// True for `DependencySet`, false for `DependencyReset`.
    pub set: bool,
}

fn parse_hex(text: &str) -> Option<u64> {
    let text = text.trim();
    match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        Some(hex) => u64::from_str_radix(hex, 16).ok(),
        None => text.parse().ok(),
    }
}

impl GenMask {
    /// Parse one `.ext` file.
    pub fn parse(text: &str) -> Self {
        let mut bits = HashMap::new();
        let mut dependencies = Vec::new();
        let mut name: Option<String> = None;
        let mut mask: Option<u64> = None;
        let mut rules: Vec<(String, bool)> = Vec::new();
        for line in text.lines() {
            // The files do not space alike (Illum `Name =  %OCEAN_SWAY`,
            // tabs) and can end a line with a `//` comment.
            let line = line.split_once("//").map_or(line, |(code, _)| code).trim();
            if let Some((key, value)) = line.split_once('=').map(|(k, v)| (k.trim(), v.trim())) {
                match key {
                    "Name" => name = value.strip_prefix('%').map(str::to_owned),
                    "Mask" => mask = parse_hex(value),
                    "DependencySet" | "DependencyReset" => {
                        for texture in value.split(['|', ' ', '\t']).filter_map(|t| t.strip_prefix("$TEX_")) {
                            rules.push((texture.to_owned(), key == "DependencySet"));
                        }
                    }
                    _ => {}
                }
            } else if line == "}" {
                if let (Some(n), Some(m)) = (name.take(), mask.take()) {
                    for (texture, set) in rules.drain(..) {
                        dependencies.push(Dependency { flag: n.clone(), texture, set });
                    }
                    bits.insert(n, m);
                }
                rules.clear();
            }
        }
        Self { bits, dependencies }
    }

    /// The bit for a flag name (accepts an optional leading `%`).
    pub fn bit(&self, flag: &str) -> Option<u64> {
        self.bits.get(flag.trim_start_matches('%')).copied()
    }

    /// OR the bits for a set of flags, returning the mask plus any flags this
    /// family does not define.
    pub fn mask_for(&self, flags: &[String]) -> (u64, Vec<String>) {
        let mut mask = 0u64;
        let mut unknown = Vec::new();
        for flag in flags {
            match self.bit(flag) {
                Some(bit) => mask |= bit,
                None => unknown.push(flag.clone()),
            }
        }
        (mask, unknown)
    }

    /// The texture rules of the flags ([`Dependency`]).
    pub fn dependencies(&self) -> &[Dependency] {
        &self.dependencies
    }

    /// The names of the flags in `mask`, in the order of their bits. A bit
    /// with no name is given in hex.
    pub fn names(&self, mask: u64) -> Vec<String> {
        let mut named: Vec<(u64, String)> =
            self.bits.iter().filter(|(_, bit)| **bit & mask != 0).map(|(n, b)| (*b, format!("%{n}"))).collect();
        named.sort();
        let known = named.iter().fold(0, |all, (bit, _)| all | bit);
        let mut names: Vec<String> = named.into_iter().map(|(_, n)| n).collect();
        if mask & !known != 0 {
            names.push(format!("0x{:x}", mask & !known));
        }
        names
    }

    /// Number of flags known.
    pub fn len(&self) -> usize {
        self.bits.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bits.is_empty()
    }

    /// Every known flag, ascending.
    pub fn flags(&self) -> Vec<&str> {
        let mut v: Vec<&str> = self.bits.keys().map(String::as_str).collect();
        v.sort_unstable();
        v
    }
}

/// Per-family generation-mask tables, keyed by `.ext` file stem.
#[derive(Debug, Clone, Default)]
pub struct GenMasks {
    /// lowercase family -> (family as spelled in the file name, table)
    families: HashMap<String, (String, GenMask)>,
}

impl GenMasks {
    /// Build from `(entry path, text)` pairs; entries that are not `.ext`
    /// files are ignored. The family name is the file stem.
    pub fn from_ext_files<'a>(files: impl IntoIterator<Item = (&'a str, &'a str)>) -> Self {
        let mut families = HashMap::new();
        for (path, text) in files {
            let file = path.rsplit(['/', '\\']).next().unwrap_or(path);
            let Some(stem) = file
                .strip_suffix(".ext")
                .or_else(|| file.strip_suffix(".EXT"))
            else {
                continue;
            };
            families.insert(stem.to_ascii_lowercase(), (stem.to_owned(), GenMask::parse(text)));
        }
        Self { families }
    }

    /// The table of one shader family (case-insensitive), if it ships one.
    pub fn family(&self, name: &str) -> Option<&GenMask> {
        self.families.get(&name.to_ascii_lowercase()).map(|(_, m)| m)
    }

    /// Family names, ascending.
    pub fn families(&self) -> Vec<&str> {
        let mut v: Vec<&str> = self.families.values().map(|(n, _)| n.as_str()).collect();
        v.sort_unstable();
        v
    }
}
