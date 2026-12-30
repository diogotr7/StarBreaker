//! Structural source check for the inactive GlassPBR monitor video flag.

use std::collections::HashSet;

use starbreaker_shadergraph::binding::Table;

pub(super) const FAMILY: &str = "GlassPBR";
pub(super) const VIDEO: &str = "MONITOREFFECTS_VIDEO";
pub(super) const EMISSIVE: &str = "EMISSIVE_MAP";

pub(super) fn names_flag(name: &str, flag: &str) -> bool {
    name.trim_start_matches('%').eq_ignore_ascii_case(flag)
}

pub(super) fn empty_emissive_slot(table: &Table, has: impl Fn(&str) -> bool) -> bool {
    table.material_textures.get("emissiveTexture").is_some_and(|binding| {
        !binding.attached
            && !binding.slot.is_empty()
            && table.texture_matrices.get("PER_MATERIAL.MatDecalOverlayTCMatrix") == Some(&binding.slot)
            && !has(&binding.slot)
    })
}

fn identifier(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

#[derive(Default)]
struct Branch {
    emissive_only: bool,
    saw_else: bool,
}

/// Search all branches, including runtime branches. Only skip includes under
/// the exact positive emissive gate, which the caller has proved false.
pub(super) fn video_unreachable(sources: &dyn Fn(&str) -> Option<String>) -> bool {
    let mut pending = vec![FAMILY.to_owned()];
    let mut seen = HashSet::new();
    while let Some(name) = pending.pop() {
        if seen.insert(name.clone())
            && !sources(&name).is_some_and(|text| scan(&text, &mut pending))
        {
            return false;
        }
    }
    true
}

fn scan(text: &str, pending: &mut Vec<String>) -> bool {
    if text.to_ascii_uppercase().contains(VIDEO) {
        return false;
    }
    let mut branches: Vec<Branch> = Vec::new();
    for line in text.lines().map(str::trim) {
        if line.ends_with('\\') || line.contains("/*") || line.contains("*/") {
            return false;
        }
        let Some(rest) = line.strip_prefix('#') else {
            if line.contains('#') {
                return false;
            }
            continue;
        };
        if rest.contains('#') {
            return false;
        }
        let end = rest.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(rest.len());
        let (directive, tail) = rest.split_at(end);
        if !directive.is_empty() && tail.starts_with(identifier) {
            return false;
        }
        let tail = tail.trim_start();
        match directive {
            "if" | "ifdef" | "ifndef" => branches.push(Branch {
                emissive_only: directive == "if" && rest.as_bytes().get(end).is_some_and(u8::is_ascii_whitespace) && tail == "%EMISSIVE_MAP",
                saw_else: false,
            }),
            "elif" | "else" => {
                let Some(branch) = branches.last_mut() else { return false };
                if branch.saw_else {
                    return false;
                }
                branch.emissive_only = false;
                branch.saw_else = directive == "else";
            }
            "endif" => {
                if branches.pop().is_none() {
                    return false;
                }
            }
            "include" => {
                // The decoder can join shader code after the include name.
                if !rest.as_bytes().get(end).is_some_and(u8::is_ascii_whitespace) {
                    return false;
                }
                let name = tail.split_whitespace().next().unwrap_or("");
                if name.is_empty() || !name.chars().all(identifier) {
                    return false;
                }
                if !branches.iter().any(|branch| branch.emissive_only) {
                    pending.push(name.to_owned());
                }
            }
            "define" | "undef" | "undefine" => {
                let name = tail.split(|c| !identifier(c) && c != '%').next().unwrap_or("");
                if name.is_empty() || names_flag(name, EMISSIVE) {
                    return false;
                }
            }
            "pragma" => {}
            // A decoded '#' character literal can straddle a line break.
            "" if tail.starts_with('\'') => {}
            _ => return false,
        }
    }
    branches.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_populated_emissive_slot_blocks_the_proof_even_without_the_flag() {
        let table = starbreaker_shadergraph::binding::tables().unwrap()
            .into_iter().find(|table| table.family == FAMILY).unwrap();
        assert!(empty_emissive_slot(&table, |slot| slot == "TexSlot11"));
        assert!(!empty_emissive_slot(&table, |slot| slot == "TexSlot9"));
    }

    #[test]
    fn only_the_exact_positive_emissive_branch_hides_the_video_include() {
        let source = |root: &str| {
            video_unreachable(&|name| match name {
                FAMILY => Some(root.to_owned()),
                "Shared" => Some("#if UNKNOWN | 1 \"note\"\n#endif".to_owned()),
                "Video" => Some("#if %monitoreffects_video\n#endif".to_owned()),
                _ => None,
            })
        };
        let guarded = "#if %EMISSIVE_MAP\n#include Video\n#endif\n#include Shared float alpha;";
        assert!(source(guarded));
        for code in [
            guarded.replace("%EMISSIVE_MAP", "%EMISSIVE_MAP || %DIRT"),
            guarded.replace("%EMISSIVE_MAP", "%EMISSIVE_MAP | %DIRT"),
            guarded.replace("%EMISSIVE_MAP", "%EMISSIVE_MAP \"note\""),
            guarded.replace("%EMISSIVE_MAP", "!%EMISSIVE_MAP"),
            guarded.replace("#include Video", "#else\n#include Video"),
            guarded.replace("#include Video", "#elif UNKNOWN\n#include Video"),
            guarded.replace("#endif", ""),
            guarded.replace("Shared", "Missing"),
        ] {
            assert!(!source(&code), "{code}");
        }
        for extra in [
            "#if RUNTIME\n#include Video\n#endif",
            "#define %EMISSIVE_MAP",
            "#undef EMISSIVE_MAP",
            "#undefine %emissive_map",
            "#define MAKE(x,y) x ## y",
            "#include %MACRO",
            "# include Video",
            "#ifx 1",
            "float alpha; #include Video",
            "#define X \\",
            "#else",
            "#endif",
        ] {
            assert!(!source(&format!("{guarded}\n{extra}")), "{extra}");
        }
    }
}
