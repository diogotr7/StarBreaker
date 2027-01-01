//! The nodes against the formula of the game.

use std::f64::consts::PI;

use starbreaker_blend::node_tree::NodeTree;
use starbreaker_blend::PtrAlloc;

use super::SunGlow;
use crate::planet::tests::{Picture, Reader};
use crate::planet_air_inside::tests::{picture, AIR_INSIDE, RADIUS};
use crate::{AirInside, AirShell, Library};

/// The numbers of microTech, with a tint and a sun that reaches the limit close to the disc.
const GLOW: SunGlow = SunGlow { amount: 0.02, scale: 0.00126, g: 0.97, disc: 0.0164, sun: [3.0, 2.0, 2000.0], tint: [1.0, 0.5, 0.25] };

fn shell(glow: Option<SunGlow>) -> (Library, NodeTree) {
    let mut library = Library::default();
    let shell = AirShell { rayleigh: "//r.exr", mie: "//m.exr", light: "//l.exr", ground_radius: RADIUS, top: AIR_INSIDE.top, mie_g: 0.5, sun: AIR_INSIDE.sun };
    let tree = library.air_tree(&mut PtrAlloc::new(0x1000), &shell, Some(&AirInside { glow, ..AIR_INSIDE }), None);
    (library, tree)
}

/// The light of the inner side and that of the air alone, and what the air lets through. The camera is `height` ground radii over the
/// ground, with the sun straight up, and looks `angle` radians past it to the top of the air.
fn seen((library, tree): &(Library, NodeTree), height: f64, angle: f64, is_camera_ray: bool) -> [[f64; 3]; 3] {
    let (radius, sight) = (1.0 + height, [angle.sin(), 0.0, angle.cos()]);
    let up = radius * sight[2];
    let length = (up * up - radius * radius + AIR_INSIDE.top * AIR_INSIDE.top).sqrt() - up;
    let point = [sight[0] * length, 0.0, radius + sight[2] * length].map(|axis| axis * RADIUS);
    let air = picture();
    let pictures = ["Rayleigh Light Inside", "Mie Light Inside", "Many Light Inside"].map(|label| (label, &air));
    let reader = Reader {
        incoming: sight.map(|axis| -axis), view_distance: length * RADIUS, is_camera_ray, library: Some(library), ..Reader::of_body(tree, point, &pictures)
    };
    // What the emission of the inner side gets.
    let mix = reader.node("From Outside Or Inside");
    let (sum, _) = tree.source((mix, 2)).unwrap();
    let (emission, _) = tree.source((sum, 0)).unwrap();
    let group = reader.node("Air In Front");
    [reader.input(emission, 0), reader.output((group, 0)), reader.output((group, 1))]
}

#[test]
fn the_sky_has_the_glow_of_the_game() {
    let shell = shell(Some(GLOW));
    for height in [0.0001, 0.0005, 0.003] {
        for angle in [0.0165, 0.03, 0.07, 0.15, 0.25, 1.0, 2.0_f64] {
            let [light, air, through] = seen(&shell, height, angle, true);
            let (g, cosine) = (GLOW.g, angle.cos());
            let phase = 3.0 / (8.0 * PI) * (1.0 - g * g) / (2.0 + g * g) * (1.0 + cosine * cosine) / (1.0 + g * g - 2.0 * g * cosine).powf(1.5);
            let amount = GLOW.amount * (-height / GLOW.scale).exp() * phase;
            for channel in 0..3 {
                let wanted = air[channel] + (GLOW.sun[channel] * through[channel] * amount).min(128.0) * GLOW.tint[channel];
                // The nodes keep their constants in 32 bits. Close to the disc the base of the phase is only about 0.001, so that counts there.
                assert!((light[channel] - wanted).abs() < 2e-4 * wanted, "{height} {angle} {channel}: {}, not {wanted}", light[channel]);
            }
        }
    }
}

/// The light of a very strong sun stops at 128, before the tint.
#[test]
fn the_glow_has_the_limit_of_the_game() {
    let shell = shell(Some(SunGlow { sun: [1e9; 3], ..GLOW }));
    let [light, air, _] = seen(&shell, 0.0001, 0.03, true);
    for channel in 0..3 {
        assert!((light[channel] - air[channel] - 128.0 * GLOW.tint[channel]).abs() < 1e-6, "{light:?}");
    }
}

/// The disc has its own light: a glow on it would count the sun two times.
#[test]
fn the_disc_and_other_rays_have_no_glow() {
    let (with, without) = (shell(Some(GLOW)), shell(None));
    for (angle, is_camera_ray) in [(0.0, true), (0.0163, true), (0.0165, false), (0.3, false)] {
        assert_eq!(seen(&with, 0.0005, angle, is_camera_ray), seen(&without, 0.0005, angle, is_camera_ray), "{angle}");
    }
    let [light, air, _] = seen(&with, 0.0005, 0.0165, true);
    assert!(light[0] > air[0] * 1.5, "the edge of the disc: {light:?}, air {air:?}");
}
