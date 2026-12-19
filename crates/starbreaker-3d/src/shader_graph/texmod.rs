//! Texture-slot matrices from authored engine TexMod blocks.
//!
//! [`texture_matrix_in_time`] gives each cell as an expression of the game
//! time ([`TimeExpr`], WOR-1111); [`texture_matrix`] the static matrix. Both
//! mirror the engine: `CShaderResources::CreateModifiers`
//! first normalizes the modes (an out-of-range mode, and a move mode whose
//! rate or amplitude is 0, is "no change"), then
//! `SEfResTexture::UpdateWithModifier` builds the matrix: the rotation mode,
//! the move of each axis, then authored rotation, tiling and offset. A mode
//! whose value is the same at every time (a fixed mode, or an animated mode
//! whose time term is 0) has a static matrix. One that moves with the real
//! time has cells that read the time (the graph reads them from its `time`
//! input); a jitter (a random offset each period), generated coordinates
//! and malformed data have no matrix: the error names the cause, and the
//! refusal of a graph that reads the matrix carries it. Matrices are stored
//! in engine row order.

use std::f32::consts::PI;

use starbreaker_shadergraph::fold::ScalarOp;
use starbreaker_shadergraph::time::TimeExpr;

use crate::mtl::{AuthoredBlock, AuthoredTexture};

type Matrix = [[TimeExpr; 4]; 4];

fn identity() -> Matrix {
    std::array::from_fn(|r| std::array::from_fn(|c| TimeExpr::from(if r == c { 1.0 } else { 0.0 })))
}

/// `ETexModMoveType` (IShader.h), by number; `ETMM_Max` is 7.
const MOVE_NAMES: [&str; 7] = ["no change", "fixed", "constant", "jitter", "pan", "stretch", "stretch repeat"];
/// `ETexModRotateType` (IShader.h), by number; `ETMR_Max` is 4.
const ROTATE_NAMES: [&str; 4] = ["no change", "fixed", "constant", "oscillated"];
/// `ETexGenType` (IShader.h): 0 is the mesh stream, `ETG_Max` is 3.
const TEXGEN_MAX: u8 = 3;

fn number(block: &AuthoredBlock, name: &str, absent: f32) -> Result<f32, String> {
    match block.attributes.iter().find(|a| a.name == name) {
        Some(a) => a.value.parse::<f32>().ok().filter(|v| v.is_finite()).ok_or_else(|| format!("{name} is not a number ({:?})", a.value)),
        None => Ok(absent),
    }
}

/// A mode: the engine reads it as a `uint8` (`SetTexModFromXml`).
fn mode(block: &AuthoredBlock, name: &str) -> Result<u8, String> {
    let v = number(block, name, 0.0)?;
    if v.fract() != 0.0 || !(0.0..=255.0).contains(&v) { return Err(format!("{name} is not a mode number ({v})")) }
    Ok(v as u8)
}

fn multiply(a: &Matrix, b: &Matrix) -> Matrix {
    std::array::from_fn(|r| std::array::from_fn(|c| {
        (0..4).map(|k| a[r][k].clone() * b[k][c].clone()).fold(TimeExpr::from(-0.0), |sum, term| sum + term)
    }))
}

fn translation(v: [f32; 3]) -> Matrix {
    let mut m = identity();
    for (i, x) in v.into_iter().enumerate() { m[3][i] = x.into() }
    m
}

fn sin(x: TimeExpr) -> TimeExpr { TimeExpr::op(ScalarOp::Sin, vec![x]) }
fn fract(x: TimeExpr) -> TimeExpr { TimeExpr::op(ScalarOp::Fract, vec![x]) }

/// The time in seconds times `rate`.
fn time_times(rate: f32) -> TimeExpr { TimeExpr::Time * rate.into() }

/// The engine stores degrees in a wrapping unsigned 16-bit turn
/// (AngleMod, Degr2Word, Word2Degr in Cry_XOptimise.h): the degrees that
/// the engine reads back.
fn degrees(degrees: f32) -> Result<f32, String> {
    let turns = f64::from(degrees) * (65536.0 / 360.0);
    if turns < f64::from(i32::MIN) || turns > f64::from(i32::MAX) { return Err(format!("the angle {degrees} is out of range")) }
    let wrapped = (turns as i32 & 65535) as f32 * (360.0 / 65536.0);
    let word = (wrapped / 360.0 * 65536.0) as u16;
    Ok(f32::from(word) / 65536.0 * 360.0)
}

