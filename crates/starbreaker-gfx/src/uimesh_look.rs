//! The game's `UIMesh` pixel equation for one flat radar part, and the linear
//! premultiplied plane the radar parts are composed in (WOR-2028).
//!
//! - [`UiMeshLook`]: one `UIMesh` material's values (linear `Glow`, `Diffuse`,
//!   `Opacity` and the view-angle PublicParams `InnerAngle`/`OuterAngle`/
//!   `Gradient`/`InnerAlpha`/`OuterAlpha`/`OuterColor`). [`UiMeshLook::shade`]
//!   gives the straight LINEAR colour and the coverage of one texel, as
//!   `UIMesh.cfxb` `ComputeInnerOuterBlend` / `ComputeColor` / `ComputeAlpha` do
//!   (the ordinary path: no boundary area, no pulse, no object tint).
//! - [`LinearPlane`]: a float plane of premultiplied linear colour `P` and
//!   coverage `A`. [`LinearPlane::over`] adds one layer as the shader's alpha
//!   pass + colour pass do (`P = C·a + P·(1−a)`, `A = a + A·(1−a)`).
//!   [`LinearPlane::into_rgba`] hands the plane off ONCE as straight sRGB colour
//!   (`sRGB(P/A)`) with linear alpha — what the canvas blit reads.
//!
//! The brightness gain is the shader's factor
//! `MatEmissiveColor.a + instance glow × GetPerInstanceGlowFactor()`. A
//! RenderDoc replay of the radar draws (WOR-2210, LIVE 4.10.201, DRAK Cutter
//! Scout) reads `MatEmissiveColor.a = 400 × Glow²` (`MaterialGlowToLinearGlow`)
//! for every radar material, and `GetPerInstanceGlowFactor()` = 0, so the gain
//! is `400 × Glow²` ([`UiMeshLook::emissive`]).

/// One `UIMesh` material's shading values (see the module docs).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UiMeshLook {
    /// The colour gain: the shader's `MatEmissiveColor.a`, which the engine
    /// fills from the material `Glow` as `400 × Glow²` (module docs).
    pub emissive: f32,
    /// Material `Diffuse` (`MatDifColor.rgb`), linear.
    pub diffuse: [f32; 3],
    /// Material `Opacity` (`MatDifColor.a`).
    pub opacity: f32,
    pub inner_angle: f32,
    pub outer_angle: f32,
    pub gradient: f32,
    pub inner_alpha: f32,
    pub outer_alpha: f32,
    /// `OuterColor`, linear.
    pub outer_color: [f32; 3],
}

impl UiMeshLook {
    /// The identity look: `texel × vertex colour`, coverage `texel.a × vertex
    /// alpha` (the inner/outer blend is always 0). For callers and tests with no
    /// material.
    pub const IDENTITY: UiMeshLook = UiMeshLook {
        emissive: 1.0,
        diffuse: [1.0; 3],
        opacity: 1.0,
        inner_angle: 1.0,
        outer_angle: 2.0,
        gradient: 1.0,
        inner_alpha: 1.0,
        outer_alpha: 1.0,
        outer_color: [1.0; 3],
    };

    /// `ComputeInnerOuterBlend`: 0 face-on, toward 1 at grazing view.
    pub fn inner_outer_blend(&self, n_dot_v: f32) -> f32 {
        let span = self.outer_angle - self.inner_angle;
        if span == 0.0 || self.gradient == 0.0 {
            return 0.0;
        }
        ((1.0 - n_dot_v.abs() - self.inner_angle) / span).clamp(0.0, 1.0).powf(1.0 / self.gradient)
    }

    /// Straight linear colour and coverage of one texel. `texel`: linear RGBA;
    /// `vertex`: the node's linear colour (rgb) and alpha; `t`: the
    /// [`inner_outer_blend`](Self::inner_outer_blend) of the view.
    pub fn shade(&self, texel: [f32; 4], vertex: [f32; 4], t: f32) -> ([f32; 3], f32) {
        let mut c = [0.0; 3];
        for i in 0..3 {
            let inner = (self.diffuse[i] * texel[i]).max(0.0).sqrt();
            let outer = self.outer_color[i].max(0.0).sqrt();
            let d = inner + (outer - inner) * t;
            c[i] = d * d * self.emissive * vertex[i];
        }
        let blend = (self.inner_alpha * self.inner_alpha
            + (self.outer_alpha * self.outer_alpha - self.inner_alpha * self.inner_alpha) * t)
            .clamp(0.0, 1.0)
            .sqrt();
        (c, blend * vertex[3] * texel[3] * self.opacity)
    }
}

/// sRGB-encoded `0..=1` → linear.
pub fn srgb_to_linear(x: f32) -> f32 {
    if x <= 0.040_45 { x / 12.92 } else { ((x + 0.055) / 1.055).powf(2.4) }
}

/// Linear `0..=1` → sRGB-encoded.
pub fn linear_to_srgb(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    if x <= 0.003_130_8 { x * 12.92 } else { 1.055 * x.powf(1.0 / 2.4) - 0.055 }
}

