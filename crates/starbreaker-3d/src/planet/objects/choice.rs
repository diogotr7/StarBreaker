//! What stands at a point: [`ObjectRules::choose`] picks one group of a preset, or nothing.
//!
//! The climate of the point names an entry of the tables of the body, and that a preset and the lists it can be
//! exchanged from. The seed of the point picks one of them, and then the groups of the preset get their chance one after
//! the other. The first one that passes its tests wins the point.

use super::ObjectRules;
use super::chance::{Rolls, percent};
use super::presets::{Group, Preset};

/// What the game adds to the seed when the picked preset had no group for the point.
const NEXT_PICK: u32 = 100;

/// A kind of ground: an entry of `brushes` in the planet data.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct GroundKind {
    /// The first preset of a list can be exchanged for any of the list. Each has its weight.
    pub lists: Vec<Vec<(u32, usize)>>,
    /// The preset near the sea.
    pub coast: Option<usize>,
}

/// A point on the ground, as the tests of the groups see it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Site {
    pub seed: u32,
    /// Places in the lists of the body.
    pub ground: usize,
    pub preset: usize,
    /// A second preset that adds its groups to those of the first.
    pub coast: Option<usize>,
    /// Metres over the radius of the body.
    pub height: f32,
    pub mask: i32,
}

impl ObjectRules {
    /// The group that wins the point, and the seed that all its models share. `on_bedrock` says whether the ground is
    /// bare rock for a group that moves the limit by that much.
    pub(super) fn choose(&self, site: &Site, on_bedrock: impl Fn(f64) -> bool) -> Option<(&Group, u32)> {
        let coast = site.coast.map(|preset| &self.presets.presets[preset]);
        let (mut seed, mut tries, mut tried) = (site.seed, 1, 0);
        while tried < tries {
            tried += 1;
            let pick = self.pick(site.ground, site.preset, seed);
            tries = pick.of;
            // The groups always get the first seed.
            if let Some(found) = self.first_group(site, &self.presets.presets[pick.preset], coast, &on_bedrock) {
                return Some(found);
            }
            seed = seed.wrapping_add(pick.next);
        }
        None
    }

    /// The preset for one try on a kind of ground, in place of `preset`.
    pub(super) fn pick(&self, ground: usize, preset: usize, seed: u32) -> Pick {
        let lists = &self.ground_kinds[ground].lists;
        let mut of = 1;
        for index in 0..lists.len() as u32 {
            let list = &lists[seed.wrapping_add(index) as usize % lists.len()];
            if list.first().is_none_or(|(_, first)| *first != preset) {
                continue;
            }
            of = list.len();
            if of == 1 {
                break;
            }
            let Some(roll) = seed.checked_rem(list.iter().map(|(weight, _)| weight).sum()) else { continue };
            let mut before = 0;
            for (weight, picked) in list {
                // A roll on a limit is in no part, so the game goes on to the next list.
                if roll > before && roll < before + weight {
                    return Pick { preset: *picked, of, next: NEXT_PICK };
                }
                before += weight;
            }
        }
        Pick { preset, of, next: 0 }
    }

    fn first_group<'a>(&self, site: &Site, preset: &'a Preset, coast: Option<&'a Preset>, on_bedrock: impl Fn(f64) -> bool) -> Option<(&'a Group, u32)> {
        let groups: Vec<_> = preset.groups.iter().chain(coast.into_iter().flat_map(|coast| &coast.groups)).collect();
        // The game makes a 32-bit float of the seed first.
        let start = site.seed as f32 as u64 as u32;
        (0..groups.len() as u32).zip(Rolls::new(site.seed)).find_map(|(index, roll)| {
            let group = groups[start.wrapping_add(index) as usize % groups.len()];
            let [lowest, highest] = group.elevation;
            let wins = !(coast.is_some() && group.on_bedrock)
                && group.ground_cover.is_empty()
                && !group.brushes.is_empty()
                && percent(roll) < group.chance
                // A body with no sea has no such limits.
                && (self.sea.is_none() || site.height > lowest && site.height <= highest)
                && (group.mask[0]..=group.mask[1]).contains(&site.mask)
                && on_bedrock(group.bedrock_offset) == group.on_bedrock;
            wins.then(|| (group, roll.wrapping_add(index)))
        })
    }
}

/// A picked preset.
#[derive(Debug, PartialEq)]
pub(super) struct Pick {
    pub preset: usize,
    /// How many presets the list has: the game tries as often.
    of: usize,
    /// What the seed grows by for the next try.
    next: u32,
}

#[cfg(test)]
mod tests {
    use super::super::tests::{cover, group, rules};
    use super::*;

    const SITE: Site = Site { seed: 0, ground: 0, preset: 0, coast: None, height: 10.0, mask: 100 };

    /// The names of the groups are their chances.
    fn won(rules: &ObjectRules, site: Site) -> Option<f32> {
        rules.choose(&site, |_| false).map(|(group, _)| group.chance)
    }

