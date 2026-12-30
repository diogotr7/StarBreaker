//! Shader-cache helpers for the `shader_*` MCP tools: the game's Vulkan shader
//! cache ([`Shaders`], over `starbreaker-shadercache`), opened lazily per
//! `Data.p4k`, and the text helpers that make decoded HLSL readable.
//!
//! - [`Shaders::list`] (`shader_list`): the shader bins, effects (`.cfxb`) and
//!   includes (`.cfib`).
//! - [`Shaders::source`] (`shader_source`): one bin decoded to HLSL, filtered
//!   ([`grep`]) or windowed ([`window`]).
//! - [`Shaders::search`] (`shader_search`): a bounded search across bins or
//!   within one exact bin.
//! - [`Shaders::reflect`] (`shader_reflect`): a family's entries, or one
//!   entry's permutations and a variant's SPIR-V reflection.
//! - [`statements`]: decoded source (whole functions on one line) split into
//!   one statement per line at `;`, `{` and `}`, preprocessor lines kept.
//! - [`grep`]: statements containing a needle (case-insensitive), each with
//!   `context` statements around it, numbered as in [`statements`].
//! - [`window`]: statements `start..start + max`, numbered.
//!
//! Decoded shader source is game content: these tools return it to the
//! caller and never write it anywhere.

use std::collections::BTreeMap;
use std::io::{self, Write};

use rmcp::schemars;
use starbreaker_p4k::MappedP4k;
use starbreaker_shadercache::{SUPPORTED_CACHE_VERSIONS, ShaderPak, cfxb, hlsl};

/// Default and maximum number of statements a `shader_source` call returns.
const DEFAULT_LINES: usize = 200;
const MAX_LINES: usize = 2000;
/// Default and maximum hits `shader_search` returns.
const DEFAULT_HITS: usize = 50;
const MAX_HITS: usize = 500;

// Host-side limits on user input, decoded statements and serialized replies.
const MAX_QUERY_BYTES: usize = 1024;
const MAX_STATEMENTS: usize = 100_000;
const MAX_REPLY_BYTES: usize = 256 * 1024;
const MAX_SEARCH_BYTES: u64 = 64 * 1024 * 1024;
const MAX_SEARCH_BINS: usize = 2048;
const MAX_LIST_ROWS: usize = 2000;
const OUTPUT_LIMIT: &str = "Shader response exceeds the byte limit. Narrow the query or request fewer rows.";

#[derive(Default)]
struct Reply(Vec<u8>);