/// `Matrix33::CreateRotation{X,Y,Z}(radians)` for each non-zero angle, in
/// axis order. `transposed`: the engine's `ETMR_Constant` multiplies the
/// transposed rotation.
fn rotate(mut matrix: Matrix, radians: [TimeExpr; 3], transposed: bool) -> Matrix {
    for (axis, angle) in radians.into_iter().enumerate() {
        // The engine skips an angle of 0 (`if (fxAmp)`); a rotation by 0 is
        // the identity, so an angle that moves through 0 needs no test.
        if angle.constant() == Some(0.0) { continue }
        let c = TimeExpr::op(ScalarOp::Cos, vec![angle.clone()]);
        let s = sin(angle);
        let s = if transposed { -s } else { s };
        let mut r = identity();
        let (a, b) = ((axis + 1) % 3, (axis + 2) % 3);
        r[a][a] = c.clone(); r[b][b] = c; r[a][b] = -s.clone(); r[b][a] = s;
        matrix = multiply(&matrix, &r);
    }
    matrix
}

fn three(values: [Result<f32, String>; 3]) -> Result<[f32; 3], String> {
    let [u, v, w] = values;
    Ok([u?, v?, w?])
}

fn axes(block: &AuthoredBlock, suffix: &str) -> Result<[f32; 3], String> {
    three(["U", "V", "W"].map(|axis| number(block, &format!("TexMod_{axis}{suffix}"), 0.0)))
}

/// The quantized degrees of each axis of an angle attribute.
fn angles(block: &AuthoredBlock, suffix: &str) -> Result<[f32; 3], String> {
    three(axes(block, suffix)?.map(degrees))
}

fn animated(slot: &str, attribute: &str, value: u8, name: &str) -> String {
    format!(
        "the texture matrix of {slot} animates with time: {attribute} {value} ({name}), which the engine moves \
         with the real time each frame (SEfResTexture::UpdateWithModifier)"
    )
}

/// The rotation of the `TexMod_RotateType` mode `kind` (1 to 3).
fn rotation(block: &AuthoredBlock, kind: u8) -> Result<Matrix, String> {
    let center = axes(block, "RotateCenter")?;
    let amplitude = angles(block, "RotateAmplitude")?;
    let rotated: [TimeExpr; 3] = match kind {
        1 => amplitude.map(|a| a.to_radians().into()),
        // ETMR_Constant: fTime *= 1000; Word2Degr(amplitude) * fTime * PI /
        // 180 + Word2Degr(phase): the phase is added as radians.
        2 => {
            let phase = angles(block, "RotatePhase")?;
            std::array::from_fn(|i| time_times(1000.0 * amplitude[i] * PI / 180.0) + phase[i].into())
        }
        // ETMR_Oscillated: S = fTime * Word2Degr(rate); d = Word2Degr(amplitude)
        // * sin(2 PI ((S - floor(S)) + Word2Degr(phase))), used as radians.
        _ => {
            let (rate, phase) = (angles(block, "RotateRate")?, angles(block, "RotatePhase")?);
            std::array::from_fn(|i| {
                let turn = fract(time_times(rate[i])) + phase[i].into();
                TimeExpr::from(amplitude[i]) * sin(TimeExpr::from(2.0 * PI) * turn)
            })
        }
    };
    let matrix = rotate(translation(center.map(|v| -v)), rotated, kind == 2);
    Ok(multiply(&matrix, &translation(center)))
}

