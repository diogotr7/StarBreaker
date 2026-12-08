//! Static texture-slot matrices from authored engine TexMod blocks.
//!
//! Mirrors SEfResTexture::UpdateWithModifier's fixed rotations, fixed moves,
//! then authored rotation, tiling and offset. Animated or unknown modes have
//! no static value. Matrices are stored in engine row order.

use crate::mtl::{AuthoredBlock, AuthoredTexture};

type Matrix = [[f32; 4]; 4];
const IDENTITY: Matrix = [
    [1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0],
];

fn number(block: &AuthoredBlock, name: &str, absent: f32) -> Option<f32> {
    match block.attributes.iter().find(|a| a.name == name) {
        Some(a) => a.value.parse::<f32>().ok().filter(|v| v.is_finite()),
        None => Some(absent),
    }
}

fn multiply(a: Matrix, b: Matrix) -> Matrix {
    std::array::from_fn(|r| std::array::from_fn(|c| (0..4).map(|k| a[r][k] * b[k][c]).sum()))
}

fn translation(v: [f32; 3]) -> Matrix {
    let mut m = IDENTITY;
    m[3][..3].copy_from_slice(&v);
    m
}

/// The engine stores degrees in a wrapping unsigned 16-bit turn
/// (AngleMod, Degr2Word, Word2Degr in Cry_XOptimise.h).
fn angle(degrees: f32) -> Option<f32> {
    let turns = f64::from(degrees) * (65536.0 / 360.0);
    if turns < f64::from(i32::MIN) || turns > f64::from(i32::MAX) { return None }
    let wrapped = (turns as i32 & 65535) as f32 * (360.0 / 65536.0);
    let word = (wrapped / 360.0 * 65536.0) as u16;
    Some((f32::from(word) / 65536.0 * 360.0).to_radians())
}

fn rotate(mut matrix: Matrix, block: &AuthoredBlock, names: [&str; 3]) -> Option<Matrix> {
    for (axis, name) in names.into_iter().enumerate() {
        let degrees = number(block, name, 0.0)?;
        if degrees == 0.0 { continue }
        let (s, c) = angle(degrees)?.sin_cos();
        let mut r = IDENTITY;
        let (a, b) = ((axis + 1) % 3, (axis + 2) % 3);
        r[a][a] = c; r[b][b] = c; r[a][b] = -s; r[b][a] = s;
        matrix = multiply(matrix, r);
    }
    Some(matrix)
}

/// A missing slot or modifier has the engine's identity. A modifier with
/// time-dependent motion, generated coordinates, malformed or unknown data
/// has no static matrix; it must not inherit the vertex probe's identity.
pub fn texture_matrix(texture: Option<&AuthoredTexture>) -> Option<Vec<f32>> {
    let blocks: Vec<_> = texture.into_iter().flat_map(|t| &t.child_blocks).filter(|b| b.tag == "TexMod").collect();
    let block = match blocks.as_slice() {
        [] => return Some(IDENTITY.into_iter().flatten().collect()),
        [block] => *block,
        _ => return None,
    };
    if !block.children.is_empty() { return None }
    for a in &block.attributes {
        let known = matches!(a.name.as_str(), "TileU" | "TileV" | "OffsetU" | "OffsetV" | "RotateU" | "RotateV" | "RotateW"
            | "TexMod_RotateType" | "TexMod_TexGenType" | "TexMod_bTexGenProjected")
            || ['U', 'V', 'W'].into_iter().any(|axis| ["RotateRate", "RotatePhase", "RotateAmplitude", "RotateCenter"].into_iter().any(|suffix| a.name == format!("TexMod_{axis}{suffix}")))
            || ['U', 'V'].into_iter().any(|axis| ["OscillatorType", "OscillatorRate", "OscillatorPhase", "OscillatorAmplitude"].into_iter().any(|suffix| a.name == format!("TexMod_{axis}{suffix}")));
        if !known || number(block, &a.name, 0.0).is_none() { return None }
    }
    if number(block, "TexMod_TexGenType", 0.0)? != 0.0 || number(block, "TexMod_bTexGenProjected", 0.0)? != 0.0 { return None }
    let mut matrix = IDENTITY;
    let rotate_type = number(block, "TexMod_RotateType", 0.0)?;
    match rotate_type {
        0.0 => {},
        1.0 => {
            let center = ["TexMod_URotateCenter", "TexMod_VRotateCenter", "TexMod_WRotateCenter"].map(|n| number(block, n, 0.0));
            let center = [center[0]?, center[1]?, center[2]?];
            matrix = translation(center.map(|v| -v));
            matrix = rotate(matrix, block, ["TexMod_URotateAmplitude", "TexMod_VRotateAmplitude", "TexMod_WRotateAmplitude"])?;
            matrix = multiply(matrix, translation(center));
        },
        _ => return None,
    }
    let mut modified = rotate_type != 0.0;
    for (axis, name) in ["U", "V"].into_iter().enumerate() {
        match number(block, &format!("TexMod_{name}OscillatorType"), 0.0)? {
            0.0 => {},
            1.0 => { matrix[3][axis] = number(block, &format!("TexMod_{name}OscillatorRate"), 0.0)?; modified = true; },
            _ => return None,
        }
    }
    matrix = rotate(matrix, block, ["RotateU", "RotateV", "RotateW"])?;
    let mut authored = IDENTITY;
    for (axis, (tile, offset)) in [("TileU", "OffsetU"), ("TileV", "OffsetV")].into_iter().enumerate() {
        let tiling = number(block, tile, 1.0)?;
        // UpdateWithModifier treats authored zero tiling as one (fsel).
        authored[axis][axis] = if tiling == 0.0 { 1.0 } else { tiling };
        authored[3][axis] = number(block, offset, 0.0)?;
    }
    modified |= authored != IDENTITY;
    // isModified reads the quantized angle words, not the XML degrees.
    for name in ["RotateU", "RotateV", "RotateW"] {
        modified |= angle(number(block, name, 0.0)?)? != 0.0;
    }
    matrix = multiply(matrix, authored);
    if modified { for row in &mut matrix[..3] { row[3] = row[2]; } }
    matrix.iter().flatten().all(|v| v.is_finite()).then(|| matrix.into_iter().flatten().collect())
}
