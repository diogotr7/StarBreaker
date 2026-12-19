//! Synthetic regression tests for table-scoped mesh/translation caches and
//! preferred-entry fallback. Tests exercise the real cache reader and prepare path.

use super::*;
use super::super::passes_fixture::{Fixture, FALLBACK, PREFERRED, shader, sub, table};

#[test]
fn lit_pair_preserves_roles_and_gates_coefficients_emission_and_alpha_per_pass() {
    for colour_discard in [false, true] {
        for alpha_discard in [false, true] {
            let mut g = Graph::new();
            // Distinct synthetic values make root ordering and channel swaps visible.
            let role_values = [0.125, 0.25, 0.375, 0.5, 0.625, 0.75, 0.875];
            let roles = role_values.map(|v| g.float(v));
            let diffuse = std::array::from_fn(|c| vec![g.float(2.0 + c as f32), g.float(5.0 + c as f32)]);
            let specular = std::array::from_fn(|c| vec![g.float(8.0 + c as f32)]);
            let rest = std::array::from_fn(|c| g.float(11.0 + c as f32));
            let cut = LitCut {
                normal: roles[..3].try_into().unwrap(), smoothness: roles[3],
                reflectance: roles[4..].try_into().unwrap(), diffuse, specular, rest,
            };
            let mut roots = cut.roots();
            let coefficients: Vec<_> = roots[7..].iter().map(|&n| g.const_bits(n).unwrap()).collect();
            let colour_alpha = g.float(0.9375);
            let cd = g.boolean(colour_discard);
            roots.extend([colour_alpha, cd]);
            let mut a = Graph::new();
            let zero = a.float(0.0);
            let opacity = a.float(0.6875);
            let ad = a.boolean(alpha_discard);
            let result = compose(
                Translated { graph: g, roots, lit: Some(cut), hair: None },
                Translated { graph: a, roots: vec![zero, zero, zero, opacity, ad], lit: None, hair: None },
                "in.",
            ).unwrap();
            assert_eq!(&result.roots[..7], &roles);
            for (root, value) in result.roots[..7].iter().zip(role_values) {
                assert_eq!(result.graph.const_bits(*root), Some(value.to_bits()));
            }
            let n = result.roots.len();
            for (&root, value) in result.roots[7..n - 2].iter().zip(coefficients) {
                assert_eq!(result.graph.const_bits(root), Some(if colour_discard { 0.0f32.to_bits() } else { value }));
            }
            assert_eq!(result.graph.const_bits(result.roots[n - 2]), Some(if alpha_discard { 0.0f32 } else { 0.6875 }.to_bits()));
            assert_eq!(result.graph.const_bits(result.roots[n - 1]), Some(u32::from(colour_discard && alpha_discard)));
            let cut = result.lit.as_ref().unwrap().with_roots(&result.roots[..n - 2]).unwrap();
            assert_eq!(cut.normal, roles[..3]);
            assert_eq!(cut.diffuse.iter().map(Vec::len).collect::<Vec<_>>(), [2, 2, 2]);
            assert_eq!(cut.specular.iter().map(Vec::len).collect::<Vec<_>>(), [1, 1, 1]);
        }
    }
}

#[test]
fn mesh_cache_keeps_each_tables_pixel_sources() {
    let block = shader();
    let a = table();
    let mut b = a.clone();
    // Arbitrary synthetic uniform bindings; no game values.
    b.uniform_sources = serde_json::from_value(serde_json::json!({
        "SyntheticLight.x": {"source": {"constant": 0.3125}, "assumed":"assumed: synthetic test"}
    })).unwrap();
    let mut f = Fixture::basic("mesh", &[(PREFERRED, &block)], vec![a, b]);
    let first = f.graphs.prepare(0, &sub()).unwrap();
    let second = f.graphs.prepare(1, &sub()).unwrap();
    assert!(!first.pixel.mesh.contains_key("SyntheticLight.x"));
    assert_eq!(second.pixel.mesh["SyntheticLight.x"], MeshSource::Constant(0.3125));
    let again = f.graphs.prepare(1, &sub()).unwrap();
    assert!(Arc::ptr_eq(&second.pixel.mesh, &again.pixel.mesh));
}

#[test]
fn mesh_cache_keeps_the_selected_vertex_entry() {
    let block = shader();
    let mut f = Fixture::basic("vertex-entry", &[(PREFERRED, &block)], vec![table()]);
    let compiled = f.graphs.shared.opened().unwrap().spirv("Demo", "PreferredPS", &[], &[]).unwrap();
    let first = f.graphs.pixel(0, compiled.clone(), Some("FirstVS".into())).unwrap();
    let second = f.graphs.pixel(0, compiled.clone(), Some("SecondVS".into())).unwrap();
    let again = f.graphs.pixel(0, compiled, Some("SecondVS".into())).unwrap();
    assert!(!Arc::ptr_eq(&first.mesh, &second.mesh));
    assert!(Arc::ptr_eq(&second.mesh, &again.mesh));
}