    #[test]
    fn the_seed_picks_the_first_group_and_the_others_follow() {
        let rules = rules(&[&[group(100.5), group(101.5), group(102.5)]], &[]);
        assert_eq!([0, 1, 2, 3].map(|seed| won(&rules, Site { seed, ..SITE })), [Some(100.5), Some(101.5), Some(102.5), Some(100.5)]);
        // 4294967295 is no 32-bit float: it becomes 2^32, which wraps to 0.
        assert_eq!(won(&rules, Site { seed: u32::MAX, ..SITE }), Some(100.5));
    }

    #[test]
    fn a_group_that_fails_a_test_gives_the_point_to_the_next_one() {
        type Change = fn(&mut Group);
        let changes: [(Change, bool); 9] = [
            (|_| {}, true),
            (|group| group.chance = 0.0, false),
            (|group| group.elevation = [10.0, 20.0], false),
            (|group| group.elevation = [9.0, 10.0], true),
            (|group| group.mask = [101, 255], false),
            (|group| group.mask = [100, 100], true),
            (|group| group.on_bedrock = true, false),
            (|group| group.ground_cover = vec![cover(|_| {})], false),
            (|group| group.brushes.clear(), false),
        ];
        for (index, (change, wins)) in changes.into_iter().enumerate() {
            let mut first = group(101.0);
            change(&mut first);
            let chance = first.chance;
            let rules = rules(&[&[first, group(102.0)]], &[]);
            assert_eq!(won(&rules, SITE), Some(if wins { chance } else { 102.0 }), "change {index}");
        }
    }

    /// Each group has its own roll, also a group that was not asked. The game compares the roll as a part of 100.
    #[test]
    fn the_chance_uses_the_roll_of_the_group() {
        let rolls: Vec<u32> = Rolls::new(7).take(2).collect();
        let percent = percent(rolls[1]);
        for (chance, wins) in [(percent + 0.01, true), (percent - 0.01, false)] {
            // Seed 7 starts with group 1 of 2.
            let rules = rules(&[&[group(chance), group(0.0)]], &[]);
            let found = rules.choose(&Site { seed: 7, ..SITE }, |_| false);
            assert_eq!(found.map(|(_, seed)| seed), wins.then(|| rolls[1].wrapping_add(1)));
        }
    }

    #[test]
    fn a_body_with_no_sea_has_no_limits_of_height() {
        let mut high = group(101.0);
        high.elevation = [5000.0, 6000.0];
        let mut rules = rules(&[&[high]], &[]);
        assert_eq!(won(&rules, SITE), None);
        rules.sea = None;
        assert_eq!(won(&rules, SITE), Some(101.0));
    }

    /// The coast adds its groups after those of the ground, and then no group stands on bare rock.
    #[test]
    fn the_coast_is_a_second_preset() {
        let mut rock = group(101.0);
        rock.on_bedrock = true;
        let rules = rules(&[&[rock, group(102.0)], &[group(103.0)]], &[]);
        let won = |seed, coast, bedrock| rules.choose(&Site { seed, coast, ..SITE }, |_| bedrock).map(|(group, _)| group.chance);
        assert_eq!([won(0, None, true), won(0, None, false), won(2, None, false)], [Some(101.0), Some(102.0), Some(102.0)]);
        assert_eq!([won(0, Some(1), true), won(0, Some(1), false), won(2, Some(1), false), won(1, Some(1), false)], [None, Some(102.0), Some(103.0), Some(102.0)]);
    }

    #[test]
    fn the_weights_of_a_list_exchange_the_preset() {
        let presets: [&[Group]; 4] = [&[group(101.0)], &[group(102.0)], &[group(103.0)], &[group(104.0)]];
        // The first list is for another preset.
        let rules = rules(&presets, &[&[(10, 3), (10, 2)], &[(30, 0), (20, 1)]]);
        let picked = |seed: u32| rules.pick(0, 0, seed).preset;
        assert_eq!([1, 29, 31, 49, 51].map(picked), [0, 0, 1, 1, 0]);
        // Limits are in no part. Then the preset of the point stays, and the next try gets the same seed.
        assert_eq!([0, 30].map(|seed| rules.pick(0, 0, seed)), [0, 30].map(|_| Pick { preset: 0, of: 2, next: 0 }));
    }

    #[test]
    fn a_preset_with_no_group_for_the_point_gives_it_to_another_one() {
        let presets: [&[Group]; 2] = [&[], &[group(102.0)]];
        // 100 more is 100 % 70 = 30 more: from the first part into the second one.
        let rules = rules(&presets, &[&[(35, 0), (35, 1)]]);
        assert_eq!(won(&rules, Site { seed: 10, ..SITE }), Some(102.0));
        // From 3 to 33 is still the first part, and a list of two has two tries.
        assert_eq!(won(&rules, Site { seed: 3, ..SITE }), None);
    }
}