/// The value that the move mode `kind` (normalized, not 0) of one axis
/// writes into the matrix, and whether it is the scale of the axis (stretch)
/// or its offset; `Err` for jitter, a random offset that the engine picks
/// each period (`cry_random`), which no expression of the time gives.
fn movement(kind: u8, rate: f32, amplitude: f32, phase: f32) -> Result<(TimeExpr, bool), ()> {
    // Su = fRealTime * m_OscRate; the wave is sin(k * PI * frac(Su) + 2 PI phase).
    let wave = |k: f32| {
        let x = TimeExpr::from(k * PI) * fract(time_times(rate)) + (2.0 * PI * phase).into();
        TimeExpr::from(amplitude) * sin(x)
    };
    Ok(match kind {
        1 => (rate.into(), false),
        2 => (TimeExpr::from(amplitude) * time_times(rate), false),
        // With no amplitude the jitter is always 0 (cry_random(0, 0)).
        3 if amplitude == 0.0 => (0.0.into(), false),
        3 => return Err(()),
        4 => (wave(2.0), false),
        5 => (TimeExpr::from(1.0) + wave(2.0), true),
        _ => (TimeExpr::from(1.0) + wave(0.5), true),
    })
}

/// The static matrix of a texture slot, or why it has none. A missing slot
/// or modifier has the engine's identity. A modifier that moves with time,
/// generated coordinates, malformed or unknown data has no static matrix;
/// it must not inherit the vertex probe's identity.
pub fn texture_matrix(texture: Option<&AuthoredTexture>) -> Result<Vec<f32>, String> {
    let (matrix, animated) = texture_matrix_in_time(texture)?;
    if let Some(why) = animated { return Err(why) }
    Ok(matrix.iter().map(|cell| cell.constant().expect("a matrix that does not animate is constant")).collect())
}

