//! The place of a player on a body, from the position that the game shows: [`find_player`].
//!
//! `r_DisplayInfo 3` shows lines such as `Zone: nyx1 Pos: -611.9963km 600.8405km 517.6280km`. The zone of a body has the
//! `entityName` of its container ([`Body::zone`]), and a position in it is from the centre of the body, in the axes that
//! turn with it: those of an [`super::Area`]. The zones of a ship, of the star system and of the root are not bodies.

use glam::DVec3;
use serde::Serialize;

use super::ground::highest_ground;
use super::places::latitude_longitude;
use super::{Body, Planet, StarSystem};
use crate::Error;

/// Where a player is on a body.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PlayerPlace {
    /// Id of the body.
    pub body: String,
    /// English name of the body.
    pub name: String,
    /// In degrees, as `longitude`.
    pub latitude: f64,
    pub longitude: f64,
}

/// The place in `text`: one or more lines of the overlay, or only the three numbers of a position on the body `open`.
/// A number has `km` or `m`; without a unit they are metres. The first position near the ground of its body counts.
pub fn find_player(systems: &[StarSystem], open: &str, text: &str) -> Result<PlayerPlace, Error> {
    let mut bodies = Vec::new();
    systems.iter().for_each(|system| flatten(&system.bodies, &mut bodies));
    let mut refused = None;
    let mut zones = Vec::new();
    for Reading { zone, metres } in readings(text).map_err(Error::Other)? {
        let body = bodies.iter().find(|body| match &zone {
            Some(zone) => body.zone.as_ref().is_some_and(|name| name.eq_ignore_ascii_case(zone)),
            None => body.id == open,
        });
        // A star has no ground.
        let Some((body, planet)) = body.and_then(|body| Some((body, body.planet.as_ref()?))) else {
            zones.extend(zone);
            continue;
        };
        match planet.as_ref().map_err(|error| Error::Other(error.to_string())).and_then(|planet| check_near_ground(&body.name, planet, metres)) {
            Ok(()) => {
                let [latitude, longitude] = latitude_longitude(metres.into());
                return Ok(PlayerPlace { body: body.id.clone(), name: body.name.clone(), latitude, longitude });
            }
            Err(error) => {
                refused.get_or_insert(error);
            }
        }
    }
    Err(refused.unwrap_or_else(|| {
        Error::Other(format!("No position on a planet or moon. These zones are not one: {}. Take the line with the zone of the body.", zones.join(", ")))
    }))
}

fn flatten<'a>(bodies: &'a [Body], found: &mut Vec<&'a Body>) {
    for body in bodies {
        found.push(body);
        flatten(&body.children, found);
    }
}

/// Fails for a position that is farther from the radius of the body than the whole range of its height maps.
fn check_near_ground(name: &str, planet: &Planet, metres: DVec3) -> Result<(), Error> {
    let radius = f64::from(planet.radius);
    let range = highest_ground(planet)? - radius + f64::from(planet.height_negative_offset) * f64::from(planet.height_scale);
    let distance = metres.length();
    if (distance - radius).abs() <= range {
        return Ok(());
    }
    Err(Error::Other(format!(
        "This position is not near the ground of {name}: it is {:.1} km from the centre, and the ground is about {:.1} km from it. \
         A position in the star system or in a ship does not work.",
        distance / 1000.0,
        radius / 1000.0,
    )))
}

struct Reading {
    zone: Option<String>,
    metres: DVec3,
}

fn readings(text: &str) -> Result<Vec<Reading>, String> {
    // A web page can have the minus sign in place of the hyphen.
    let text = text.replace('\u{2212}', "-").replace(':', ": ");
    let words: Vec<&str> = text.split_whitespace().map(|word| word.trim_matches([',', ';'])).filter(|word| !word.is_empty()).collect();
    let is = |label: &'static str| move |word: &&str| word.eq_ignore_ascii_case(label);
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(label) = words[from..].iter().position(is("pos:")) {
        let (before, after) = (&words[from..from + label], from + label + 1);
        let zone = match before.iter().rposition(is("zone:")) {
            Some(at) => before.get(at + 1),
            None => before.last(),
        };
        let (metres, used) = metres(&words[after..])?;
        found.push(Reading { zone: zone.map(|zone| (*zone).to_owned()), metres });
        from = after + used;
    }
    if !found.is_empty() {
        return Ok(found);
    }
    if ["coordinates:", "x:"].into_iter().any(|label| words.iter().any(is(label))) {
        return Err("The answer of /showlocation does not work here. Take the position that r_DisplayInfo 3 shows.".into());
    }
    let (metres, used) = metres(&words)?;
    if used < words.len() {
        return Err(format!("There is more than three numbers: {}", words[used..].join(" ")));
    }
    Ok(vec![Reading { zone: None, metres }])
}

