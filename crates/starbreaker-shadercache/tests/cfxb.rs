//! Shader-bin (`FXB1`) parsing, rendering, validation and the cache-version-keyed
//! grammar, on synthetic token streams.
//!
//! Streams that use the shipped grammar look their keyword ids up by text, so no
//! id value is copied into the tests.

use std::collections::HashMap;

use starbreaker_shadercache::hlsl::{self, DecodeIssue};
use starbreaker_shadercache::{
    Grammar, SUPPORTED_CACHE_VERSIONS, ShaderCacheError, cfxb, grammar,
};

/// The newest supported cache version: the synthetic streams use its grammar.
const NEWEST: u32 = SUPPORTED_CACHE_VERSIONS[SUPPORTED_CACHE_VERSIONS.len() - 1];

/// Id of a keyword in a grammar, found by its text.
fn id_of(g: &Grammar, text: &str) -> u32 {
    g.ids().into_iter().find(|&id| g.get(id) == Some(text)).unwrap_or_else(|| panic!("grammar has no {text:?}"))
}

/// Build a minimal `FXB1` file with explicit tokens and string table.
fn synthetic_bin(version: u32, tokens: &[u32], table: &[(u32, &str)]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"FXB1");
    out.extend_from_slice(&version.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    let string_table_offset = 28 + tokens.len() * 4;
    out.extend_from_slice(&(string_table_offset as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(tokens.len() as u32).to_le_bytes());
    out.extend_from_slice(&0xDEAD_BEEFu32.to_le_bytes());
    for t in tokens {
        out.extend_from_slice(&t.to_le_bytes());
    }
    for (id, text) in table {
        out.extend_from_slice(&id.to_le_bytes());
        out.extend_from_slice(text.as_bytes());
        out.push(0);
    }
    let end = out.len() as u32;
    out[16..20].copy_from_slice(&end.to_le_bytes());
    out
}

// Toy grammar: 1 = `#include`, 2 = `float4`, 3 = `(`, 4 = `)`, 5 = `{`, 6 = `}`, 7 = `;`,
// 8 = `#if`, 9 = `#else`, 10 = `#endif`
const TOKENS: &[u32] = &[1, 0x1234_5678, 0, 2, 0xAAAA_0001, 3, 4, 7, 0, 5, 6, 0];

fn table() -> HashMap<u32, String> {
    [(0x1234_5678u32, "common".to_owned()), (0xAAAA_0001, "x".to_owned())]
        .into_iter()
        .collect()
}

fn toy_grammar() -> Grammar {
    Grammar::parse(
        "1\t#include\n2\tfloat4\n3\t(\n4\t)\n5\t{\n6\t}\n7\t;\n8\t#if\n9\t#else\n10\t#endif\n",
    )
    .expect("grammar")
}

/// Id of a keyword in the newest shipped grammar, found by its text.
fn shipped_id(text: &str) -> u32 {
    id_of(grammar::for_cache_version(NEWEST).expect("supported version"), text)
}

#[test]
fn parses_tokens_and_string_table() {
    let bin = synthetic_bin(0x0102_0304, TOKENS, &[(0x1234_5678, "common")]);
    let parsed = cfxb::parse(&bin).expect("parses");

    assert_eq!(parsed.version, 0x0102_0304);
    assert_eq!(parsed.tokens, TOKENS);
    assert_eq!(parsed.table.get(&0x1234_5678).map(String::as_str), Some("common"));
}

#[test]
fn renders_and_validates() {
    let grammar = toy_grammar();
    assert!(hlsl::validate(TOKENS, &grammar, &table()).is_ok());
    let text = hlsl::render(TOKENS, &grammar, &table());
    assert!(text.contains("#include common"), "got: {text}");
    assert!(text.contains("float4 x"), "got: {text}");
}

#[test]
fn defined_and_its_operand_stay_on_the_if_line() {
    // `#if defined %FLAG` then code: the condition keeps its operand (UIMesh,
    // WOR-953); the code after it goes on a new line.
    let grammar = Grammar::parse("2\tfloat4\n7\t;\n8\t#if\n10\t#endif\n11\tdefined\n").expect("grammar");
    let table: HashMap<u32, String> =
        [(0xAAAA_0001u32, "%DEPTH_AS_COLOR".to_owned()), (0xAAAA_0002, "x".to_owned())].into_iter().collect();
    let tokens = [8, 11, 0xAAAA_0001, 2, 0xAAAA_0002, 7, 0, 10, 0];
    let text = hlsl::render(&tokens, &grammar, &table);
    assert!(text.starts_with("#if defined %DEPTH_AS_COLOR\nfloat4 x;"), "got: {text}");
}

#[test]
fn rejects_unresolved_ids() {
    // Every id shifted by one: `#include` lands on 2, and 11 resolves to nothing.
    let shifted = Grammar::parse("2\t#include\n3\tfloat4\n4\t(\n5\t)\n6\t{\n7\t}\n8\t;\n")
        .expect("grammar");
    let err = hlsl::validate(TOKENS, &shifted, &table()).expect_err("must fail");
    assert!(matches!(err, DecodeIssue::Unresolved(_)), "got {err:?}");
}

#[test]
fn rejects_unbalanced_conditionals() {
    let tokens = [8, 0xAAAA_0001, 0, 2, 0xAAAA_0001, 7, 0];
    let err = hlsl::validate(&tokens, &toy_grammar(), &table()).expect_err("must fail");
    assert_eq!(err, DecodeIssue::UnbalancedConditionals);
}

#[test]
fn include_name_may_be_a_keyword() {
    // An include file named like a keyword (e.g. `ProjectedEffect`) is tokenized
    // as that keyword; the stream is still well formed.
    let tokens = [1, 2, 0, 5, 6, 0];
    assert_eq!(hlsl::validate(&tokens, &toy_grammar(), &table()), Ok(()));
}

#[test]
fn preprocessor_branches_may_leave_braces_unbalanced() {
    // `#if x {  #else {  #endif  }` — each branch opens one brace.
    let tokens = [8, 0xAAAA_0001, 0, 5, 0, 9, 0, 5, 0, 10, 0, 6, 0];
    assert_eq!(hlsl::validate(&tokens, &toy_grammar(), &table()), Ok(()));
}

#[test]
fn shipped_grammars_are_complete_and_keyed() {
    for version in SUPPORTED_CACHE_VERSIONS {
        let g = grammar::for_cache_version(version).expect("supported version");
        assert_eq!(g.get(1), Some("#include"));
        let ids = g.ids();
        let max = *ids.last().expect("non-empty");
        // Dense from 1, except the engine's unregistered technique-range end marker.
        assert_eq!(max as usize - ids.len(), 1, "{version:#010x}: exactly one empty slot expected");
    }
}

#[test]
fn the_5_0_grammar_is_the_4_10_grammar_with_three_inserted_keywords() {
    // 5.0 registers two new shader flags and one new technique; every keyword
    // after each moves up by one id (grammar/README.md, "Provenance").
    let old = grammar::for_cache_version(SUPPORTED_CACHE_VERSIONS[0]).expect("4.10");
    let new = grammar::for_cache_version(SUPPORTED_CACHE_VERSIONS[1]).expect("5.0");
    let slim = id_of(new, "SupportsSlimInstancing");
    let high_spec = id_of(new, "ForcePixelMotionVectorsHighSpec");
    let ssr_mask = id_of(new, "TechniqueSSRMask");
    assert_eq!(slim, id_of(old, "SupportsAttrInstancing") + 1);
    assert_eq!(high_spec, id_of(old, "ForcePixelMotionVectors") + 2);
    assert_eq!(ssr_mask, id_of(old, "TechniqueVisibilityBuffer") + 3);
    for id in old.ids() {
        let moved = id + u32::from(id >= slim) + u32::from(id + 1 >= high_spec) + u32::from(id + 2 >= ssr_mask);
        assert_eq!(new.get(moved), old.get(id), "4.10 id {id}");
    }
    assert_eq!(new.len(), old.len() + 3);
}

#[test]
fn the_5_0_patch_cache_version_keeps_the_5_0_keyword_table() {
    // 0x00CC82FA (5.0 PTU, P4 13461600) registers the same keywords at the same
    // ids as 0x00CC58EA (grammar/README.md, "Provenance").
    let a = grammar::for_cache_version(0x00CC_58EA).expect("5.0");
    let b = grammar::for_cache_version(0x00CC_82FA).expect("5.0 patch");
    assert_eq!(a.ids(), b.ids());
    assert!(a.ids().into_iter().all(|id| a.get(id) == b.get(id)));
}

#[test]
fn other_cache_versions_are_refused() {
    let other = NEWEST ^ 0x0100_0000;
    let err = grammar::for_cache_version(other).expect_err("must refuse");
    assert!(
        matches!(
            err,
            ShaderCacheError::UnsupportedCacheVersion { found, supported }
                if found == other && supported == SUPPORTED_CACHE_VERSIONS.as_slice()
        ),
        "got {err:?}"
    );

    let bin = cfxb::parse(&synthetic_bin(other, TOKENS, &[])).expect("parses");
    assert!(matches!(
        hlsl::decode(&bin),
        Err(ShaderCacheError::UnsupportedCacheVersion { .. })
    ));
}

#[test]
fn decode_uses_the_shipped_grammar_for_its_version() {
    let name = 0x7000_0001;
    let tokens = [
        shipped_id("#include"),
        name,
        0,
        shipped_id("float4"),
        name,
        shipped_id(";"),
        0,
    ];
    let bin = cfxb::parse(&synthetic_bin(NEWEST, &tokens, &[(name, "Common")]))
        .expect("parses");
    let text = hlsl::decode(&bin).expect("decodes");
    assert!(text.contains("#include Common"), "got: {text}");
    assert!(text.contains("float4 Common;"), "got: {text}");
}

#[test]
fn decode_refuses_an_untrusted_stream() {
    let tokens = [shipped_id("#if"), 0x7000_0001, 0];
    let bin = cfxb::parse(&synthetic_bin(
        NEWEST,
        &tokens,
        &[(0x7000_0001, "X")],
    ))
    .expect("parses");
    assert!(matches!(
        hlsl::decode(&bin),
        Err(ShaderCacheError::UntrustedDecode(DecodeIssue::UnbalancedConditionals))
    ));
}

#[test]
fn string_table_requires_terminator_within_its_section() {
    let mut bin = synthetic_bin(NEWEST, &[], &[(700, "name")]);
    let params = (bin.len() - 1) as u32;
    bin[16..20].copy_from_slice(&params.to_le_bytes());
    assert!(cfxb::parse(&bin).is_err());
}

#[test]
fn shader_sections_must_be_ordered_and_present() {
    let bin = synthetic_bin(NEWEST, &[700], &[(700, "name")]);
    for (field, offset) in [(12, 28_u32), (16, u32::MAX)] {
        let mut invalid = bin.clone();
        invalid[field..field + 4].copy_from_slice(&offset.to_le_bytes());
        assert!(cfxb::parse(&invalid).is_err());
    }
}

#[test]
fn decode_budgets_expanded_token_text() {
    let repeated = "x".repeat(4096);
    let bytes = synthetic_bin(NEWEST, &vec![u32::MAX; 2048], &[(u32::MAX, &repeated)]);
    let bin = cfxb::parse(&bytes).unwrap();
    assert!(matches!(hlsl::decode(&bin), Err(ShaderCacheError::ResourceLimit(_))));
}
