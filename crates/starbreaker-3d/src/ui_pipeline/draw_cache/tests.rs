//! Synthetic radar requests exercise key separation and concurrent cache fills.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Barrier;
use std::thread;

use super::*;

fn radar_key(
    disc_material: &str,
    disc: Option<[f32; 4]>,
    spokes: &[RadarSpokeInput],
    tape: Option<RadarHeadingTape<'_>>,
) -> DrawKey {
    DrawKey::Radar(RadarKey::new(
        (1, 1),
        11.0,
        RadarColours { tint: [0.5; 3], disc, sweep: None },
        disc_material,
        None,
        None,
        spokes,
        tape,
    ))
}

fn pixel(value: u8) -> Option<HologramImage> {
    Some(HologramImage { width: 1, height: 1, rgba: vec![value; 4] })
}

#[test]
fn radar_requests_with_changed_tape_spoke_or_disc_fill_distinct_images() {
    let cache = UiDrawCache::default();
    let spoke = RadarSpokeInput {
        anchor: [0.5, 0.5],
        length_frac: 0.3,
        width_frac: 0.1,
        rotation_deg: 0.0,
        colour: [0.9; 3],
        alpha: 0.6,
    };
    let tape = RadarHeadingTape {
        material_path: "synthetic/tape",
        uv_start: [0.0; 2],
        uv_size: [1.0; 2],
        fill_alpha: 0.8,
        list_rotation_deg: 9.0,
        list_entries: &[1, 2],
        cardinal_fill_alpha: None,
    };
    let disc = Some([0.4; 4]);
    let material = "synthetic/disc";
    let keys = [
        radar_key(material, disc, &[spoke], Some(tape)),
        radar_key(
            material,
            disc,
            &[spoke],
            Some(RadarHeadingTape { list_entries: &[2, 1], ..tape }),
        ),
        radar_key(
            material,
            disc,
            &[spoke],
            Some(RadarHeadingTape { cardinal_fill_alpha: Some(0.0), ..tape }),
        ),
        radar_key(material, disc, &[spoke], None),
        radar_key(
            material,
            disc,
            &[RadarSpokeInput { length_frac: 0.7, ..spoke }],
            Some(tape),
        ),
        radar_key(
            material,
            disc,
            &[RadarSpokeInput { rotation_deg: -0.0, ..spoke }],
            Some(tape),
        ),
        radar_key(material, Some([0.2; 4]), &[spoke], Some(tape)),
        radar_key("synthetic/alternate_disc", disc, &[spoke], Some(tape)),
    ];

    // Each fake draw returns a distinct bitmap so an alias exposes the wrong hit.
    for (index, key) in keys.into_iter().enumerate() {
        let value = index as u8;
        assert_eq!(cache.image(key, || pixel(value)).unwrap().rgba, vec![value; 4]);
    }
    assert_eq!(
        cache
            .image(radar_key(material, disc, &[spoke], Some(tape)), || panic!("radar redrawn"))
            .unwrap()
            .rgba,
        vec![0; 4],
    );
}

#[test]
fn equal_radar_requests_from_two_threads_fill_once() {
    let cache = UiDrawCache::default();
    let start = Barrier::new(2);
    let draws = AtomicUsize::new(0);
    let request = || {
        let key = radar_key("synthetic/disc", Some([0.4; 4]), &[], None);
        start.wait();
        cache
            .image(key, || {
                draws.fetch_add(1, Ordering::Relaxed);
                pixel(42)
            })
            .unwrap()
            .rgba
    };

    let (first, second) = thread::scope(|scope| {
        let first = scope.spawn(&request);
        let second = scope.spawn(&request);
        (first.join().unwrap(), second.join().unwrap())
    });
    assert_eq!(first, vec![42; 4]);
    assert_eq!(second, first);
    assert_eq!(draws.load(Ordering::Relaxed), 1);
}