/// The matrix of a texture slot as an expression of the time (WOR-1111),
/// and, if a mode moves it with time, why it has no static value (the
/// cells that do not move are constants). `Err`: no matrix, for generated
/// coordinates, a jitter (a random offset), and malformed data.
pub fn texture_matrix_in_time(texture: Option<&AuthoredTexture>) -> Result<(Vec<TimeExpr>, Option<String>), String> {
    let blocks: Vec<_> = texture.into_iter().flat_map(|t| &t.child_blocks).filter(|b| b.tag == "TexMod").collect();
    let slot = texture.map_or("", |t| t.slot.as_str());
    let malformed = |why: String| format!("the texture matrix of {slot} has no static value: its TexMod is malformed ({why})");
    let block = match blocks.as_slice() {
        [] => return Ok((identity().into_iter().flatten().collect(), None)),
        [block] => *block,
        _ => return Err(malformed(format!("{} TexMod blocks", blocks.len()))),
    };
    if !block.children.is_empty() { return Err(malformed("child elements".into())) }
    for a in &block.attributes {
        let known = matches!(a.name.as_str(), "TileU" | "TileV" | "OffsetU" | "OffsetV" | "RotateU" | "RotateV" | "RotateW"
            | "TexMod_RotateType" | "TexMod_TexGenType" | "TexMod_bTexGenProjected")
            || ['U', 'V', 'W'].into_iter().any(|axis| ["RotateRate", "RotatePhase", "RotateAmplitude", "RotateCenter"].into_iter().any(|suffix| a.name == format!("TexMod_{axis}{suffix}")))
            || ['U', 'V'].into_iter().any(|axis| ["OscillatorType", "OscillatorRate", "OscillatorPhase", "OscillatorAmplitude"].into_iter().any(|suffix| a.name == format!("TexMod_{axis}{suffix}")));
        if !known { return Err(malformed(format!("unknown attribute {}", a.name))) }
        number(block, &a.name, 0.0).map_err(malformed)?;
    }
    // CreateModifiers: a type at or past its Max is the default.
    let texgen = mode(block, "TexMod_TexGenType").map_err(malformed)?;
    if texgen != 0 && texgen < TEXGEN_MAX || number(block, "TexMod_bTexGenProjected", 0.0).map_err(malformed)? != 0.0 {
        return Err(format!("the texture matrix of {slot} has no static value: its TexMod generates the coordinates (TexMod_TexGenType {texgen}) from the object or the camera"));
    }
    let mut rotate_type = mode(block, "TexMod_RotateType").map_err(malformed)?;
    if rotate_type as usize >= ROTATE_NAMES.len() { rotate_type = 0 }
    let mut moves = [(0u8, 0.0, 0.0, 0.0); 2];
    for (axis, name) in ["U", "V"].into_iter().enumerate() {
        let mut kind = mode(block, &format!("TexMod_{name}OscillatorType")).map_err(malformed)?;
        let rate = number(block, &format!("TexMod_{name}OscillatorRate"), 0.0).map_err(malformed)?;
        let amplitude = number(block, &format!("TexMod_{name}OscillatorAmplitude"), 0.0).map_err(malformed)?;
        let phase = number(block, &format!("TexMod_{name}OscillatorPhase"), 0.0).map_err(malformed)?;
        // CreateModifiers: fixed with no rate, and constant, pan, stretch
        // and stretch repeat with no rate or no amplitude, are no change.
        let still = match kind {
            1 => rate == 0.0,
            2 | 4 | 5 | 6 => rate == 0.0 || amplitude == 0.0,
            _ => false,
        };
        if kind as usize >= MOVE_NAMES.len() || still { kind = 0 }
        moves[axis] = (kind, rate, amplitude, phase);
    }
    let mut animated_by = None;
    let mut matrix = match rotate_type {
        0 => identity(),
        kind => rotation(block, kind).map_err(malformed)?,
    };
    if rotate_type != 0 && matrix.iter().flatten().any(|c| c.constant().is_none()) {
        animated_by = Some(animated(slot, "TexMod_RotateType", rotate_type, ROTATE_NAMES[rotate_type as usize]));
    }
    for (axis, (kind, rate, amplitude, phase)) in moves.into_iter().enumerate() {
        if kind == 0 { continue }
        let attribute = format!("TexMod_{}OscillatorType", ["U", "V"][axis]);
        let why = animated(slot, &attribute, kind, MOVE_NAMES[kind as usize]);
        let random = || format!(
            "the texture matrix of {slot} moves by a random offset: {attribute} {kind} ({}), which the engine \
             picks with cry_random each period (SEfResTexture::UpdateWithModifier)", MOVE_NAMES[kind as usize]
        );
        let (value, scale) = movement(kind, rate, amplitude, phase).map_err(|()| random())?;
        if value.constant().is_none() { animated_by.get_or_insert(why); }
        // The move writes its cell; it replaces what the rotation put there.
        if scale { matrix[axis][axis] = value } else { matrix[3][axis] = value }
    }
    let rotations = three(["RotateU", "RotateV", "RotateW"].map(|name| number(block, name, 0.0).and_then(degrees))).map_err(malformed)?;
    let mut authored = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0f32]];
    for (axis, (tile, offset)) in [("TileU", "OffsetU"), ("TileV", "OffsetV")].into_iter().enumerate() {
        let tiling = number(block, tile, 1.0).map_err(malformed)?;
        // UpdateWithModifier treats authored zero tiling as one (fsel).
        authored[axis][axis] = if tiling == 0.0 { 1.0 } else { tiling };
        authored[3][axis] = number(block, offset, 0.0).map_err(malformed)?;
    }
    // isModified reads the normalized modes and the quantized angle words,
    // not the XML degrees.
    let authored_identity = authored.iter().enumerate().all(|(r, row)| row.iter().enumerate().all(|(c, v)| *v == if r == c { 1.0 } else { 0.0 }));
    let modified = rotate_type != 0 || moves.iter().any(|m| m.0 != 0) || !authored_identity || rotations != [0.0; 3];
    matrix = rotate(matrix, rotations.map(|r| r.to_radians().into()), false);
    matrix = multiply(&matrix, &authored.map(|row| row.map(TimeExpr::from)));
    if modified { for row in &mut matrix[..3] { row[3] = row[2].clone(); } }
    // Every constant, also inside a cell that moves with the time: an
    // authored amplitude or rate that is not finite would reach the graph
    // (WOR-1111 review).
    fn finite(e: &TimeExpr) -> bool {
        match e {
            TimeExpr::Const(v) => v.is_finite(),
            TimeExpr::Time => true,
            TimeExpr::Op(_, args) => args.iter().all(finite),
        }
    }
    if !matrix.iter().flatten().all(finite) { return Err(malformed("a value that is not finite".into())) }
    Ok((matrix.into_iter().flatten().collect(), animated_by))
}
