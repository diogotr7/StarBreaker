//! Audit authored TileU/TileV scalars in every material of an explicit P4K.
//! Writes malformed rows as JSON lines and coverage/error totals to stderr.

use starbreaker_3d::mtl::parse_mtl;
use starbreaker_p4k::MappedP4k;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args().nth(1).ok_or("usage: shader_detail_tiling <Data.p4k>")?;
    let p4k = MappedP4k::open(&path)?;
    let (mut files, mut materials, mut scalars, mut malformed, mut errors) = (0, 0, 0, 0, 0);
    for entry in p4k.entries().iter().filter(|e| e.name.to_ascii_lowercase().ends_with(".mtl")) {
        files += 1;
        let bytes = p4k.read(entry)?;
        let mtl = match parse_mtl(&bytes) {
            Ok(mtl) => mtl,
            Err(error) => {
                errors += 1;
                println!("{}", serde_json::json!({"path":entry.name,"parse_error":error.to_string()}));
                continue;
            }
        };
        for (index, sub) in mtl.materials.iter().enumerate() {
            materials += 1;
            for texture in &sub.authored_textures {
                for modifier in texture.child_blocks.iter().filter(|b| b.tag == "TexMod") {
                    for attribute in modifier.attributes.iter().filter(|a| matches!(a.name.as_str(), "TileU" | "TileV")) {
                        scalars += 1;
                        if attribute.value.trim().parse::<f32>().ok().is_some_and(f32::is_finite) {
                            continue;
                        }
                        malformed += 1;
                        println!("{}", serde_json::json!({
                            "path":entry.name,"index":index,"submaterial":sub.name,"family":sub.shader,
                            "slot":texture.slot,"attribute":attribute.name,"value":attribute.value,
                        }));
                    }
                }
            }
        }
    }
    eprintln!("{}", serde_json::json!({
        "files":files,"materials":materials,"authored_scalars":scalars,
        "malformed_scalars":malformed,"parse_errors":errors,
    }));
    Ok(())
}
