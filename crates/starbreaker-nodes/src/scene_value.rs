//! The values of the scene that a material reads at render time: [`SceneValue`].
//!
//! An Attribute node of the type View Layer reads a custom property of the scene, and 0 when the
//! scene has none. So [`SceneValue::set_on`] is the only code that makes such a node, and the
//! exporter writes every value of [`SceneValue::ALL`] into the scene of `scene.blend`: the file is
//! right without the add-on. An object in another scene gets a start value that is not 0 from its
//! own nodes (`scene_value` in `emit/view.rs`). The add-on's side is `runtime/scene_values.py`: its settings change
//! the same custom properties. `blender_addon/tests/test_scene_values.py` compares the two.

use crate::builder::{Builder, Setting};

/// `middleGray` of the engine's `OpticsExposure` (`docs/game-tone-map-and-exposure.md`).
const MIDDLE_GREY: f64 = 0.18;

/// One row makes the value, its place in `ALL`, its property and its value at the start: none can be left out.
macro_rules! scene_values {
    ($($(#[$doc:meta])* $name:ident: $property:literal = $start:expr;)*) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum SceneValue {
            $($(#[$doc])* $name,)*
        }

        impl SceneValue {
            pub const ALL: &[Self] = &[$(Self::$name),*];

            /// The name of the custom property.
            pub fn property(self) -> &'static str {
                match self {
                    $(Self::$name => $property,)*
                }
            }

            /// The value of a new scene: Realistic, and the engine at exposure 1, as the view of a new scene.
            pub fn at_start(self) -> f64 {
                match self {
                    $(Self::$name => $start,)*
                }
            }
        }
    };
}

scene_values! {
    /// 1 in the Game match lighting mode, 0 in Realistic. The emission gate reads it.
    GameMatch: "starbreaker_game_match" = 0.0;
    /// 0 to 1 over one year.
    Season: "starbreaker_season" = 0.0;
    /// The engine's `ExposureState[0].adaptedLuminance`.
    AdaptedLuminance: "starbreaker_adapted_luminance" = MIDDLE_GREY;
    /// The engine's `ExposureState[0].logLumAvg`.
    MeanLogLuminance: "starbreaker_mean_log_luminance" = MIDDLE_GREY.log2();
}

impl SceneValue {
    /// Makes the Attribute node `node` read the value.
    pub(crate) fn set_on(self, builder: &mut Builder, node: usize) {
        builder.set(node, "attribute_type", Setting::Text("VIEW_LAYER"));
        builder.set(node, "attribute_name", Setting::Text(self.property()));
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::data::fixed_groups;

    fn is_written(property: &str) -> bool {
        SceneValue::ALL.iter().any(|value| value.property() == property)
    }

    #[test]
    fn the_fixed_groups_read_only_values_that_are_in_the_file() {
        let mut readers = 0;
        for (name, group) in &fixed_groups().groups {
            for node in group.nodes.values().filter(|node| node.settings.get("attribute_type").is_some_and(|kind| kind == "VIEW_LAYER")) {
                let property = node.settings["attribute_name"].as_str().unwrap();
                assert!(is_written(property), "{name}: {property}");
                readers += 1;
            }
        }
        assert!(readers > 0);
    }

    /// Another way to make such a node could read a value that the scene does not have.
    #[test]
    fn only_this_module_makes_a_node_that_reads_the_scene() {
        let mut folders = vec![Path::new(env!("CARGO_MANIFEST_DIR")).join("..")];
        let mut makers = Vec::new();
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().path()) {
                if entry.is_dir() {
                    folders.push(entry);
                } else if entry.extension().is_some_and(|kind| kind == "rs") && std::fs::read_to_string(&entry).unwrap().contains("\"VIEW_LAYER\"") {
                    makers.push(entry.file_name().unwrap().to_owned());
                }
            }
        }
        assert_eq!(makers, ["scene_value.rs"]);
    }
}
