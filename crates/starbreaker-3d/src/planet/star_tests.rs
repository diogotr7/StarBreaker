//! Reads made-up star materials. No game data; the live test is `tests/planet_export.rs`.

use super::star::{StarImage, light_factor};
use super::tests::archive;
use crate::mtl::{SubMaterial, parse_mtl};

const PLAIN: &str = r#"<Material MtlFlags="32768" Shader="Illum" StringGenMask="" Diffuse="1,0.5,0.25"><Textures/></Material>"#;
const NOISE: &str = r#"<Material MtlFlags="32768" Shader="Illum" StringGenMask="" Diffuse="1,1,1"><Textures>
    <Texture Map="TexSlot1" File="stars/noise.tif">
        <TexMod TileU="6" TileV="4" OffsetU="0.25" TexMod_UOscillatorType="2" TexMod_UOscillatorRate="0.5" TexMod_UOscillatorAmplitude="0.5"/>
    </Texture>
</Textures></Material>"#;

fn material(text: &str) -> SubMaterial {
    parse_mtl(&crate::test_xml::encode(text)).unwrap().materials.remove(0)
}

#[test]
fn a_star_with_an_image_gives_two_times_the_light() {
    assert_eq!(light_factor(&material(PLAIN)), Ok(1.0));
    assert_eq!(light_factor(&material(NOISE)), Ok(2.0));
}

#[test]
fn a_material_that_no_frame_shows_is_an_error() {
    for (from, to, reason) in [
        ("32768", "0", "linked glow"),
        ("Illum", "HardSurface", "HardSurface"),
        (r#"StringGenMask="""#, r#"StringGenMask="%DECAL""#, "%DECAL"),
        ("Diffuse", r#"Glow="0.5" Diffuse"#, "Glow"),
        ("TexSlot1", "TexSlot2", "TexSlot2"),
    ] {
        let error = light_factor(&material(&NOISE.replace(from, to))).unwrap_err();
        assert!(error.contains(reason) && error.contains("not known"), "{error}");
    }
}

#[test]
fn the_image_stands_as_at_the_start_of_the_game_time() {
    let archive = archive(&[(r"Data\stars\noise.dds", vec![0])]);
    let read = |text: &str| StarImage::of(&archive.p4k, "star.mtl", &material(text));
    assert_eq!(read(PLAIN).unwrap(), None);
    let image = read(NOISE).unwrap().unwrap();
    assert_eq!((image.path.as_str(), image.moves), (r"Data\stars\noise.dds", true));
    assert_eq!(image.matrix, [[6.0, 0.0], [0.0, 4.0], [0.25, 0.0]]);
    let still = read(&NOISE.replace("TexMod_UOscillatorType=\"2\"", "")).unwrap().unwrap();
    assert!(!still.moves && still.matrix == image.matrix);
    assert!(read(&NOISE.replace("noise.tif", "gone.tif")).unwrap_err().to_string().contains("gone.tif"));
}