#[test]
fn translation_cache_keeps_each_tables_lit_rule() {
    let block = shader();
    let mut a = table();
    a.lit = Some(serde_json::from_value(serde_json::json!({
        "light":["SyntheticLight"], "roles":{"normal":[]}
    })).unwrap());
    let mut b = a.clone();
    b.lit.as_mut().unwrap().light.clear();
    let mut f = Fixture::basic("lit", &[(PREFERRED, &block)], vec![a, b]);
    let first = f.graphs.prepare(0, &sub()).unwrap();
    let second = f.graphs.prepare(1, &sub()).unwrap();
    let reason = |p: &Prepared| p.translated.as_ref().as_ref().err().unwrap().clone();
    assert_eq!(reason(&first), "the opacity or the discard of a lit forward pass reads light");
    assert!(reason(&second).starts_with("the lit colour does not fit the rules of the table:"));
    let again = f.graphs.prepare(1, &sub()).unwrap();
    assert!(Arc::ptr_eq(&second.translated, &again.translated));
}

#[test]
fn missing_preferred_entry_uses_the_documented_fallback() {
    let block = shader();
    let f = Fixture::basic("absent", &[(FALLBACK, &block)], vec![table()]);
    let selected = f.graphs.shared.selected(f.graphs.shared.opened().unwrap(), 0, &sub()).unwrap();
    assert_eq!(selected.colour.entry, "FallbackPS");
    for _ in 0..2 {
        let error = f.graphs.shared.opened().unwrap().spirv("Demo", "PreferredPS", &[], &[]).err().unwrap();
        assert_eq!(error.to_string(), "the shader cache has no PreferredPS");
        assert!(matches!(error, select::EntryError::MissingEntry(_)));
    }
}

#[test]
fn unreadable_preferred_entry_keeps_its_diagnostic() {
    let block = shader();
    let f = Fixture::basic("corrupt", &[(PREFERRED, b"broken"), (FALLBACK, &block)], vec![table()]);
    let why = f.graphs.shared.selected(f.graphs.shared.opened().unwrap(), 0, &sub()).err().unwrap();
    assert!(why.replace('\\', "/").starts_with(PREFERRED), "{why}");
    assert!(why.contains("SHCB"), "{why}");
    for _ in 0..2 {
        let error = f.graphs.shared.opened().unwrap().spirv("Demo", "PreferredPS", &[], &[]).err().unwrap();
        assert_eq!(error.to_string(), why);
        assert!(matches!(error, select::EntryError::Invalid(_)));
    }
}

#[test]
fn an_absent_material_permutation_uses_the_documented_fallback() {
    let block = shader();
    let path = "Shaders/Vulkan/PShaders/Demo@PreferredPS(GL1)(RT0).shcb";
    let f = Fixture::new("flags", &[(path, &block), (FALLBACK, &block)], &[
        ("RunTime.ext", b""), ("Demo.ext", b"Property\n{\nName = %SYNTHETIC\nMask = 0x1\n}\n")
    ], vec![table()]);
    let selected = f.graphs.shared.selected(f.graphs.shared.opened().unwrap(), 0, &sub()).unwrap();
    assert_eq!(selected.colour.entry, "FallbackPS");
    for _ in 0..2 {
        let error = f.graphs.shared.opened().unwrap().spirv("Demo", "PreferredPS", &[], &[]).err().unwrap();
        assert!(error.to_string().starts_with("the shader cache has no PreferredPS with the flags of the material"));
        assert!(matches!(error, select::EntryError::MissingEntry(_)));
    }
}

#[test]
fn unknown_table_runtime_flags_keep_their_diagnostic() {
    let block = shader();
    let mut t = table();
    t.runtime_flags.push("SYNTHETIC_UNKNOWN".into());
    let f = Fixture::basic("table-flags", &[(PREFERRED, &block), (FALLBACK, &block)], vec![t]);
    let why = f.graphs.shared.selected(f.graphs.shared.opened().unwrap(), 0, &sub()).err().unwrap();
    assert_eq!(why, "runtime flags that the game does not have: SYNTHETIC_UNKNOWN");
    let error = f.graphs.shared.opened().unwrap().spirv("Demo", "PreferredPS", &[], &["SYNTHETIC_UNKNOWN".into()]).err().unwrap();
    assert_eq!(error.to_string(), why);
    assert!(matches!(error, select::EntryError::Invalid(_)));
}

#[test]
fn a_missing_family_flag_file_is_not_an_absent_entry() {
    let block = shader();
    let path = "Shaders/Vulkan/PShaders/Demo@PreferredPS(GL1)(RT0).shcb";
    let f = Fixture::basic("no-family-flags", &[(path, &block), (FALLBACK, &block)], vec![table()]);
    let error = f.graphs.shared.opened().unwrap().spirv("Demo", "PreferredPS", &[], &[]).err().unwrap();
    assert_eq!(error.to_string(), "no flag file for the family Demo");
    assert!(matches!(error, select::EntryError::Invalid(_)));
    let why = f.graphs.shared.selected(f.graphs.shared.opened().unwrap(), 0, &sub()).err().unwrap();
    assert_eq!(why, "no flag file for the family Demo");
}
