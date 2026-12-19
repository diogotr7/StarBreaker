//! The shader keyword grammar: token id -> keyword text for `FXB1` shader bins.
//!
//! Keyword ids are positions in the engine's parser token list, so any keyword
//! CIG inserts shifts every id after it. A stale grammar therefore decodes a
//! stream into plausible but wrong text, and structural checks cannot tell
//! (most shifted ids still resolve). The only reliable selector observed is the
//! bin's **cache version word** (`FXB1` header): across every build examined it
//! changes exactly when the grammar does.
//!
//! So each grammar ships in `grammar/cache-<version>.txt`, bound to its
//! version, one per game build in use (LIVE and PTU; [`SUPPORTED_CACHE_VERSIONS`]).
//! A cache version whose table is proven unchanged maps onto an existing file.
//! [`for_cache_version`] hands out the grammar of exactly that version and
//! refuses every other one; there is no fallback and no guessing.
//!
//! Grammar text format: one token per line, `id<TAB>text`, the id decimal or
//! `0x`-prefixed; blank lines and `#` comments are ignored.

use std::collections::HashMap;
use std::sync::OnceLock;

use crate::error::ShaderCacheError;

/// A keyword grammar: token id -> keyword text.
#[derive(Debug, Clone, Default)]
pub struct Grammar {
    map: HashMap<u32, String>,
}

impl Grammar {
    /// Parse a grammar file.
    pub fn parse(text: &str) -> Result<Self, ShaderCacheError> {
        let mut map = HashMap::new();
        for (n, line) in text.lines().enumerate() {
            let line = line.trim_end();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((id, token)) = line.split_once('\t') else {
                return Err(ShaderCacheError::MalformedGrammar(n + 1));
            };
            let id = id.trim();
            let id = match id.strip_prefix("0x").or_else(|| id.strip_prefix("0X")) {
                Some(hex) => u32::from_str_radix(hex, 16),
                None => id.parse::<u32>(),
            }
            .map_err(|_| ShaderCacheError::MalformedGrammar(n + 1))?;
            map.insert(id, token.to_owned());
        }
        Ok(Self { map })
    }

    /// Look up a syntax token.
    pub fn get(&self, id: u32) -> Option<&str> {
        self.map.get(&id).map(String::as_str)
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// Every id in this grammar, ascending.
    pub fn ids(&self) -> Vec<u32> {
        let mut v: Vec<u32> = self.map.keys().copied().collect();
        v.sort_unstable();
        v
    }
}

/// Cache version words with a shipped grammar, oldest first: 0x00B222BE
/// (4.10), 0x00CC58EA (5.0 PTU, P4 13405004) and 0x00CC82FA (5.0 PTU, P4
/// 13461600). The bins of one build all carry one word.
pub const SUPPORTED_CACHE_VERSIONS: [u32; 3] = [0x00B2_22BE, 0x00CC_58EA, 0x00CC_82FA];

/// Index into [`SHIPPED_TEXT`] for each entry of [`SUPPORTED_CACHE_VERSIONS`].
/// A new cache version whose keyword table is proven unchanged reuses the
/// table it was checked against (grammar/README.md, "Provenance").
const GRAMMAR_OF_VERSION: [usize; 3] = [0, 1, 1];

const SHIPPED_TEXT: [&str; 2] =
    [include_str!("../grammar/cache-00b222be.txt"), include_str!("../grammar/cache-00cc58ea.txt")];

/// The grammar for a shader bin's cache version, or an error naming the
/// version and those this build supports.
pub fn for_cache_version(version: u32) -> Result<&'static Grammar, ShaderCacheError> {
    static SHIPPED: [OnceLock<Grammar>; 2] = [OnceLock::new(), OnceLock::new()];
    let Some(v) = SUPPORTED_CACHE_VERSIONS.iter().position(|&v| v == version) else {
        return Err(ShaderCacheError::UnsupportedCacheVersion { found: version, supported: &SUPPORTED_CACHE_VERSIONS });
    };
    let i = GRAMMAR_OF_VERSION[v];
    Ok(SHIPPED[i].get_or_init(|| Grammar::parse(SHIPPED_TEXT[i]).expect("the shipped grammar files are well formed")))
}
