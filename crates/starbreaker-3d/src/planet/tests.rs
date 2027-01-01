//! Reads made-up bodies from a small archive that the test writes. No game data.

use serde_json::{Value, json};
use starbreaker_chunks::known_types::crch;
use starbreaker_p4k::MappedP4k;

use super::*;

const FILE: &str = r"Data\System\Test\moon1.socpak::moon1.ale";

/// An archive on disk that goes away with the test.
pub(super) struct Archive {
    pub(super) p4k: MappedP4k,
    _file: tempfile::NamedTempFile,
}

pub(super) fn archive(files: &[(&str, Vec<u8>)]) -> Archive {
    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(file.path(), zip(files)).unwrap();
    Archive { p4k: MappedP4k::open(file.path()).unwrap(), _file: file }
}

/// A ZIP with stored members.
pub(super) fn zip(files: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let (mut out, mut directory) = (Vec::new(), Vec::new());
    for (name, data) in files {
        let offset = out.len() as u32;
        // Version, flags, method, time, date, CRC, sizes, name length, extra length.
        let mut fields = vec![20, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        fields.extend(crc32fast::hash(data).to_le_bytes());
        fields.extend((data.len() as u32).to_le_bytes());
        fields.extend((data.len() as u32).to_le_bytes());
        fields.extend((name.len() as u16).to_le_bytes());
        fields.extend([0, 0]);
        out.extend(b"PK\x03\x04");
        out.extend(&fields);
        out.extend(name.as_bytes());
        out.extend(data);
        directory.extend(b"PK\x01\x02\x14\x00");
        directory.extend(&fields);
        // Comment length, disk, internal and external attributes.
        directory.extend([0; 10]);
        directory.extend(offset.to_le_bytes());
        directory.extend(name.as_bytes());
    }
    let start = out.len() as u32;
    out.extend(&directory);
    out.extend(b"PK\x05\x06\x00\x00\x00\x00");
    out.extend((files.len() as u16).to_le_bytes());
    out.extend((files.len() as u16).to_le_bytes());
    out.extend((directory.len() as u32).to_le_bytes());
    out.extend(start.to_le_bytes());
    out.extend([0, 0]);
    out
}

/// A CrCh file with one version-21 chunk per payload.
pub(super) fn ale(chunks: &[(u16, &[u8])]) -> Vec<u8> {
    let mut out = b"CrCh".to_vec();
    out.extend(0x746u32.to_le_bytes());
    out.extend((chunks.len() as u32).to_le_bytes());
    out.extend(16u32.to_le_bytes());
    let mut offset = 16 + 16 * chunks.len() as u32;
    for (kind, data) in chunks {
        out.extend(kind.to_le_bytes());
        out.extend(21u16.to_le_bytes());
        out.extend(0i32.to_le_bytes());
        out.extend((data.len() as u32).to_le_bytes());
        out.extend(offset.to_le_bytes());
        offset += data.len() as u32;
    }
    for (_, data) in chunks {
        out.extend(*data);
    }
    out
}

pub(super) fn body_json() -> Value {
    let table = |value: u8| json!({
        "mip0": [[[value, 1, 2, 3], [4, 5, 6, 7]], [[8, 9, 10, 11], [12, 13, 14, 15]]],
        "mip1": [[[16, 17, 18, 19]]],
    });
    json!({
        "version": 21,
        "GUID": "guid-1",
        "data": {
            "unread": [1, 2, 3],
            "General": {
                "bV5Planet": "eV4",
                "fRotationSpeed": 4.11999989,
                "uniqueEcoSystemsGUIDs": ["abc"],
                "textureLayers": { "localHumidityInfluence": 64, "localTemperatureInfluence": 32, "groundLayers": [{ "textureName": "sand/sand_diff.dds" }] },
                "uniqueObjectPresetsGUIDs": ["00000000-0000-0000-0000-000000000000"],
                "tSphere": {
                    // The game leaves out the extension of some bodies.
                    "sMaterialTerrainPlanet": "textures/moon/surface",
                    "fPlanetTerrainRadius": 295000.0,
                    "fScaleH": 4096.0,
                    "fNegativeOffsetWorld": 0.5,
                    "bHemisphereMapping": false,
                    "bGasGiant": false,
                    "fFractalScale": 2.0,
                    "fGScale": 1.0,
                    "bRandomOffsetsIn2D": true,
                    "fBedrockSlopeCutoff": 0.2,
                },
            },
            "atmoParams": {
                "General": { "AtmoHeight": 32.0, "AvgGroundReflectance": 0.1, "AvgGroundReflectanceTint": [1.0, 0.9, 0.8] },
                "Rayleigh": { "HeightScale": 3.5, "Beta": [0.1, 0.2, 0.3] },
                "Mie": { "HeightScale": 1.0, "Beta": [0.4, 0.5, 0.6], "G": 0.7, "RampStart": 0.0, "RampDistance": 100.0 },
                "Absorption": { "LayerHeight": 1.0, "LayerThickness": 12.0, "Beta": [0.7, 0.8, 0.9] },
                "Shading": { "SkyIrradianceBoost": 2.0, "NightSkyIrradianceBoost": 3.0, "InscatterTint": [0.5, 0.6, 0.7], "SunAngularRadius": 0.25 },
                "NightSky": { "Brightness": 0.01, "Tint": [0.2, 0.3, 0.4] },
                "Radiometry": { "UseSolarIrradiance": true },
                "UnifiedRaymarching": { "UseNewMultiscatterLut": true },
                "SunIntensityByAltitude": { "Enabled": true, "Intensity": 30.0, "Surface Intensity": 5000.0, "HighAltitude": 80.0, "LowAltitude": 3.0 },
                "SunDisc": { "IntensityScale": 0.02, "G": 0.97, "HeightScale": 1.25 },
            },
            "cloudParams": {
                "General": { "Enabled": false, "LayerHeight": 4.0, "Tint": [1.0, 0.5, 0.25] },
                "Animation": { "UOffset": 0.5, "USlideSpeed": 0.0001 },
                "Textures": { "globalCloudsMap": "textures/moon/gone.tif" },
            },
            "volCloudParams": {
                "General": { "Enabled": false },
                "Animation": { "EnableDynamicGlobalPropertyMap": true, "WindSpeed": 90.0, "ShapeNoiseWindSpeedRatio": 0.25 },
                "Textures": { "GlobalPropertyMap": "", "TintGradientMap": "" },
            },
            "groundFogParams": { "General": { "Enabled": false } },
            "oceanParams": {
                "General": { "Enabled": false, "Frozen": true },
                "Geometry": { "MaterialOceanPlanet": "engine/gone.mtl", "OceanRadius": -3.0 },
            },
            "nearColorGlossLUT": table(0),
            "bedrockColorGlossLUT": table(200),
            "globalSplatXY": [4, 4],
            "objectPresetLUT": [[0, 0], [0, 0]],
            "groundTexIDLUT": [[0, 32], [0, 0]],
        },
    })
}

/// Slot 4 holds a name that says "splat", so a reader that goes by the name fails.
pub(super) const SURFACE: &str = r#"<Material Shader="PlanetTerrain" Specular="0.03,0.04,0.05"><Textures>
    <Texture Map="TexSlot4" File="Textures/moon/odd_splat_name.tif"/>
    <Texture Map="TexSlot3" File="Textures/moon/s.tif"/>
    <Texture Map="TexSlot8" File="Textures/moon/h.dds"/>
</Textures><PublicParams MidLUTDist="60"/></Material>"#;

pub(super) fn body(json: &Value) -> Vec<u8> {
    zip(&[("moon1.ale", ale(&[(0x2, &[0; 4]), (crch::PLANET, json.to_string().as_bytes())]))])
}

fn with(container: Vec<u8>, surface: &str) -> Archive {
    archive(&[
        (r"Data\System\Test\moon1.socpak", container),
        (r"Data\System\Test\station.socpak", zip(&[("station.ale", ale(&[(0x2, &[0; 4])]))])),
        (r"Data\System\Test\plain.socpak", zip(&[("plain.xml", b"<x/>".to_vec())])),
        (r"Data\Textures\Moon\surface.mtl", crate::test_xml::encode(surface)),
        (r"Data\Textures\Moon\sea.mtl", crate::test_xml::encode(SURFACE)),
        (r"Data\Textures\Moon\odd_splat_name.dds", vec![0]),
        (r"Data\Textures\Moon\s.dds", vec![0]),
        (r"Data\Textures\Moon\h.dds", vec![0]),
        (r"Data\Textures\Moon\clouds.dds", vec![0]),
        (r"Data\Textures\Moon\tint.dds", vec![0]),
    ])
}

pub(super) fn read(json: &Value) -> Result<Planet, Error> {
    find_planet(&with(body(json), SURFACE).p4k, "moon1")
}

fn message(result: Result<Planet, Error>) -> String {
    result.unwrap_err().to_string()
}

#[test]
fn a_body_keeps_its_values_and_source_paths() {
    let planet = find_planet(&with(body(&body_json()), SURFACE).p4k, "MOON1").unwrap();
    assert_eq!((planet.id.as_str(), planet.system.as_str(), planet.guid.as_str()), ("moon1", "Test", "guid-1"));
    assert_eq!(planet.container, r"Data\System\Test\moon1.socpak");
    assert_eq!((planet.format_version, planet.tech, planet.gas_giant), (21, PlanetTech::V4, false));
    // Metres, as the file has them.
    assert_eq!((planet.radius, planet.height_scale, planet.height_negative_offset), (295000.0, 4096.0, 0.5));
    // The game writes an f32 with 9 digits.
    assert_eq!(planet.rotation_speed, 4.12);
    assert_eq!(planet.surface, SurfaceMaterial {
        path: r"Data\Textures\Moon\surface.mtl".into(),
        shader: "PlanetTerrain".into(),
        specular: [0.03, 0.04, 0.05],
        climate_map: r"Data\Textures\Moon\odd_splat_name.dds".into(),
        splat_map: r"Data\Textures\Moon\s.dds".into(),
        height_map: r"Data\Textures\Moon\h.dds".into(),
        offset_map: None,
        middle_colors_from: Some(60.0),
    });
    assert_eq!(planet.surface.middle_colors_fade(), [60.0, 90.0]);
    assert_eq!(planet.ground, GroundSettings {
        tiles: vec!["abc".into()],
        splat_size: [4, 4],
        fractal_scale: 2.0,
        tile_height_scale: 1.0,
        offsets_in_2d: true,
        humidity_influence: 64.0,
        temperature_influence: 32.0,
        bedrock_slope: 0.2,
        textures: vec!["sand/sand_diff.dds".into()],
        texture_table: vec![vec![0, 32], vec![0, 0]],
        v5: None,
    });
    assert_eq!(planet.atmosphere.rayleigh.beta, [0.1, 0.2, 0.3]);
    assert_eq!(planet.atmosphere.absorption.layer_thickness, 12.0);
    assert_eq!(planet.atmosphere.ground, GroundBounce { reflectance: 0.1, tint: [1.0, 0.9, 0.8] });
    assert_eq!(planet.atmosphere.shading, Shading { sky_boost: 2.0, night_sky_boost: 3.0, inscatter_tint: [0.5, 0.6, 0.7], sun_radius: 0.25 });
    assert_eq!(planet.atmosphere.night_sky, NightSky { brightness: 0.01, tint: [0.2, 0.3, 0.4] });
    assert!(planet.atmosphere.solar_irradiance);
    assert!(planet.atmosphere.new_multiscatter && !planet.atmosphere.extended_light_pass);
    assert_eq!(planet.atmosphere.sun_by_altitude, Some(SunByAltitude { intensity: 30.0, high: 80.0, low: 3.0 }));
    assert_eq!(planet.atmosphere.sun_halo, SunHalo { intensity: 0.02, g: 0.97, height_scale: 1.25 });
    let mut off = body_json();
    off["data"]["atmoParams"]["SunIntensityByAltitude"]["Enabled"] = false.into();
    assert_eq!(read(&off).unwrap().atmosphere.sun_by_altitude, None);
    // Most files do not have this one, and one has it and it is off.
    for enabled in [true, false] {
        off["data"]["atmoParams"]["ExtendedLightPass"] = json!({ "Enabled": enabled, "CoverageGain": 1.0 });
        let atmosphere = read(&off).unwrap().atmosphere;
        assert_eq!(atmosphere.extended_light_pass, enabled);
        // `InscatterTint` of the file.
        assert_eq!(atmosphere.sky_tint_under_fog(), enabled.then(|| [0.5_f32, 0.6, 0.7].map(f64::from)));
    }
}

#[test]
fn color_tables_keep_the_row_order_and_the_mips_of_the_file() {
    let planet = read(&body_json()).unwrap();
    assert_eq!(planet.near_colors.mips, [
        ColorMip { size: 2, texels: vec![[0, 1, 2, 3], [4, 5, 6, 7], [8, 9, 10, 11], [12, 13, 14, 15]] },
        ColorMip { size: 1, texels: vec![[16, 17, 18, 19]] },
    ]);
    assert_eq!(planet.bedrock_colors.mips[0].texels[0], [200, 1, 2, 3]);
}

/// The part of clouds that are on. The values are made up.
pub(super) fn volume_clouds() -> Value {
    json!({
        "General": { "Enabled": true, "MinCloudHeight": 2.0, "MaxCloudHeight": 9.0 },
        "Scattering": {
            "Beta": [0.4, 0.8, 1.2], "Albedo": 0.8, "FwdEccentricity": 0.8, "BwdEccentricity": -0.3, "PreferredScatteringDirection": 0.5,
            "NumOctaves": 5, "OctaveAttenuation": 0.5, "OctaveContribution": 0.6, "OctaveEccentricityAttenuation": 0.7,
            "LocalAsymmetryEstimateUnitLength": 0.1, "UseSunlightOctaveAttenuation": false, "Ao": { "Strength": 4.0, "LocalInfluence": 0.25 },
            "EdgeAlbedoControl": {
                "Amplitude": 0.02, "DensityRamp": 0.5, "DensityFalloff": 2.0, "OpticalDepthFalloff": 0.3, "AmbientOcclusionInfluence": 0.25,
            },
        },
        "Shape": {
            "UseImprovedCloudShaping": true, "ShapeNoiseTileFactor": 0.25, "ErosionNoiseTileFactor": 0.5, "ErosionScale": 0.25,
            "DetailedDensityBlendInScale": 0.7, "DetailedDensityBlendInBias": 0.1, "ShapeFactorControl": 1.2,
            "Wind": { "MaxOffset": 4.0, "ShapeImpactScale": -2.0, "ShapeImpactBias": 0.75 },
        },
        "Animation": { "EnableDynamicGlobalPropertyMap": true, "WindSpeed": 90.0, "ShapeNoiseWindSpeedRatio": 0.25 },
        "Textures": {
            "GlobalPropertyMap": "textures/moon/clouds.dds", "GlobalPropertyMapUOffset": 0.25, "CloudTypeMap": "textures/moon/s.dds", "TintGradientMap": "",
            "StencilMap": "textures/moon/h.dds", "TypeOffsetMap": "",
            "ShapeNoiseMap": "textures/moon/s.tif", "ShapeNoiseMin": -0.5, "ShapeNoiseMax": 1.5, "ErosionNoiseMap": "textures/moon/h.dds",
            "MipBias": { "ShapeNoise": -1.0, "ErosionNoise": -2.0 },
        },
        "Shadows": {
            "OpticalDensityWeight": 8.0, "FullShadowTransmittanceThreshold": 0.001,
            "LocalShadows": { "Enabled": true, "NumSteps": 3, "TotalDistance": 0.5, "Nonlinearity": 2.0 },
        },
        "AtmosphereLuts": {
            "MinCloudHeightScale": 0.5, "MaxCloudHeightScale": 1.5, "BetaScale": 0.5, "Albedo": 0.7, "Coverage": 0.8, "DensityMean": 0.3,
            "DensityStd": 0.05, "DensityGradientControl": 4.0, "CloudPatchSize": 2.0,
        },
    })
}

/// The leftovers of a layer that is off name files that do not exist.
#[test]
fn a_layer_that_is_off_is_none_and_one_that_is_on_is_read() {
    let mut json = body_json();
    let planet = read(&json).unwrap();
    // The sea is off, and its level is still the ground of the air.
    assert_eq!(planet.air_radius(), f64::from(planet.radius) - 3.0);
    assert_eq!((planet.ocean, planet.cloud_layer, planet.volume_clouds, planet.ground_fog), (None, None, None, None));

    let data = &mut json["data"];
    data["oceanParams"]["General"]["Enabled"] = true.into();
    data["oceanParams"]["Geometry"]["MaterialOceanPlanet"] = "textures/moon/sea".into();
    data["cloudParams"]["General"]["Enabled"] = true.into();
    data["cloudParams"]["Textures"]["globalCloudsMap"] = "textures/moon/clouds.tif".into();
    data["volCloudParams"] = volume_clouds();
    data["groundFogParams"] = super::ground_fog::tests::ground_fog();
    data["groundFogParams"]["Textures"]["globalHeightMap"] = "textures/moon/clouds.tif".into();
    let planet = read(&json).unwrap();
    assert_eq!(planet.ocean_offset, -3.0);
    let fog = planet.ground_fog.unwrap();
    assert_eq!((fog.textures.map.as_str(), fog.heights), (r"Data\Textures\Moon\clouds.dds", FogHeights { lowest: 0.5, highest: 1.5 }));
    let ocean = planet.ocean.unwrap();
    assert_eq!((ocean.material.as_str(), ocean.frozen), (r"Data\Textures\Moon\sea.mtl", true));
    let layer = planet.cloud_layer.unwrap();
    assert_eq!((layer.map.as_deref(), layer.height, layer.u_slide_speed), (Some(r"Data\Textures\Moon\clouds.dds"), 4.0, 0.0001));
    let clouds = planet.volume_clouds.unwrap();
    assert_eq!((clouds.property_map.as_str(), clouds.type_map.as_str()), (r"Data\Textures\Moon\clouds.dds", r"Data\Textures\Moon\s.dds"));
    assert_eq!((clouds.heights, clouds.u_offset, clouds.tint_gradient, clouds.dynamic), ([2.0, 9.0], 0.25, None, true));
    assert_eq!(clouds.wind, CloudWind { speed: 90.0, noise_ratio: 0.25 });
    assert_eq!(clouds.shape.lean, CloudLean { max_offset: 4.0, scale: -2.0, bias: 0.75 });
    assert_eq!((clouds.stencil.as_deref(), clouds.type_offset), (Some(r"Data\Textures\Moon\h.dds"), None));
    assert_eq!(clouds.sun_map, SunMap { weight: 8.0, darkest: 0.001, near: SunMapNear { enabled: true, steps: 3, length: 0.5, growth: 2.0 } });
    assert_eq!(clouds.shape_noise, CloudNoise { path: r"Data\Textures\Moon\s.dds".into(), range: [-0.5, 1.5], level_bias: -1.0 });
    assert_eq!((clouds.erosion_noise.range, clouds.erosion_noise.level_bias), ([0.0, 1.0], -2.0));

    // A map that does not change has no stencil. Files of a newer layout have the extinction in place of the scatter.
    let part = &mut json["data"]["volCloudParams"];
    part["Textures"]["TintGradientMap"] = "textures/moon/tint.dds".into();
    part["Animation"]["EnableDynamicGlobalPropertyMap"] = false.into();
    let first = clouds.scattering.coefficients().unwrap();
    // The shader has 4 octaves, and none is dimmed less than it is weakened.
    assert_eq!((clouds.scattering.drawn_octaves(), clouds.scattering.drawn_attenuation()), (4, 0.6));
    assert_eq!((clouds.scattering.air_octaves, &clouds.scattering.occlusion), (false, &CloudOcclusion { strength: 4.0, local: 0.25 }));
    let scattering = part["Scattering"].as_object_mut().unwrap();
    scattering.remove("Beta");
    // Most files do not have these two.
    scattering.remove("UseSunlightOctaveAttenuation");
    scattering.remove("Ao");
    scattering.insert("BetaEx".into(), json!([0.5, 1.0, 1.5]));
    let clouds = read(&json).unwrap().volume_clouds.unwrap();
    assert_eq!((clouds.tint_gradient.as_deref(), clouds.stencil), (Some(r"Data\Textures\Moon\tint.dds"), None));
    assert_eq!((clouds.scattering.air_octaves, &clouds.scattering.occlusion), (true, &CloudOcclusion { strength: 5.0, local: 0.5 }));
    let near = |got: glam::DVec3, wanted: [f64; 3]| assert!(got.abs_diff_eq(wanted.into(), 1e-6), "{got}");
    for coefficients in [first, clouds.scattering.coefficients().unwrap()] {
        near(coefficients[0], [0.4, 0.8, 1.2]);
        near(coefficients[1], [0.5, 1.0, 1.5]);
    }
    json["data"]["volCloudParams"]["Scattering"].as_object_mut().unwrap().remove("BetaEx");
    assert!(read(&json).unwrap().volume_clouds.unwrap().scattering.coefficients().unwrap_err().contains("Beta"));

    json["data"]["cloudParams"]["Textures"]["globalCloudsMap"] = "".into();
    let layer = read(&json).unwrap().cloud_layer.unwrap();
    assert_eq!((layer.map, layer.height), (None, 4.0));
}

/// The files have three layouts for the clouds in the air.
#[test]
fn the_clouds_in_the_air_have_an_extinction_and_an_albedo_in_each_layout() {
    let of = |change: fn(&mut Value)| {
        let mut part = volume_clouds();
        change(&mut part);
        let clouds = ale::volume_clouds(part).unwrap().unwrap();
        (clouds.in_air.coefficients(&clouds.scattering), clouds.in_air)
    };
    let near = |got: Result<(glam::DVec3, f64), String>, extinction: [f64; 3], albedo: f64| {
        let (first, second) = got.unwrap();
        assert!(first.abs_diff_eq(extinction.into(), 1e-6) && (second - albedo).abs() < 1e-6, "{first} {second}");
    };

    let (got, values) = of(|_| ());
    near(got, [0.4 * 0.5 / 0.7, 0.8 * 0.5 / 0.7, 1.2 * 0.5 / 0.7], 0.7);
    assert_eq!((values.bottom_scale, values.top_scale, values.cover, values.density), (0.5, 1.5, 0.8, 0.3));
    assert_eq!((values.density_spread, values.edge, values.patch_size), (0.05, 4.0, 2.0));

    let (got, _) = of(|part| {
        part["Scattering"].as_object_mut().unwrap().remove("Beta");
        part["Scattering"]["BetaEx"] = json!([0.5, 1.0, 1.5]);
    });
    near(got, [0.25, 0.5, 0.75], 0.7);

    // The older one: both factors are on the values that the clouds have.
    let (got, values) = of(|part| {
        let values = part["AtmosphereLuts"].as_object_mut().unwrap();
        values.remove("Albedo");
        values.remove("CloudPatchSize");
        values.insert("BetaExScale".into(), 0.8.into());
    });
    near(got, [0.4, 0.8, 1.2], 0.5);
    assert_eq!(values.patch_size, 1.0);

    let (got, _) = of(|part| {
        part["AtmosphereLuts"].as_object_mut().unwrap().remove("Albedo");
    });
    assert!(got.unwrap_err().contains("BetaExScale"));
}

#[test]
fn a_missing_or_bad_field_names_the_file_and_the_field() {
    let mut json = body_json();
    json["data"]["General"]["tSphere"].as_object_mut().unwrap().remove("fPlanetTerrainRadius");
    let error = message(read(&json));
    assert!(error.starts_with(FILE) && error.contains("missing field `fPlanetTerrainRadius`"), "{error}");

    let mut json = body_json();
    json["data"]["General"]["tSphere"]["fPlanetTerrainRadius"] = 0.0.into();
    assert_eq!(message(read(&json)), format!("{FILE}: fPlanetTerrainRadius is 0"));

    let mut json = body_json();
    json["data"]["General"]["bV5Planet"] = "eV6".into();
    let error = message(read(&json));
    assert!(error.starts_with(FILE) && error.contains("eV6"), "{error}");
}

#[test]
fn a_missing_image_or_material_names_the_file_that_asks_for_it() {
    let mut json = body_json();
    json["data"]["cloudParams"]["General"]["Enabled"] = true.into();
    assert_eq!(
        message(read(&json)),
        format!("{FILE}: globalCloudsMap names 'textures/moon/gone.tif', which is not in the game data"),
    );
    let mut json = body_json();
    json["data"]["General"]["tSphere"]["sMaterialTerrainPlanet"] = "".into();
    assert_eq!(message(read(&json)), format!("{FILE}: sMaterialTerrainPlanet names '', which is not in the game data"));
}

#[test]
fn a_bad_material_names_the_mtl() {
    let read = |surface: &str| message(find_planet(&with(body(&body_json()), surface).p4k, "moon1"));
    let file = r"Data\Textures\Moon\surface.mtl";
    assert_eq!(read(&SURFACE.replace("TexSlot4", "TexSlot5")), format!("{file}: no image in TexSlot4"));
    assert_eq!(read(&SURFACE.replace("Specular", "Other")), format!("{file}: no Specular"));
    assert_eq!(read(&SURFACE.replace(",0.05", "")), format!("{file}: Specular is '0.03,0.04'"));
}

#[test]
fn a_color_table_with_a_bad_shape_is_refused() {
    let cases = [
        (json!({}), "no levels"),
        (json!({ "mip1": [[[0, 0, 0, 0]]] }), "no mip0"),
        (json!({ "mip0": [[[0, 0, 0, 0], [0, 0, 0, 0]]] }), "mip0 is not square"),
        (json!({ "mip0": [[[0, 0, 0, 0]]], "mip1": [[[0, 0, 0, 0]]] }), "mip1 is 1 wide after a level of 1"),
    ];
    for (table, reason) in cases {
        let mut json = body_json();
        json["data"]["nearColorGlossLUT"] = table;
        assert_eq!(message(read(&json)), format!("{FILE}: nearColorGlossLUT: {reason}"));
    }
}

#[test]
fn a_cut_off_or_doubled_chunk_is_an_error_not_a_panic() {
    let text = body_json().to_string();
    let read = |ale: Vec<u8>| message(find_planet(&with(zip(&[("moon1.ale", ale)]), SURFACE).p4k, "moon1"));

    let mut cut = ale(&[(crch::PLANET, text.as_bytes())]);
    cut.pop();
    assert_eq!(read(cut.clone()), format!("{FILE}: the planet chunk ends after the file ({} bytes)", cut.len()));

    let twice = ale(&[(crch::PLANET, text.as_bytes()), (crch::PLANET, text.as_bytes())]);
    assert_eq!(read(twice), format!("{FILE}: more than one planet chunk"));
}

#[test]
fn an_id_without_a_body_is_an_error() {
    let archive = with(body(&body_json()), SURFACE);
    assert_eq!(message(find_planet(&archive.p4k, "moon9")), "moon9.socpak: not in the game data");
    // Containers with a file of that name that is not a body.
    for id in ["station", "plain"] {
        assert_eq!(message(find_planet(&archive.p4k, id)), format!(r"Data\System\Test\{id}.socpak: holds no planet data"));
    }
}

#[test]
fn an_id_of_two_bodies_is_an_error() {
    let archive = archive(&[
        (r"Data\System\A\moon1.socpak", body(&body_json())),
        (r"Data\System\B\moon1.socpak", body(&body_json())),
        (r"Data\Textures\Moon\surface.mtl", crate::test_xml::encode(SURFACE)),
        (r"Data\Textures\Moon\odd_splat_name.dds", vec![0]),
        (r"Data\Textures\Moon\s.dds", vec![0]),
        (r"Data\Textures\Moon\h.dds", vec![0]),
    ]);
    assert_eq!(
        message(find_planet(&archive.p4k, "moon1")),
        r"Data\System\A\moon1.socpak: the id 'moon1' is also the body of Data\System\B\moon1.socpak",
    );
}

/// Test copies and bodies of an older layout are in other directories.
#[test]
fn a_planet_outside_a_system_directory_is_not_a_body() {
    let outside = r"Data\System\Test\old\moon2.socpak";
    let container = zip(&[("moon2.ale", ale(&[(crch::PLANET, body_json().to_string().as_bytes())]))]);
    let archive = archive(&[(outside, container)]);
    assert!(all_planets(&archive.p4k).is_empty());
    assert_eq!(message(find_planet(&archive.p4k, "moon2")), format!("{outside}: not in the directory of a star system"));
}

/// The list leaves out what is not a body and keeps the broken one beside the good one.
#[test]
fn the_list_is_sorted_and_keeps_a_broken_body_as_an_error() {
    let mut broken = body_json();
    broken["data"].as_object_mut().unwrap().remove("atmoParams");
    let named = |name: &str, json: &Value| zip(&[(name, ale(&[(crch::PLANET, json.to_string().as_bytes())]))]);
    let archive = archive(&[
        (r"Data\System\B\moon1a.socpak", named("moon1a.ale", &body_json())),
        (r"Data\System\B\moon1.socpak", named("moon1.ale", &body_json())),
        (r"Data\System\A\zeta.socpak", named("zeta.ale", &broken)),
        (r"Data\System\A\garbage.socpak", b"not a zip".to_vec()),
        (r"Data\System\A\plain.socpak", zip(&[("plain.xml", b"<x/>".to_vec())])),
        (r"Data\Textures\Moon\surface.mtl", crate::test_xml::encode(SURFACE)),
        (r"Data\Textures\Moon\odd_splat_name.dds", vec![0]),
        (r"Data\Textures\Moon\s.dds", vec![0]),
        (r"Data\Textures\Moon\h.dds", vec![0]),
    ]);
    let list = all_planets(&archive.p4k);
    let rows: Vec<(&str, bool)> = list.iter().map(|entry| (entry.container.as_str(), entry.planet.is_ok())).collect();
    assert_eq!(rows, [
        (r"Data\System\A\garbage.socpak", false),
        (r"Data\System\A\zeta.socpak", false),
        (r"Data\System\B\moon1.socpak", true),
        (r"Data\System\B\moon1a.socpak", true),
    ]);
    for entry in list.iter().take(2) {
        let error = entry.planet.as_ref().unwrap_err().to_string();
        assert!(error.starts_with(&entry.container), "{error}");
    }
}

#[test]
fn an_export_reads_the_climate_of_a_rock_body_and_the_clouds_of_a_gas_giant() {
    use export::GroundSources::{self, Gas, Rock};
    let mut json = body_json();
    // Neither body has an object preset, so no other file is read.
    let p4k = &archive(&[]).p4k;
    let planet = read(&json).unwrap();
    let Rock { climate, levels } = GroundSources::of(p4k, &planet).unwrap() else { panic!("not a rock body") };
    assert_eq!((climate, levels.map(|level| level.size)), (planet.surface.climate_map.as_str(), [2, 1]));

    json["data"]["General"]["tSphere"]["bGasGiant"] = true.into();
    let refused = |json: &Value| GroundSources::of(p4k, &read(json).unwrap()).unwrap_err().to_string();
    let error = refused(&json);
    assert!(error.contains(r"Data\System\Test\moon1.socpak") && error.contains("volCloudParams"), "{error}");
    json["data"]["volCloudParams"] = volume_clouds();
    assert!(refused(&json).contains("TintGradientMap"));
    json["data"]["volCloudParams"]["Textures"]["TintGradientMap"] = "textures/moon/tint.tif".into();
    let planet = read(&json).unwrap();
    assert_eq!(GroundSources::of(p4k, &planet).unwrap(), Gas { clouds: r"Data\Textures\Moon\clouds.dds", tint: r"Data\Textures\Moon\tint.dds" });
}
