//! The tags of an effect's global script (`float Script: STANDARDSGLOBAL
//! <string Script = " Tag; " …>`) with the material's flags. The text is
//! synthetic; its shape follows the decoded ScopePBR source, where the decoder
//! splits the `#if %MASK` / `#else` inside the quoted string onto their own
//! directive lines.

use std::collections::{BTreeMap, BTreeSet};

use starbreaker_shadercache::defaults::effect_script;

fn sources(files: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> + use<> {
    let map: BTreeMap<String, String> = files.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    move |stem: &str| map.get(stem).cloned()
}

fn flags(list: &[&str]) -> BTreeSet<String> {
    list.iter().map(|s| s.to_string()).collect()
}

const FAMILY: &str = "#include Lib float Script: STANDARDSGLOBAL <string Script = \" Public; \" \" ShaderDrawType = General; \"\n\
#if %MASK \" SupportsDeferredShading; \" \" WriteStencilMask; \"\n\
#else \"\n\
ClearStencilMask;\n\
\" \" Refractive;\n\
\"\n\
#endif>;\n\
float Param <string UIName = \" P \";>= 1.0;\n";

/// An include has its own global script; it is not the effect's.
const LIB: &str = "float Script: STANDARDSGLOBAL <string Script = \" LibOnly; \">;\n";

#[test]
fn the_script_tags_follow_the_material_flags() {
    let src = sources(&[("Fam", FAMILY), ("Lib", LIB)]);
    let mask = effect_script("Fam", &src, &flags(&["MASK"])).unwrap();
    assert_eq!(mask, ["Public", "ShaderDrawType = General", "SupportsDeferredShading", "WriteStencilMask"]);
    let plain = effect_script("Fam", &src, &flags(&[])).unwrap();
    assert_eq!(plain, ["Public", "ShaderDrawType = General", "ClearStencilMask", "Refractive"]);
}

#[test]
fn an_effect_with_no_global_script_has_no_tags() {
    let src = sources(&[("Fam", "float Param <string UIName = \" P \";>= 1.0;\n")]);
    assert!(effect_script("Fam", &src, &flags(&[])).unwrap().is_empty());
}
