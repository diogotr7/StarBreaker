//! Tells an exterior object container (glows and lamps on the hull) from an
//! interior one, so an export without the interior can keep the hull parts.
//!
//! No container field says which one it is, so the rule reads two authored
//! facts from the `.soc` entities ([`ExteriorEvidence`]):
//!
//! * a light group with `SCItemLightGroup@controllable="1"`: the group that the
//!   crew switches from the seat, which is the headlights;
//! * nothing that encloses a space: no `AreaComponent` (rooms, ladders,
//!   navigation) and no `EntityComponentEnvironmentLight` (baked room probe).
//!
//! Checked on every container that a LIVE vehicle record names (WOR-3493): 156
//! pass, 69 of those hold meshes, and all but one of these are hull glow or lamp
//! containers. A hull container that also holds a probe, or that has no
//! switched group, does not pass and stays part of the interior.

use starbreaker_cryxml::CryXml;

/// What the `.soc` entities of one container say about where it sits.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ExteriorEvidence {
    /// A light group that the crew can switch.
    pub crew_switched_lights: bool,
    /// An area shape or a baked environment probe.
    pub encloses_space: bool,
}

impl ExteriorEvidence {
    /// Read one `.soc` entity document.
    pub(super) fn from_entities(xml: &CryXml) -> Self {
        let mut evidence = Self::default();
        let mut stack = vec![xml.root()];
        while let Some(node) = stack.pop() {
            match xml.node_tag(node) {
                "SCItemLightGroup" => {
                    evidence.crew_switched_lights |= xml
                        .node_attributes(node)
                        .any(|(key, value)| key == "controllable" && value == "1");
                }
                "AreaComponent" | "EntityComponentEnvironmentLight" => {
                    evidence.encloses_space = true;
                }
                _ => {}
            }
            stack.extend(xml.node_children(node));
        }
        evidence
    }

    /// Add the evidence of another document of the same container.
    pub(super) fn merge(&mut self, other: Self) {
        self.crew_switched_lights |= other.crew_switched_lights;
        self.encloses_space |= other.encloses_space;
    }

    /// Whether the container sits on the hull.
    pub fn is_exterior(self) -> bool {
        self.crew_switched_lights && !self.encloses_space
    }
}

#[cfg(test)]
mod tests {
    use super::ExteriorEvidence;

    // Names and numbers are synthetic.
    fn evidence(entities: &str) -> ExteriorEvidence {
        let soc = crate::test_xml::encode(&format!("<Entities>{entities}</Entities>"));
        ExteriorEvidence::from_entities(&starbreaker_cryxml::from_bytes(&soc).unwrap())
    }

    const SWITCHED: &str = r#"<Entity Name="a"><PropertiesDataCore><SCItemLightGroup controllable="1"/></PropertiesDataCore></Entity>"#;

    #[test]
    fn a_container_with_only_crew_switched_lights_is_exterior() {
        assert!(evidence(SWITCHED).is_exterior());
    }

    #[test]
    fn room_lights_are_not_exterior() {
        assert!(!evidence(r#"<Entity Name="a"><SCItemLightGroup controllable="0"/></Entity>"#).is_exterior());
        assert!(!evidence(r#"<Entity Name="a"><SCItemLightGroup/></Entity>"#).is_exterior());
    }

    #[test]
    fn a_container_that_encloses_a_space_is_not_exterior() {
        for enclosing in ["AreaComponent", "EntityComponentEnvironmentLight"] {
            let entities = format!(r#"{SWITCHED}<Entity Name="b"><{enclosing}/></Entity>"#);
            assert!(!evidence(&entities).is_exterior(), "{enclosing}");
        }
    }

    #[test]
    fn evidence_of_all_documents_of_a_container_counts() {
        let mut merged = evidence(SWITCHED);
        merged.merge(evidence(r#"<Entity Name="b"><AreaComponent/></Entity>"#));
        assert!(!merged.is_exterior());
    }
}
