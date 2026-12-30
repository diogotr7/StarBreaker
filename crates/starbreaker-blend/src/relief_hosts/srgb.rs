//! Byte colours as Blender reads and writes the `color` of a `BYTE_COLOR` attribute: stored as sRGB,
//! seen as linear floats. [`from_bytes`] and [`to_bytes`].
//!
//! Blender writes with an approximation of the power 1/2.4 (`math_color.cc`,
//! `linearrgb_to_srgb_v4_simd`), so the real power gives another byte now and then. The approximation
//! starts from the `rsqrtps` instruction, whose last bits depend on the maker of the processor: the
//! bytes are those of a Blender on the same machine.

/// `srgb_to_linearrgb_uchar4`.
pub(crate) fn from_bytes([r, g, b, a]: [u8; 4]) -> [f32; 4] {
    let linear = |byte: u8| {
        let c = f32::from(byte) * (1.0 / 255.0);
        if c < 0.04045 { c * (1.0 / 12.92) } else { ((c + 0.055) * (1.0 / 1.055)).powf(2.4) }
    };
    [linear(r), linear(g), linear(b), f32::from(a) * (1.0 / 255.0)]
}

/// `linearrgb_to_srgb_uchar4`.
pub(crate) fn to_bytes([r, g, b, a]: [f32; 4]) -> [u8; 4] {
    [byte(srgb(r)), byte(srgb(g)), byte(srgb(b)), byte(a)]
}

/// `unit_float_to_uchar_clamp`.
fn byte(c: f32) -> u8 {
    if c <= 0.0 {
        0
    } else if c > 1.0 - 0.5 / 255.0 {
        255
    } else {
        (255.0 * c + 0.5) as u8
    }
}

fn srgb(c: f32) -> f32 {
    if c < 0.0031308 { (c * 12.92).max(0.0) } else { 1.055 * power_5_12(c) + -0.055 }
}

/// `_bli_math_fastpow512`: about `c` to the power 1/2.4.
fn power_5_12(c: f32) -> f32 {
    // `_bli_math_fastpow`: a first guess of the power 2/3 from the bits of the float.
    let guess = (c * f32::from_bits(0x5eb5_04f3)).to_bits() as i32 as f32 * f32::from_bits(0x3f2a_aaab);
    let guess = f32::from_bits(guess.round_ties_even() as i32 as u32);
    let over = c * guess;
    let under = c * c * inverse_root(guess);
    let mean = (1.0 / (3.0 * 0.629_960_524_947_437) * 0.999_852) * (over + under);
    let mean = mean * inverse_root(mean);
    mean * inverse_root(mean)
}

/// `_bli_math_rsqrt`.
#[cfg(target_arch = "x86_64")]
fn inverse_root(c: f32) -> f32 {
    use std::arch::x86_64::{_mm_cvtss_f32, _mm_rsqrt_ss, _mm_set_ss};
    // SAFETY: SSE is a part of every x86-64 processor.
    #[allow(unused_unsafe)]
    let r = unsafe { _mm_cvtss_f32(_mm_rsqrt_ss(_mm_set_ss(c))) };
    1.5 * r + c * -0.5 * r * (r * r)
}

#[cfg(not(target_arch = "x86_64"))]
fn inverse_root(c: f32) -> f32 {
    1.0 / c.sqrt()
}
