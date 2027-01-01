//! The low fog of a body, by the rule of the game: [`GroundFog`] has the values, and [`GroundFog::nodes`] gives them to the nodes.
//!
//! The rule is that of the `PlanetAtmospherics` shaders (WOR-5027, compared with the buffers of a frame of microTech and one of Nyx I). It is in the nodes
//! (`planet_air_fog.rs` in `starbreaker-nodes`). Here are the units:
//!
//! - Heights are real kilometres over the ground of the air, and the coefficients are per kilometre of a planet of [`GAME_RADIUS`], as for the air.
//! - The density doubles `GradientScale` times in a kilometre, at most [`MOST_DOUBLINGS`] times in all.
//! - Older files have only the scatter of the Mie part (`Beta`), and newer ones its extinction (`BetaEx`) and the part of that which is scatter (`Albedo`).
//!
//! `GradientStart` is 0 on each body. The shaders read neither that nor the other fields of the part that are not here (`FadeInHeightTop`, `ImpactOnMultiscatter`).

use serde::{Deserialize, Serialize};
use serde_json::Value as Json;
use starbreaker_nodes as nodes;

use super::air::{GAME_RADIUS, MIE_ALBEDO};

/// A constant of the engine, seen in the buffers of the same frames: 14.4 in the data of microTech is 10 there.
const MOST_DOUBLINGS: f64 = 10.0;

/// The low fog of a body: `groundFogParams`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GroundFog {
    #[serde(rename(deserialize = "General"))]
    pub heights: FogHeights,
    #[serde(rename(deserialize = "Rayleigh"))]
    pub rayleigh: FogRayleigh,
    #[serde(rename(deserialize = "Mie"))]
    pub mie: FogMie,
    #[serde(rename(deserialize = "Dissipation"))]
    pub dissipation: FogDissipation,
    #[serde(rename(deserialize = "Textures"))]
    pub textures: FogTextures,
}

/// The lowest and the highest top of the fog, in kilometres.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct FogHeights {
    #[serde(rename(deserialize = "MinFogHeight"))]
    pub lowest: f32,
    #[serde(rename(deserialize = "MaxFogHeight"))]
    pub highest: f32,
}