/// Premultiplied linear colour + coverage, one `[P.r, P.g, P.b, A]` per pixel.
pub struct LinearPlane {
    width: u32,
    height: u32,
    px: Vec<[f32; 4]>,
}

impl LinearPlane {
    pub fn new(width: u32, height: u32) -> Self {
        Self { width, height, px: vec![[0.0; 4]; (width as usize) * (height as usize)] }
    }

    /// Composite straight linear colour `c` at coverage `a` over pixel `(x, y)`.
    pub fn over(&mut self, x: i32, y: i32, c: [f32; 3], a: f32) {
        if x < 0 || y < 0 || x as u32 >= self.width || y as u32 >= self.height || a <= 0.0 {
            return;
        }
        let a = a.min(1.0);
        let p = &mut self.px[y as usize * self.width as usize + x as usize];
        for i in 0..3 {
            p[i] = c[i] * a + p[i] * (1.0 - a);
        }
        p[3] = a + p[3] * (1.0 - a);
    }

    /// The pixel's premultiplied linear `[P.r, P.g, P.b, A]`.
    pub fn get(&self, x: u32, y: u32) -> [f32; 4] {
        self.px[y as usize * self.width as usize + x as usize]
    }

    /// Hand off as straight sRGB colour with linear alpha (8-bit).
    pub fn into_rgba(self) -> image::RgbaImage {
        let mut out = image::RgbaImage::new(self.width, self.height);
        for (o, p) in out.pixels_mut().zip(self.px) {
            if p[3] <= 0.0 {
                continue;
            }
            let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
            o.0 = [
                q(linear_to_srgb(p[0] / p[3])),
                q(linear_to_srgb(p[1] / p[3])),
                q(linear_to_srgb(p[2] / p[3])),
                q(p[3]),
            ];
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The radar disc material's values (`ui_r_radarmapscreen_radial_grid.mtl`,
    /// LIVE): the view-angle terms as the shader reads them.
    const GRID: UiMeshLook = UiMeshLook {
        emissive: 0.13,
        diffuse: [1.0; 3],
        opacity: 1.0,
        inner_angle: 0.0,
        outer_angle: 1.0,
        gradient: 1.0,
        inner_alpha: 0.5,
        outer_alpha: 1.0,
        outer_color: [0.799_102_84; 3],
    };

    #[test]
    fn shade_matches_the_uimesh_equation() {
        // |N·V| = 0.6 → t = 0.4.
        let t = GRID.inner_outer_blend(0.6);
        assert!((t - 0.4).abs() < 1e-6);
        let (c, a) = GRID.shade([0.49, 0.49, 0.49, 0.49], [1.0, 1.0, 1.0, 1.0], t);
        let d = 0.49f32.sqrt() + (0.799_102_84f32.sqrt() - 0.49f32.sqrt()) * 0.4;
        assert!((c[0] - d * d * 0.13).abs() < 1e-6, "colour {c:?}");
        let blend = (0.25f32 + (1.0 - 0.25) * 0.4).sqrt();
        assert!((a - 0.49 * blend).abs() < 1e-6, "coverage {a}");
        // A zero-alpha texel stays transparent even though OuterColor brightens.
        assert_eq!(GRID.shade([0.0; 4], [1.0; 4], t).1, 0.0);
    }

    #[test]
    fn identity_look_is_texel_times_vertex() {
        let (c, a) = UiMeshLook::IDENTITY.shade([0.5, 0.25, 1.0, 0.5], [1.0, 0.5, 1.0, 0.5], 0.0);
        for (got, want) in c.iter().zip([0.5, 0.125, 1.0]) {
            assert!((got - want).abs() < 1e-6, "colour {c:?}");
        }
        assert!((a - 0.25).abs() < 1e-6, "coverage {a}");
        assert_eq!(UiMeshLook::IDENTITY.inner_outer_blend(0.0), 0.0);
    }

    #[test]
    fn plane_accumulates_premultiplied_and_hands_off_straight() {
        // Two overlapping layers on an empty pixel: the result is the shader's
        // consecutive alpha + colour passes, handed off once as straight sRGB.
        let mut p = LinearPlane::new(1, 1);
        p.over(0, 0, [0.2, 0.0, 0.0], 0.5);
        p.over(0, 0, [0.0, 0.4, 0.0], 0.25);
        let v = p.get(0, 0);
        assert!((v[0] - 0.2 * 0.5 * 0.75).abs() < 1e-6);
        assert!((v[1] - 0.4 * 0.25).abs() < 1e-6);
        assert!((v[3] - (0.25 + 0.5 * 0.75)).abs() < 1e-6);
        let px = p.into_rgba().get_pixel(0, 0).0;
        // Alpha stays linear; colour is sRGB(P / A), NOT premultiplied.
        assert_eq!(px[3], ((0.25 + 0.5 * 0.75) * 255.0f32).round() as u8);
        let straight_g = linear_to_srgb(0.1 / 0.625);
        assert_eq!(px[1], (straight_g * 255.0).round() as u8);
    }
}