/// The three numbers at the start of `words` in metres, and how many words they are.
fn metres(words: &[&str]) -> Result<(DVec3, usize), String> {
    let mut used = 0;
    let mut numbers = [0.0; 3];
    let mut units = [None; 3];
    for (number, unit) in numbers.iter_mut().zip(&mut units) {
        let word = words.get(used).ok_or("A position has three numbers, such as: -611.9963km 600.8405km 517.6280km")?.to_ascii_lowercase();
        used += 1;
        let digits = word.trim_end_matches(|letter: char| letter.is_ascii_alphabetic());
        *number = digits.parse().map_err(|_| format!("{word} is not a number"))?;
        *unit = metres_of(&word[digits.len()..])?;
        if unit.is_none() && let Some(Ok(Some(next))) = words.get(used).map(|word| metres_of(&word.to_ascii_lowercase())) {
            *unit = Some(next);
            used += 1;
        }
    }
    let units = match units {
        [None, None, None] => [1.0; 3],
        // `1 2 3 km`
        [None, None, Some(unit)] => [unit; 3],
        [Some(x), Some(y), Some(z)] => [x, y, z],
        _ => return Err("One of the three numbers has no unit. Give each one km or m.".into()),
    };
    Ok((DVec3::from(numbers) * DVec3::from(units), used))
}

/// The length of a unit in metres. `None` for no unit.
fn metres_of(unit: &str) -> Result<Option<f64>, String> {
    match unit {
        "" => Ok(None),
        "m" => Ok(Some(1.0)),
        "km" => Ok(Some(1000.0)),
        _ => Err(format!("{unit} is not a unit. Take km or m.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::planet::tests::{body_json, read};

    /// `moon1` in the zone `OOC_Moon_1` goes around a star in the zone `OOC_Star`, next to `moon2`. The ground of both is
    /// 295 km from the centre, give or take 5 km.
    fn find(text: &str) -> Result<PlayerPlace, String> {
        let body = |id: &str, zone: &str, planet, children| Body {
            id: id.into(), name: id.to_uppercase(), zone: Some(zone.into()), kind: None, placed: true, planet, children,
        };
        let moons = vec![body("moon1", "OOC_Moon_1", Some(Ok(planet())), vec![]), body("moon2", "moon2", Some(Ok(planet())), vec![])];
        let systems = [StarSystem { id: "a".into(), bodies: vec![body("star", "OOC_Star", None, moons)] }];
        find_player(&systems, "moon1", text).map_err(|error| error.to_string())
    }

    fn planet() -> Planet {
        read(&body_json()).unwrap()
    }

    fn at(body: &str, latitude: f64, longitude: f64) -> Result<PlayerPlace, String> {
        Ok(PlayerPlace { body: body.into(), name: body.to_uppercase(), latitude, longitude })
    }

    #[test]
    fn three_numbers_are_a_place_on_the_open_body() {
        for text in ["0km -295.5km 0km", "0 -295.5 0 km", "0, -295500, 0", "0m -295.5 km 0m", "0 \u{2212}295500 0 m", "Pos: 0m -295.5km 0m"] {
            assert_eq!(find(text), at("moon1", 0.0, -90.0), "{text}");
        }
    }

    #[test]
    fn the_line_of_the_body_counts() {
        assert_eq!(find("Zone: OOC_Moon_1 Pos: 0.0000km 0.0000km 295.0000km"), at("moon1", 90.0, 0.0));
        assert_eq!(find("zone:moon2 pos:0km 295km 0km"), at("moon2", 0.0, 90.0));
        let lines = "Zone: ANVL_Ship_12 Pos: 1.5m 2.0m 0.5m\nZone: moon2 Pos: 0km 295km 0km Rot: 1 2 3\n\
                     Zone: SolarSystem_7 Pos: 0km 1295km 5km\nZone: Root Pos: 0km 1295km 5km";
        assert_eq!(find(lines), at("moon2", 0.0, 90.0));
        assert_eq!(find(&lines.replace('\n', " ")), at("moon2", 0.0, 90.0));
        // The body that a moon goes around can have a line too.
        assert_eq!(find("Zone: OOC_Moon_1 Pos: 90000km 0km 0km\nZone: moon2 Pos: 0km 295km 0km"), at("moon2", 0.0, 90.0));
    }

    #[test]
    fn a_position_that_is_not_on_a_body_is_refused() {
        let refused = |text: &str, reason: &str| {
            let error = find(text).unwrap_err();
            assert!(error.contains(reason), "{text}: {error}");
        };
        refused("Zone: SolarSystem_7 Pos: 0km 295km 0km\nZone: Root Pos: 0km 295km 0km", "are not one: SolarSystem_7, Root.");
        refused("Zone: OOC_Star Pos: 0km 295km 0km", "are not one: OOC_Star.");
        refused("Zone: moon2 Pos: 0km 0km 395km", "not near the ground of MOON2: it is 395.0 km from the centre");
        refused("22462085km 37185744km 0km", "not near the ground of MOON1");
        refused("0 0 0", "not near the ground");
        refused("Coordinates: x:0 y:295000 z:0", "/showlocation");
        refused("0km 295km", "three numbers");
        refused("", "three numbers");
        refused("0km 295km 0km 4km", "more than three numbers");
        refused("0km 295,5km 0km", "295,5km is not a number");
        refused("nan nan nan", "is not a number");
        refused("0km 295 0km", "has no unit");
        refused("0ly 0ly 0ly", "ly is not a unit");
    }
}
