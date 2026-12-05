//! Validate the retained skin hand port's extracted numerical resource against
//! CalculateSkinBlemishes in the installed game's decoded Vulkan shader bin.
//! No decoded shader text is stored in the repository.

use starbreaker_shadercache::{ShaderPak, cfxb, hlsl};

#[test]
fn extracted_skin_blemish_constants_match_live_shader() {
    let Ok((path, _)) = starbreaker_p4k::find_p4k() else {
        eprintln!("skipping skin constant validation: no Data.p4k installed");
        return;
    };
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../../../blender_addon/starbreaker_addon/resources/skin_blemish_v1.json"
    )).unwrap();
    let pak = ShaderPak::open_in_p4k(path).unwrap();
    let bin = cfxb::parse(&pak.read_shader_bin(fixture["provenance"]["shader"].as_str().unwrap()).unwrap()).unwrap();
    assert_eq!(format!("{:#010x}", bin.version), fixture["provenance"]["cache_version"]);
    let text = hlsl::decode(&bin).unwrap();
    let function = fixture["provenance"]["function"].as_str().unwrap();
    let body = text.split_once(&format!("{function} (")).unwrap().1;
    // These are declarations before the first branch, not an unrelated
    // constant with the same name elsewhere in the effect.
    let declarations = body.split_once("[branch]").unwrap().0;
    for (name, value) in fixture["constants"].as_object().unwrap() {
        let raw = declarations.split_once(&format!(" {name} = ")).unwrap().1.split_once(';').unwrap().0.trim();
        let raw = raw.strip_prefix("float3 (").and_then(|s| s.strip_suffix(')')).unwrap_or(raw);
        let actual: Vec<f32> = raw.split(',').map(|n| n.trim().parse().unwrap()).collect();
        let expected: Vec<f32> = value.as_array().unwrap().iter().map(|n| n.as_f64().unwrap() as f32).collect();
        assert_eq!(actual, expected, "extracted {name} differs from the installed shader");
    }
}
