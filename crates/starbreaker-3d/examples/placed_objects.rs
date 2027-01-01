//! The trees, rocks and large plants of an area of a body as a table, to compare them with other sources:
//! `placed_objects <Data.p4k> <body id> <x> <y> <z> <width in metres> [ground_cover]`. The place is a direction from the
//! centre of the body, in its own axes. With `ground_cover` the table has the grass and the small stones in their place.

use starbreaker_3d::planet::{Area, Ground, ObjectRules, find_planet};
use starbreaker_p4k::MappedP4k;

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let (place, ground_cover) = match &arguments[..] {
        [place @ .., layer] if layer == "ground_cover" => (place, true),
        place => (place, false),
    };
    let [archive, id, x, y, z, width] = place else {
        eprintln!("usage: placed_objects <Data.p4k> <body id> <x> <y> <z> <width in metres> [ground_cover]");
        std::process::exit(2);
    };
    let number = |text: &String| text.parse::<f64>().expect("a number");
    let p4k = MappedP4k::open(archive).unwrap();
    let planet = find_planet(&p4k, id).unwrap();
    let area = Area::new(&planet, [x, y, z].map(number), number(width), 100.0).unwrap();
    let (ground, rules) = (Ground::load(&p4k, &planet).unwrap(), ObjectRules::load(&p4k, &planet).unwrap());
    let start = std::time::Instant::now();
    let counts = if ground_cover { rules.count_ground_cover(&ground, &area) } else { rules.count(&ground, &area) };
    let counted = start.elapsed();
    let placed = if ground_cover { rules.place_ground_cover(&ground, &area) } else { rules.place(&ground, &area) };
    eprintln!("{counts:?}: counted in {counted:.1?}, placed in {:.1?}", start.elapsed() - counted);

    println!("geometry\tmaterial\tkind\tx\ty\tz\tqx\tqy\tqz\tqw\tsize\thumidity\ttemperature\tcover");
    for object in &placed.objects {
        let model = &placed.models[object.model as usize];
        let [humidity, temperature] = object.climate().expect("the rule of a v4 body gives a climate");
        let ([x, y, z], [qx, qy, qz, qw]) = (object.position.to_array(), object.rotation.to_array());
        println!(
            "{}\t{}\t{:?}\t{x:.4}\t{y:.4}\t{z:.4}\t{qx:.7}\t{qy:.7}\t{qz:.7}\t{qw:.7}\t{}\t{}\t{}\t{}",
            model.geometry, model.material.as_deref().unwrap_or(""), object.kind, object.size, humidity, temperature, model.cover.as_deref().unwrap_or(""),
        );
    }
}