/// How a part of the fog gets thicker from its top down.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct FogGradient {
    #[serde(rename(deserialize = "GradientScale"))]
    pub scale: f32,
    /// In kilometres.
    #[serde(rename(deserialize = "GradientLength"))]
    pub length: f32,
    /// On the coefficients.
    #[serde(rename(deserialize = "Intensity"))]
    pub intensity: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct FogRayleigh {
    #[serde(flatten)]
    pub gradient: FogGradient,
    #[serde(rename(deserialize = "Beta"))]
    pub beta: [f32; 3],
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct FogMie {
    #[serde(flatten)]
    pub gradient: FogGradient,
    /// Only in the older files.
    #[serde(rename(deserialize = "Beta"), default)]
    pub beta: Option<[f32; 3]>,
    /// Only in the newer files, as the next one.
    #[serde(rename(deserialize = "BetaEx"), default)]
    pub beta_ex: Option<[f32; 3]>,
    #[serde(rename(deserialize = "Albedo"), default)]
    pub albedo: Option<f32>,
    #[serde(rename(deserialize = "G"))]
    pub g: f32,
}

/// The sun takes some of the fog away: [`nodes::FogLoss`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct FogDissipation {
    #[serde(rename(deserialize = "PhaseShift"))]
    pub phase_shift: f32,
    #[serde(rename(deserialize = "Slope"))]
    pub slope: f32,
    #[serde(rename(deserialize = "Bias"))]
    pub bias: f32,
    #[serde(rename(deserialize = "Scale"))]
    pub scale: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FogTextures {
    /// The height of the top and the amount, by longitude and latitude: first as the file names it, then the P4k path.
    #[serde(rename(deserialize = "globalHeightMap"))]
    pub map: String,
}

impl GroundFog {
    /// The fog in the part `groundFogParams`, or `None` where it is off: then the other fields are not read.
    pub(super) fn parse(part: Json) -> Result<Option<Self>, serde_json::Error> {
        #[derive(Deserialize)]
        struct Switch {
            #[serde(rename = "General")]
            general: Enabled,
        }
        #[derive(Deserialize)]
        struct Enabled {
            #[serde(rename = "Enabled")]
            enabled: bool,
        }
        if !Switch::deserialize(&part)?.general.enabled {
            return Ok(None);
        }
        serde_json::from_value(part).map(Some)
    }

    /// The fog for the nodes, which still need the path of the map and the empties. `radius` is that of the ground of the air in metres, `dims_sun`, `sky_tint` and `body_axes` are those
    /// of [`nodes::GroundFog`]. `None` for a fog that nobody sees. The error says which value has no meaning.
    pub(super) fn nodes(&self, radius: f64, dims_sun: bool, sky_tint: Option<[f64; 3]>, body_axes: [[f64; 3]; 3]) -> Result<Option<nodes::GroundFog<'static>>, String> {
        let length = |kilometres: f32| f64::from(kilometres) * 1000.0 / radius;
        let coefficient = |beta: [f32; 3], gradient: FogGradient| beta.map(|channel| f64::from(channel) * f64::from(gradient.intensity) * GAME_RADIUS);
        let part = |name: &str, gradient: FogGradient, scatter: [f64; 3], extinction: [f64; 3]| {
            if extinction == [0.0; 3] {
                return Ok(None);
            }
            for (field, value) in [("GradientScale", gradient.scale), ("GradientLength", gradient.length)] {
                if !(value.is_finite() && value > 0.0) {
                    return Err(format!("groundFogParams: {name}.{field} is {value}"));
                }
            }
            let doublings = (f64::from(gradient.scale) * f64::from(gradient.length)).min(MOST_DOUBLINGS);
            Ok(Some(nodes::FogPart { length: length(gradient.length), doublings, scatter, extinction }))
        };
        let of_rayleigh = coefficient(self.rayleigh.beta, self.rayleigh.gradient);
        let rayleigh = part("Rayleigh", self.rayleigh.gradient, of_rayleigh, of_rayleigh)?;
        let (beta, scatter, extinction) = match self.mie {
            FogMie { beta_ex: Some(beta), albedo: Some(albedo), .. } => (beta, f64::from(albedo), 1.0),
            FogMie { beta: Some(beta), .. } => (beta, 1.0, 1.0 / MIE_ALBEDO),
            _ => return Err("groundFogParams: Mie has no Beta, and no BetaEx with Albedo".into()),
        };
        let of_mie = |factor: f64| coefficient(beta, self.mie.gradient).map(|channel| channel * factor);
        let mie = part("Mie", self.mie.gradient, of_mie(scatter), of_mie(extinction))?;
        if rayleigh.is_none() && mie.is_none() {
            return Ok(None);
        }
        let FogDissipation { phase_shift, slope, bias, scale } = self.dissipation;
        Ok(Some(nodes::GroundFog {
            map: "",
            bottom: length(self.heights.lowest),
            height: length(self.heights.highest) - length(self.heights.lowest),
            rayleigh,
            mie,
            mie_g: self.mie.g.into(),
            loss: (scale != 0.0).then(|| nodes::FogLoss { scale: scale.into(), slope: slope.into(), bias: bias.into(), turn: phase_shift.into() }),
            dims_sun,
            sky_tint,
            sun_axes: [0; 3],
            body_axes,
        }))
    }
}

#[cfg(test)]
pub(super) mod tests {
    use serde_json::json;

    use super::*;