impl Write for Reply {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > MAX_REPLY_BYTES - self.0.len() {
            return Err(io::Error::other(OUTPUT_LIMIT));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Reply {
    fn finish(self) -> String {
        String::from_utf8(self.0).expect("shader replies are UTF-8")
    }
}

fn json_reply(value: impl serde::Serialize) -> String {
    let mut reply = Reply::default();
    match serde_json::to_writer_pretty(&mut reply, &value) {
        Ok(()) => reply.finish(),
        Err(e) => e.to_string(),
    }
}

#[derive(serde::Serialize)]
struct ReflectionReply<'a> {
    listed: Vec<&'a str>,
    masks: ReflectionMasks,
    permutations: usize,
    reflected: &'a str,
    reflection: ReflectionResult,
}

#[derive(serde::Serialize)]
struct ReflectionMasks {
    gl: Option<String>,
    mdv: Option<String>,
    rt: Option<String>,
}

#[derive(serde::Serialize)]
#[serde(untagged)]
enum ReflectionResult {
    Reflected(starbreaker_shadercache::reflect::Reflection),
    Failed { error: String },
}

fn check_query(query: &str) -> Result<(), &'static str> {
    if query.len() > MAX_QUERY_BYTES {
        return Err("Shader query exceeds 1024 bytes.");
    }
    Ok(())
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct ShaderListRequest {
    #[schemars(description = "Optional case-insensitive substring filter on the bin name (e.g. 'decal', 'layer').")]
    pub filter: Option<String>,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct ShaderSourceRequest {
    #[schemars(description = "Shader bin name: an effect (e.g. 'HardSurface', 'MeshDecal') or an include (e.g. 'layerLib', 'common'). Exact case wins; otherwise matched case-insensitively.")]
    pub name: String,
    #[schemars(description = "Optional case-insensitive text to find; returns only matching statements with context.")]
    pub grep: Option<String>,
    #[schemars(description = "Statements of context around each grep hit (default 3).")]
    pub context: Option<u32>,
    #[schemars(description = "Without grep: first statement to return, 1-based (default 1).")]
    pub start: Option<u32>,
    #[schemars(description = "Maximum statements to return (default 200, max 2000).")]
    pub max_lines: Option<u32>,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct ShaderSearchRequest {
    #[schemars(description = "Case-insensitive text to find across decoded shader bins (e.g. 'MeshInvBounds', 'void SetGBufferBlending').")]
    pub query: String,
    #[schemars(description = "Maximum hits (default 50, max 500).")]
    pub limit: Option<u32>,
    #[schemars(description = "Optional exact, case-sensitive bin stem from shader_list. Search only this bin to reach it directly within the work budget.")]
    pub bin: Option<String>,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct ShaderReflectRequest {
    #[schemars(description = "Shader family (effect name, e.g. 'HardSurface').")]
    pub family: String,
    #[schemars(description = "Entry point (e.g. 'HardSurfaceZPassPS'). Omit to list the family's entries.")]
    pub entry: Option<String>,
    #[schemars(description = "Optional substring of the permutation path picking the variant to reflect (e.g. 'GL908', 'RT0').")]
    pub variant: Option<String>,
    #[schemars(description = "Maximum permutation paths listed (default 20, max 500).")]
    pub limit: Option<u32>,
}

/// The shader cache of one `Data.p4k`.
pub struct Shaders {
    pak: ShaderPak,
}

impl Shaders {
    /// Open the Vulkan shader cache inside `p4k`.
    pub fn open(p4k: &MappedP4k) -> Result<Shaders, String> {
        let pak = ShaderPak::open_in_mapped(p4k).map_err(|e| format!("shader cache: {e}"))?;
        Ok(Shaders { pak })
    }

    /// Bin `name`: the exact stem, else its one case-insensitive match.
    fn stem(&self, name: &str) -> Result<String, String> {
        if self.pak.shader_bin_ext(name).is_some() {
            return Ok(name.to_owned());
        }
        let mut hits = self.pak.shader_bins().filter(|s| s.eq_ignore_ascii_case(name));
        match (hits.next(), hits.next()) {
            (Some(one), None) => Ok(one.to_owned()),
            (None, _) => Err(format!("no shader bin named '{name}' (see shader_list)")),
            _ => Err(format!("'{name}' is ambiguous: give the exact case")),
        }
    }

    fn decode(&self, stem: &str) -> Result<String, String> {
        let raw = self.pak.read_shader_bin(stem).map_err(|e| e.to_string())?;
        let bin = cfxb::parse(&raw).map_err(|e| e.to_string())?;
        hlsl::decode(&bin).map_err(|e| e.to_string())
    }

    /// The shader bins, effects and includes, optionally filtered.
    pub fn list(&self, filter: Option<&str>) -> String {
        if let Err(error) = check_query(filter.unwrap_or_default()) {
            return error.to_owned();
        }
        let filter = filter.map(str::to_lowercase);
        let (mut effects, mut includes) = (Vec::new(), Vec::new());
        let mut bytes = 0;
        for stem in self.pak.shader_bins() {
            if filter.as_ref().is_some_and(|f| !stem.to_lowercase().contains(f)) {
                continue;
            }
            bytes += stem.len();
            if bytes > MAX_REPLY_BYTES || effects.len() + includes.len() == MAX_LIST_ROWS {
                return OUTPUT_LIMIT.to_owned();
            }
            match self.pak.shader_bin_ext(stem) {
                Some("cfib") => includes.push(stem),
                _ => effects.push(stem),
            }
        }
        json_reply(serde_json::json!({
            "api": self.pak.api(),
            "grammar_cache_versions": SUPPORTED_CACHE_VERSIONS.map(|v| format!("{v:#010x}")),
            "effects": effects,
            "includes": includes,
        }))
    }

    /// One bin decoded, filtered by `grep` or windowed.
    pub fn source(&self, req: &ShaderSourceRequest) -> String {
        for input in [Some(req.name.as_str()), req.grep.as_deref()].into_iter().flatten() {
            if let Err(error) = check_query(input) {
                return error.to_owned();
            }
        }
        let stem = match self.stem(&req.name) {
            Ok(s) => s,
            Err(e) => return e,
        };
        let source = match self.decode(&stem) {
            Ok(source) => source,
            Err(e) => return e,
        };
        let lines = match statements(&source) {
            Ok(lines) => lines,
            Err(e) => return e.to_owned(),
        };
        let max = req.max_lines.map_or(DEFAULT_LINES, |m| (m as usize).min(MAX_LINES));
        let ext = self.pak.shader_bin_ext(&stem).unwrap_or("");
        let mut reply = Reply::default();
        if writeln!(reply, "// {stem}.{ext}: {} statements (up to {max} shown)", lines.len()).is_err() {
            return OUTPUT_LIMIT.to_owned();
        }
        let result = match &req.grep {
            Some(needle) => grep(&lines, needle, req.context.map_or(3, |c| (c as usize).min(MAX_LINES)))
                .take(max)
                .try_for_each(|row| write_row(&mut reply, row)),
            None => window(&lines, req.start.map_or(1, |s| s as usize), max)
                .try_for_each(|row| write_row(&mut reply, Some(row))),
        };
        if result.is_err() { OUTPUT_LIMIT.to_owned() } else { reply.finish() }
    }

    /// Search all bins in stem order or search one exact bin within the same limits.
    pub fn search(&self, req: &ShaderSearchRequest) -> String {
        let query = &req.query;
        if let Err(error) = check_query(query) {
            return error.to_owned();
        }
        if query.is_empty() {
            return "Enter a nonempty shader search query.".to_owned();
        }
        let bin = req.bin.as_deref();
        if let Some(bin) = bin {
            if let Err(error) = check_query(bin) {
                return error.to_owned();
            }
            if self.pak.shader_bin_ext(bin).is_none() {
                return "Shader bin not found. Use the exact stem from shader_list.".to_owned();
            }
        }
        let limit = req.limit.map_or(DEFAULT_HITS, |l| (l as usize).min(MAX_HITS));
        let needle = query.to_lowercase();
        let mut remaining = MAX_SEARCH_BYTES;
        let (mut total, mut shown, mut failed) = (0usize, 0usize, 0usize);
        let mut limited = false;
        let mut reply = Reply::default();
        let all_bins = self.pak.shader_bins().take_while(|_| bin.is_none());
        let bins = bin.into_iter().chain(all_bins);
        for (i, stem) in bins.enumerate() {
            let cost = self.pak.shader_bin_read_cost(stem).unwrap_or(u64::MAX);
            if i == MAX_SEARCH_BINS || cost > remaining {
                limited = true;
                break;
            }
            remaining -= cost;
            let Ok(source) = self.decode(stem) else {
                failed += 1;
                continue;
            };
            if source.len() as u64 > remaining {
                limited = true;
                break;
            }
            remaining -= source.len() as u64;
            let Ok(lines) = statements(&source) else {
                failed += 1;
                continue;
            };
            for (i, line) in lines.iter().enumerate() {
                if line.to_lowercase().contains(&needle) {
                    total += 1;
                    if shown < limit {
                        let checkpoint = reply.0.len();
                        if writeln!(reply, "{stem}:{}: {line}", i + 1).is_err() {
                            reply.0.truncate(checkpoint);
                            limited = true;
                            break;
                        }
                        shown += 1;
                    }
                }
            }
            if limited {
                break;
            }
        }
        // The summary is itself bounded by MAX_QUERY_BYTES and fixed counters.
        let suffix = if limited { " (search stopped at a resource limit)" } else { "" };
        let mut summary = format!("{total} hits for '{query}' ({shown} shown, {failed} bins did not decode){suffix}\n");
        if summary.len() + reply.0.len() > MAX_REPLY_BYTES {
            return OUTPUT_LIMIT.to_owned();
        }
        summary.push_str(&reply.finish());
        summary
    }

    /// A family's entries, or one entry's permutations and a variant's reflection.
    pub fn reflect(&self, req: &ShaderReflectRequest) -> String {
        for input in [Some(req.family.as_str()), req.entry.as_deref(), req.variant.as_deref()].into_iter().flatten() {
            if let Err(error) = check_query(input) {
                return error.to_owned();
            }
        }
        let mut perms = self.pak.family(&req.family).peekable();
        if perms.peek().is_none() {
            return format!("no permutations of family '{}' (see shader_list)", req.family);
        }
        let Some(entry) = &req.entry else {
            let mut entries = BTreeMap::new();
            for p in perms {
                *entries.entry((p.entry.as_str(), format!("{:?}", p.stage))).or_insert(0usize) += 1;
                if entries.len() > MAX_LIST_ROWS {
                    return OUTPUT_LIMIT.to_owned();
                }
            }
            if entries.keys().map(|(name, _)| name.len()).sum::<usize>() > MAX_REPLY_BYTES {
                return OUTPUT_LIMIT.to_owned();
            }
            let rows: Vec<_> = entries.into_iter().map(|((e, st), n)|
                serde_json::json!({ "entry": e, "stage": st, "permutations": n })).collect();
            return json_reply(rows);
        };
        let mut matching = perms
            .filter(|p| &p.entry == entry && req.variant.as_ref().is_none_or(|v| p.path.contains(v.as_str())))
            .peekable();
        let Some(&first) = matching.peek() else {
            return format!("no permutation of {}@{entry} matches", req.family);
        };
        let limit = req.limit.map_or(20, |l| (l as usize).min(MAX_HITS));
        let mut listed = Vec::new();
        let mut count = 0;
        let mut bytes = 0;
        for p in matching {
            if listed.len() < limit {
                bytes += p.path.len();
                if bytes > MAX_REPLY_BYTES {
                    return OUTPUT_LIMIT.to_owned();
                }
                listed.push(p.path.as_str());
            }
            count += 1;
        }
        let reflection = match self.pak.reflect(first) {
            Ok(value) => ReflectionResult::Reflected(value),
            Err(error) => ReflectionResult::Failed {
                error: error.to_string(),
            },
        };
        let hex = |mask: Option<u64>| mask.map(|mask| format!("{mask:x}"));
        json_reply(ReflectionReply {
            listed,
            masks: ReflectionMasks {
                gl: hex(first.masks.gl),
                mdv: hex(first.masks.mdv),
                rt: hex(first.masks.rt),
            },
            permutations: count,
            reflected: &first.path,
            reflection,
        })
    }
}

/// Split decoded HLSL into one statement per line without copying the text.
fn statements<'a>(source: &'a str) -> Result<Vec<&'a str>, &'static str> {
    let mut out = Vec::new();
    let mut push = |s: &'a str| {
        let s = s.trim();
        if !s.is_empty() {
            if out.len() == MAX_STATEMENTS {
                return Err("Shader exceeds the statement limit.");
            }
            out.push(s);
        }
        Ok(())
    };
    for line in source.lines() {
        if line.trim_start().starts_with('#') {
            push(line)?;
            continue;
        }
        let mut start = 0;
        for (i, c) in line.match_indices([';', '{', '}']) {
            if c == "}" {
                push(&line[start..i])?;
                push("}")?;
            } else {
                push(&line[start..i + 1])?;
            }
            start = i + 1;
        }
        push(&line[start..])?;
    }
    Ok(out)
}

/// Merge intersecting context windows and yield borrowed numbered rows.
fn grep<'a>(lines: &'a [&'a str], needle: &str, context: usize) -> impl Iterator<Item = Option<(usize, &'a str)>> {
    let needle = needle.to_lowercase();
    let mut windows: Vec<(usize, usize)> = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if !line.to_lowercase().contains(&needle) {
            continue;
        }
        let (start, end) = (i.saturating_sub(context), i.saturating_add(context).min(lines.len() - 1));
        match windows.last_mut() {
            Some(last) if start <= last.1 + 1 => last.1 = last.1.max(end),
            _ => windows.push((start, end)),
        }
    }
    windows.into_iter().enumerate().flat_map(move |(k, (start, end))| {
        (k > 0).then_some(None).into_iter()
            .chain((start..=end).map(move |i| Some((i + 1, lines[i]))))
    })
}

fn window<'a>(lines: &'a [&'a str], start: usize, max: usize) -> impl Iterator<Item = (usize, &'a str)> {
    lines.iter().enumerate().skip(start.max(1) - 1).take(max).map(|(i, &line)| (i + 1, line))
}

fn write_row(reply: &mut Reply, row: Option<(usize, &str)>) -> io::Result<()> {
    match row {
        Some((n, line)) => writeln!(reply, "{n}: {line}"),
        None => writeln!(reply, "--"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRC: &str = "float4 Unpack (float4 c) { const float m = 0.5; c = mad (c, 2, - m); return c; }\n#if %DETAIL\nfloat d = Unpack (x).z;\n#endif";

    #[test]
    fn response_writer_checks_bytes_before_append() {
        let mut reply = Reply::default();
        reply.write_all(&vec![b'a'; MAX_REPLY_BYTES]).unwrap();
        assert!(reply.write_all("é".as_bytes()).is_err());
        assert_eq!(reply.finish().len(), MAX_REPLY_BYTES);
    }

    #[test]
    fn statements_reject_oversized_row_counts() {
        assert!(statements(&";".repeat(MAX_STATEMENTS + 1)).is_err());
    }

    #[test]
    fn statements_split_at_semicolons_and_braces() {
        assert_eq!(
            statements(SRC).unwrap(),
            [
                "float4 Unpack (float4 c) {",
                "const float m = 0.5;",
                "c = mad (c, 2, - m);",
                "return c;",
                "}",
                "#if %DETAIL",
                "float d = Unpack (x).z;",
                "#endif",
            ]
        );
    }

    #[test]
    fn grep_numbers_hits_with_context_and_merges_windows() {
        let lines = statements(SRC).unwrap();
        assert_eq!(grep(&lines, "UNPACK", 0).collect::<Vec<_>>(), [Some((1, "float4 Unpack (float4 c) {")), None, Some((7, "float d = Unpack (x).z;"))]);
        assert_eq!(
            grep(&lines, "mad", 1).collect::<Vec<_>>(),
            [Some((2, "const float m = 0.5;")), Some((3, "c = mad (c, 2, - m);")), Some((4, "return c;"))]
        );
        assert_eq!(grep(&lines, "return", 2).count(), 5, "windows 2..6 and none overlapping: one block");
        assert!(grep(&lines, "absent", 3).next().is_none());
    }

    /// On the installed game: the bins list, an effect decodes and greps, a
    /// search finds a function's definition across includes, and a family's
    /// pixel entry reflects with its G-buffer outputs.
    #[test]
    #[ignore = "needs Data.p4k"]
    fn tools_answer_on_real_data() {
        let path = std::env::var_os("STARBREAKER_SHADER_TEST_P4K")
            .map(std::path::PathBuf::from)
            .or_else(|| starbreaker_p4k::find_p4k().ok().map(|(path, _)| path))
            .expect("set STARBREAKER_SHADER_TEST_P4K to run this test against LIVE Data.p4k");
        let p4k = MappedP4k::open(path).unwrap();
        let properties = starbreaker_shadercache::read_pak_entries_in(
            &p4k,
            starbreaker_shadercache::EXT_PAK,
        ).unwrap();
        assert!(properties.iter().any(|(_, bytes)| !bytes.is_empty()));
        let s = Shaders::open(&p4k).unwrap();
        let list: serde_json::Value = serde_json::from_str(&s.list(Some("decal"))).unwrap();
        assert!(list["effects"].as_array().unwrap().iter().any(|e| e == "MeshDecal"), "{list}");
        let src = s.source(&ShaderSourceRequest { name: "meshdecal".into(), grep: Some("SetGBufferBlending".into()), context: Some(1), start: None, max_lines: None });
        assert!(src.starts_with("// MeshDecal.cfxb:"), "{src}");
        assert!(src.contains("SetGBufferBlending ("), "{src}");
        let search = serde_json::from_value(serde_json::json!({
            "query": "void SetGBufferBlending", "limit": 5
        })).unwrap();
        let hits = s.search(&search);
        assert!(hits.contains("common:"), "{hits}");

        let mut search: ShaderSearchRequest = serde_json::from_value(serde_json::json!({
            "query": "SetGBufferBlending", "limit": 5, "bin": "common"
        })).unwrap();
        let hits = s.search(&search);
        let mut rows = hits.lines().skip(1).peekable();
        assert!(rows.peek().is_some() && rows.all(|row| row.starts_with("common:")));
        search.bin = Some("missing synthetic shader bin".into());
        assert!(s.search(&search).starts_with("Shader bin not found."));
        let entries = s.reflect(&ShaderReflectRequest { family: "MeshDecal".into(), entry: None, variant: None, limit: None });
        assert!(entries.contains("MeshDecalZPassPS"), "{entries}");
        let one = s.reflect(&ShaderReflectRequest { family: "HardSurface".into(), entry: Some("HardSurfaceZPassPS".into()), variant: None, limit: Some(2) });
        let v: serde_json::Value = serde_json::from_str(&one).unwrap();
        assert!(v["reflection"]["outputs"].as_array().is_some_and(|o| o.len() >= 3), "{one}");
    }

    #[test]
    fn window_is_one_based_and_clamped() {
        let lines = statements(SRC).unwrap();
        assert_eq!(window(&lines, 7, 5).collect::<Vec<_>>(), [(7, "float d = Unpack (x).z;"), (8, "#endif")]);
        assert!(window(&lines, 20, 5).next().is_none());
        assert_eq!(window(&lines, 0, 1).collect::<Vec<_>>(), [(1, "float4 Unpack (float4 c) {")], "0 reads as 1");
    }
}