    /// The values of `stanton4`.
    pub(crate) fn ground_fog() -> Json {
        json!({
            "General": { "Enabled": true, "MaxFogHeight": 1.5, "MinFogHeight": 0.5, "EnableHeightBasedFadeIn": true, "FadeInHeightTop": 4.5, "FadeInHeightBottom": 4.0 },
            "Rayleigh": { "GradientScale": 28.85390091, "GradientStart": 0.0, "GradientLength": 0.5, "Beta": [0.0058, 0.0135, 0.033], "Intensity": 1.0 },
            "Mie": { "GradientScale": 9.618, "GradientStart": 0.0, "GradientLength": 0.5, "Beta": [0.004, 0.004, 0.004], "Intensity": 1.0, "G": 0.5 },
            "Dissipation": { "PhaseShift": 0.0625, "Slope": 10.0, "Bias": 0.1, "Scale": 0.0 },
            "Textures": { "globalHeightMap": "textures/moon/fog.tif" },
        })
    }

    const AXES: [[f64; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

    fn nodes_of(part: Json) -> Result<Option<nodes::GroundFog<'static>>, String> {
        GroundFog::parse(part).unwrap().unwrap().nodes(1e6, true, None, AXES)
    }

    fn near(got: f64, wanted: f64) {
        assert!((got / wanted - 1.0).abs() < 1e-5, "{got}, not {wanted}");
    }

    /// Against the buffer of a frame of microTech: 10 doublings at the most, and the Mie part absorbs a tenth.
    #[test]
    fn an_older_file_has_the_numbers_of_the_game() {
        let fog = nodes_of(ground_fog()).unwrap().unwrap();
        let (rayleigh, mie) = (fog.rayleigh.unwrap(), fog.mie.unwrap());
        near(fog.bottom, 0.0005);
        near(fog.height, 0.001);
        near(rayleigh.length, 0.0005);
        near(rayleigh.doublings, 10.0);
        near(rayleigh.extinction[1], 85.86);
        near(mie.doublings, 4.809);
        near(mie.scatter[0], 25.44);
        near(mie.extinction[0], 25.44 / 0.9);
        assert_eq!((fog.loss, fog.dims_sun), (None, true));
    }

    /// The newer layout, as `nyx1` has it, with the sun that takes the fog away.
    #[test]
    fn a_newer_file_has_the_extinction() {
        let mut part = ground_fog();
        part["Mie"] = json!({ "GradientScale": 1.0, "GradientLength": 1.5, "BetaEx": [0.004, 0.003, 0.002], "Intensity": 100.0, "Albedo": 0.8, "G": 0.8 });
        part["Dissipation"]["Scale"] = 0.6.into();
        let fog = nodes_of(part).unwrap().unwrap();
        let mie = fog.mie.unwrap();
        near(mie.extinction[0], 0.4 * GAME_RADIUS);
        near(mie.scatter[0], 0.32 * GAME_RADIUS);
        near(fog.loss.unwrap().turn, 0.0625);
    }

    /// `pyro5a` has no Rayleigh part, and its gradient is then not used.
    #[test]
    fn a_part_with_no_fog_is_not_there() {
        let mut part = ground_fog();
        part["Rayleigh"]["Beta"] = json!([0.0, 0.0, 0.0]);
        part["Rayleigh"]["GradientScale"] = 0.0.into();
        let fog = nodes_of(part.clone()).unwrap().unwrap();
        assert!(fog.rayleigh.is_none() && fog.mie.is_some());
        part["Mie"]["Intensity"] = 0.0.into();
        assert_eq!(nodes_of(part).unwrap(), None);
    }

    #[test]
    fn a_fog_that_is_off_or_has_no_meaning() {
        assert_eq!(GroundFog::parse(json!({ "General": { "Enabled": false } })).unwrap(), None);
        let mut part = ground_fog();
        part["Mie"]["GradientLength"] = 0.0.into();
        assert!(nodes_of(part.clone()).unwrap_err().contains("Mie.GradientLength is 0"));
        part["Mie"] = json!({ "GradientScale": 1.0, "GradientLength": 1.5, "Intensity": 1.0, "G": 0.8 });
        assert!(nodes_of(part.clone()).unwrap_err().contains("no Beta"));
        part.as_object_mut().unwrap().remove("Textures");
        assert!(GroundFog::parse(part).unwrap_err().to_string().contains("Textures"));
    }
}
