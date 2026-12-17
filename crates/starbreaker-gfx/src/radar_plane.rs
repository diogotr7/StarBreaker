//! Tilt-projection compositor for the MFD-radar scope.
//!
//! The cockpit radar (`Screen_Radar_RTT` → `MapDisplayMaster` → radar mode →
//! `StarMapDisplayRTT` → `mapdisplaystarmap_window`) draws its scope through a
//! `BuildingBlocks_WidgetWindow` (`rendererType: "Primitive"`, material
//! `Materials/UI/Starmap/map_window.mtl`, `camera { fieldOfView: 20 }`): a
//! render-to-texture WINDOW that projects a 3D radar plane through a 3D camera.
//! The disc's artwork is NOT invented here — it is a real engine texture
//! (`UI/Textures/R_RadarMapScreen/3D_Object_Textures/r_radarmapscreen_radial_gradients.dds`,
//! bound by `ui_r_radarmapscreen_radial_grid.mtl` on the `Circle_Radial_Grid`
//! node): concentric rings, a perimeter degree-tick scale, the axis spoke and a
//! central pattern. The 2D-UI pipeline can't run the engine's RTT window, so —
//! as the SELF-STATUS hologram is composited by [`crate::mesh_holo`] — this
//! module takes that REAL decoded texture and projects it as the engine camera
//! would: the flat disc viewed from above and tilted back, so its circle
//! projects to an ELLIPSE.
//!
//! Only the camera TILT is an owner-tuned view constant: the engine's runtime
//! camera transform is pushed via `/MapNamespace/GeneralMapData/DisplayPosition`
//! + `DisplayOrientation`, which are absent at static rest (the same legitimate
//! boundary as the hologram's owner-tuned camera). Everything visible — the ring
//! pattern, tick scale, axis — comes from the real texture; the tint comes from
//! the brand palette (passed by the caller). Each part (disc, sweep, spokes,
//! heading tape) is shaded with its own material's `UIMesh` equation
//! ([`crate::uimesh_look`]) and composed in one linear premultiplied plane,
//! handed off once as straight sRGB with linear alpha; the textures' zero-alpha
//! background stays transparent over the screen vignette. A RenderDoc pixel
//! debug of the game's grid draw (WOR-2210) shows the plane faces its RTT
//! camera (|N·V| ≈ 1), so the tilt is layout only.

use image::RgbaImage;

use crate::uimesh_look::{LinearPlane, UiMeshLook, srgb_to_linear};

/// Compute the sweep wedge's BRIGHT APEX (pivot) + radial extent from the decoded
/// sweep texture, so they track a per-manufacturer texture instead of a hard-coded
/// number. The wedge fans out from its apex; the apex is the bright bounding-box
/// corner nearest the texture origin and the extent is the bbox diagonal (the
/// radial-sweep convention: the wedge points away from its apex). Returns
/// `(apex_uv, tex_radius)` in texture `[0,1]` space, or `None` if the texture has
/// no bright content.
pub fn sweep_wedge_geometry(sweep: &RgbaImage) -> Option<([f32; 2], f32)> {
    let (w, h) = (sweep.width(), sweep.height());
    if w == 0 || h == 0 {
        return None;
    }
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0u32, 0u32);
    for (x, y, px) in sweep.enumerate_pixels() {
        let lum = 0.299 * px.0[0] as f32 + 0.587 * px.0[1] as f32 + 0.114 * px.0[2] as f32;
        if lum * (px.0[3] as f32 / 255.0) > 16.0 {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        }
    }
    if x0 > x1 || y0 > y1 {
        return None;
    }
    let (fw, fh) = (w as f32, h as f32);
    let apex = [x0 as f32 / fw, y0 as f32 / fh];
    let radius = (((x1 - x0) as f32 / fw).powi(2) + ((y1 - y0) as f32 / fh).powi(2)).sqrt();
    Some((apex, radius.max(0.05)))
}

/// Owner-tuned placement of the heading-tape ring on the tilted disc: the runtime
/// `radialTransform` curl that wraps the tape into a ring is absent at static rest
/// (`transformMultiplier=0`), so the ring radius/band are view constants matched to
/// the reference (same boundary as [`RadarPlaneParams::tilt_deg`]). The atlas
/// window + content are DATA ([`HeadingRingParams`]).
const HEADING_RING_RADIUS: f32 = 0.94;
/// Radial thickness of the heading-tape band, as a fraction of the disc radius.
const HEADING_RING_BAND: f32 = 0.08;

/// The outer heading-tape ring: the `coordinates_novalue` tick-marker atlas window
/// (DATA — the `HeadingTape` node's `UVStart`/`UVSize`) wrapped around the disc
/// perimeter. `UVSize.x` (>1) tiles the row around the full ring.
#[derive(Debug, Clone)]
pub struct HeadingRingParams {
    /// `primitiveSettings.UVStart` (atlas-space window origin).
    pub uv_start: [f32; 2],
    /// `primitiveSettings.UVSize` (atlas-space window extent; `x` = tiles around
    /// the ring, `y` = the tick-row band height).
    pub uv_size: [f32; 2],
    /// The tape node's authored fill alpha (the brand `Base`): the vertex alpha.
    pub fill_alpha: f32,
    /// The tape material's `UIMesh` look.
    pub look: UiMeshLook,
    /// Coverage of the cardinal markers (linear). Kept separate from the ring:
    /// in the WOR-2020 capture the cardinals read full-bright while the tape ticks
    /// read at the tape material's dim `Glow`, so they are not the same material
    /// in game. Their real source is not decoded yet (WOR-2028 follow-up).
    pub cardinal_alpha: f32,
    /// The cardinal "exit" marker atlas cell (the `⌐▽⌐` glyph in the atlas's 9th
    /// degree column), drawn at each of `cardinal_angles_deg`, rotated with the
    /// heading. `UVStart`/`UVSize` in atlas `[0,1]` space.
    pub cardinal_uv_start: [f32; 2],
    pub cardinal_uv_size: [f32; 2],
    /// Resolved RGB of the cardinal markers (the `NorthPoint` authored colour).
    pub cardinal_colour: [f32; 3],
    /// The degree-cell width as a fraction of the full 360° ring — the engine's
    /// heading-scale cell size (`HeadingDegreeReadout` authors `W=1/36`; the atlas
    /// is a 4-row × 9-column degree grid = 36 cells). Sizes each cardinal marker to
    /// one degree cell's arc.
    pub cardinal_cell_fraction: f32,
    /// Ring angles of the cardinal markers (degrees clockwise from North, before
    /// the heading), from the `Headings` list data
    /// ([`heading_list_cardinal_angles`]). Empty = no markers.
    pub cardinal_angles_deg: Vec<f32>,
}

/// Find the cardinal "exit" glyph (`└▽┘`) cell in the heading atlas: the bright
/// bounding box of the LAST (cardinal) column's top degree row. `columns` is the
/// atlas's coordinate-label grid width (9 for `coordinates_novalue`: 8 labels + 1
/// cardinal glyph per row). Returns `(uv_start, uv_size)` in atlas `[0,1]` space
/// (1px padded so the L-bracket edges aren't clipped), or `None` if empty. Computed
/// from the texture so a per-manufacturer atlas tracks automatically.
pub fn cardinal_marker_cell(atlas: &RgbaImage, columns: f32) -> Option<([f32; 2], [f32; 2])> {
    let (w, h) = (atlas.width(), atlas.height());
    if w == 0 || h == 0 || columns < 1.0 {
        return None;
    }
    let u0 = (((columns - 1.0) / columns) * w as f32).floor().max(0.0) as u32;
    // The first degree row sits in the top tenth of the atlas.
    let y_lim = ((h as f32) * 0.10).ceil().min(h as f32) as u32;
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0u32, 0u32);
    for y in 0..y_lim {
        for x in u0..w {
            let px = atlas.get_pixel(x, y).0;
            let lum = 0.299 * px[0] as f32 + 0.587 * px[1] as f32 + 0.114 * px[2] as f32;
            if lum * (px[3] as f32 / 255.0) > 20.0 {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x);
                y1 = y1.max(y);
            }
        }
    }
    if x0 > x1 || y0 > y1 {
        return None;
    }
    let (fw, fh) = (w as f32, h as f32);
    let sx = (x0 as f32 - 1.0).max(0.0) / fw;
    let sy = (y0 as f32 - 1.0).max(0.0) / fh;
    let ex = (x1 as f32 + 2.0).min(fw) / fw;
    let ey = (y1 as f32 + 2.0).min(fh) / fh;
    Some(([sx, sy], [ex - sx, ey - sy]))
}

/// Ring angles (degrees clockwise from North, before the heading) of the cardinal
/// markers. In game the heading ring is the `Headings` WidgetList: one
/// `HeadingDegreeReadout` item per array entry, each `1/N` of the ring, whose atlas
/// cell is `entry mod columns` (its `UStart = (index mod 9) × 1/9` binding); the
/// cardinal `└▽┘` glyph is the last column. The list lies flat in the disc
/// (`orientation.x = -90`), so its `orientation.z` and its stack direction both run
/// counter-clockwise seen from above: item `p` is centred at
/// `-(list_rotation + (p + ½)·360/N)`. Checked against the fleet captures (WOR-2214).
pub fn heading_list_cardinal_angles(entries: &[i64], list_rotation_deg: f32, columns: u32) -> Vec<f32> {
    if entries.is_empty() || columns == 0 {
        return Vec::new();
    }
    let step = 360.0 / entries.len() as f32;
    let cardinal_column = i64::from(columns) - 1;
    entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| entry.rem_euclid(i64::from(columns)) == cardinal_column)
        .map(|(p, _)| (-(list_rotation_deg + (p as f32 + 0.5) * step)).rem_euclid(360.0))
        .collect()
}

/// One authored radar spoke (`Circle_Line_*`) in the radar plane, projected onto
/// the tilted disc. Every field is AUTHORED DATA read from the spoke's IR node —
/// geometry from `anchor`/`sizing`/`orientation`, colour from its resolved
/// `background` fill (cardinals `Accent1`, diagonals `Base`; alpha `0.1`/`0.2`).
/// Nothing here is invented: the count (8), 45° spacing, per-spoke lengths and
/// colours all come from `rc_radarmapscreen_hostplane_visuals_large.json`.
#[derive(Debug, Clone, Copy)]
pub struct RadarSpoke {
    /// Bar centre in the parent plane's normalized `[0,1]×[0,1]` space (the node
    /// `anchor`); `(0.5,0.5)` is the disc centre.
    pub anchor: [f32; 2],
    /// Bar length as a fraction of the parent plane (`sizing.height` Percent:
    /// cardinals `0.4`, diagonals `0.3`).
    pub length_frac: f32,
    /// Bar width as a fraction of the parent plane (`sizing.width` Percent,
    /// `0.002`) — a hairline; the visible softness is the material glow.
    pub width_frac: f32,
    /// In-plane rotation in degrees (`orientation.z`: 0/45/90/135).
    pub rotation_deg: f32,
    /// Resolved RGB of the spoke's brand colour token (`Accent1`/`Base`).
    pub colour: [f32; 3],
    /// Authored fill alpha (`background.color.alpha`).
    pub alpha: f32,
}

/// Projection + style parameters for [`project_radar_disc`].
#[derive(Debug, Clone)]
pub struct RadarPlaneParams {
    /// Tilt of the disc back from top-down, in degrees: the disc circle's
    /// vertical axis is scaled by `sin(tilt)` (`90°` = top-down, circle stays a
    /// circle; smaller = more squashed). The reference reads ~`37°`
    /// (minor/major ≈ 0.6). Owner-tuned view constant — the engine's runtime
    /// camera transform is not in the static UI data (see module docs). Layout
    /// only: the shading view angle is face-on (see [`project_radar_disc`]).
    pub tilt_deg: f32,
    /// Fraction of the smaller output dimension the disc's MAJOR (horizontal)
    /// axis fills, `0.0..=1.0`.
    pub fit: f32,
    /// Disc-centre vertical position as a fraction of output height
    /// (`0.5` = centre).
    pub centre_y_frac: f32,
    /// RGB multiply tint for the (greyscale/emissive) disc texture, channels
    /// `0.0..=1.0` — the caller passes the brand palette colour (DRAK = orange).
    pub tint_rgb: [f32; 3],
    /// The disc's vertex colour (sRGB): its node's fill (brand `Base`).
    pub disc_rgb: [f32; 3],
    /// The disc's vertex alpha: its node's fill alpha × node alpha.
    pub alpha: f32,
    /// The sweep's vertex colour (sRGB): its node's fill.
    pub sweep_rgb: [f32; 3],
    /// The disc material's `UIMesh` look (`Glow`, view-angle terms).
    pub disc_look: UiMeshLook,
    /// The sweep material's `UIMesh` look.
    pub sweep_look: UiMeshLook,
    /// The spoke (`line_a`) material's `UIMesh` look.
    pub spoke_look: UiMeshLook,
    /// The spoke texture's mean linear texel. A spoke quad is a hairline (about
    /// one pixel wide), so the filtered texture across it is its mean.
    pub spoke_texel: [f32; 4],
    /// Alpha of the bright outer boundary ring (the `Circle_Ripple_Textured`
    /// WidgetCircle that fills the disc plane: stroke `Accent1`). `0.0` = none.
    pub outer_ring_alpha: f32,
    /// Draw the own-ship centre marker (the white triangle the radar shows for
    /// the player vehicle).
    pub ship_marker: bool,
    /// Rotation (degrees) applied to the disc TEXTURE content — the disc
    /// material's `ViewingAngle` PublicParam (the radial shader's view angle:
    /// the DRAK radar authors `ViewingAngle=180`, so the texture's tick scale /
    /// "0" marker read rotated 180° vs an un-rotated sample). Data-backed +
    /// per-manufacturer (the material is brand-resolved). The disc OUTLINE and
    /// the own-ship marker are unaffected (only the texture lookup rotates).
    pub texture_rotation_deg: f32,
    /// The sweep's vertex alpha (its node's fill alpha × node alpha) of the rotating radar SWEEP wedge (`r_radarmapscreen_idle_animation`,
    /// the ping/scan beam), `0.0` = none. The sweep is a live animation; at static
    /// rest it's drawn once at `sweep_angle_deg`.
    pub sweep_alpha: f32,
    /// Rest-frame rotation (degrees) of the sweep wedge. The sweep rotates live
    /// in-game; this is the captured-frame position (owner-tuned, same basis as
    /// the camera tilt — the animation phase isn't in static data).
    pub sweep_angle_deg: f32,
    /// The sweep wedge's bright APEX (pivot) in texture `[0,1]` space — maps to the
    /// disc centre. COMPUTED from the sweep texture by [`sweep_wedge_geometry`]
    /// (per-manufacturer), not hard-coded.
    pub sweep_apex: [f32; 2],
    /// Texture-space distance from the apex that maps to the disc rim (the wedge's
    /// radial extent). COMPUTED from the sweep texture by [`sweep_wedge_geometry`].
    pub sweep_tex_radius: f32,
    /// Heading-up rotation (degrees) applied to the whole radar PLANE content (the
    /// disc texture/degree-scale, the spokes, the heading ring + cardinal markers)
    /// — the shared `FlightController/Compass/Value`. As the ship heading changes,
    /// all the plane chrome rotates together (the own-ship triangle stays fixed).
    /// 0 at static rest. NOT applied per-element — one rotation for the plane.
    pub heading_deg: f32,
    /// The authored radar spokes (`Circle_Line_*`), each projected in the tilted
    /// disc plane as a soft glowing bar. Empty = none. Geometry + colour are all
    /// data (see [`RadarSpoke`]).
    pub spokes: Vec<RadarSpoke>,
    /// The outer heading-tape ring (atlas window), if loaded. The atlas texture is
    /// passed separately to [`project_radar_disc`]; this carries its UV window +
    /// alpha. `None` = no ring.
    pub heading_ring: Option<HeadingRingParams>,
}

impl Default for RadarPlaneParams {
    fn default() -> Self {
        Self {
            tilt_deg: 37.0,
            fit: 0.92,
            centre_y_frac: 0.5,
            tint_rgb: [1.0, 0.62, 0.22],
            disc_rgb: [1.0, 0.62, 0.22],
            alpha: 1.0,
            sweep_rgb: [1.0, 0.62, 0.22],
            disc_look: UiMeshLook::IDENTITY,
            sweep_look: UiMeshLook::IDENTITY,
            spoke_look: UiMeshLook::IDENTITY,
            spoke_texel: [1.0; 4],
            outer_ring_alpha: 0.7,
            ship_marker: true,
            texture_rotation_deg: 0.0,
            sweep_alpha: 0.0,
            sweep_angle_deg: 0.0,
            sweep_apex: [0.5, 0.5],
            sweep_tex_radius: 0.5,
            heading_deg: 0.0,
            spokes: Vec::new(),
            heading_ring: None,
        }
    }
}

/// Project the real radar-disc `texture` (a flat top-down disc, e.g. the decoded
/// `r_radarmapscreen_radial_gradients.dds`) into a fresh `width × height` RGBA
/// image: scaled to an ellipse (major = `fit` × min-dim, minor = major ×
/// `sin(tilt)`), centred at `(width/2, height·centre_y_frac)`, tinted by
/// `tint_rgb`, with the texture's luminance as the emissive alpha. Transparent
/// background — the caller composites it over the screen vignette.
pub fn project_radar_disc(
    width: u32,
    height: u32,
    texture: &RgbaImage,
    sweep: Option<&RgbaImage>,
    heading: Option<&RgbaImage>,
    params: &RadarPlaneParams,
) -> RgbaImage {
    let mut plane = LinearPlane::new(width, height);
    if width == 0 || height == 0 || texture.width() == 0 || texture.height() == 0 {
        return plane.into_rgba();
    }
    // Every part is composed in one linear premultiplied plane and handed off
    // once as straight sRGB (see `uimesh_look`). The palette colours are sRGB:
    // the engine writes the vertex colour linear (RenderDoc, WOR-2210: the
    // Mustang grid's brand `Base` (0.859, 0.969, 0.239) arrives as the vertex
    // bytes (0.706, 0.929, 0.043)).
    let lin3 = |c: [f32; 3]| [srgb_to_linear(c[0]), srgb_to_linear(c[1]), srgb_to_linear(c[2])];
    let tint = lin3(params.tint_rgb);
    let disc_rgb = lin3(params.disc_rgb);
    let sweep_rgb = lin3(params.sweep_rgb);
    // The radar plane faces its RTT camera: the replay's disc normal is the
    // view axis and the 20° window FOV keeps every ray within 10° of it, so
    // |N·V| ≥ cos 10° and the inner/outer blend is ~0 (≤ 0.015). The ellipse
    // is the plane's layout squash, not a view angle (WOR-2210).
    let n_dot_v = 1.0;
    let disc_t = params.disc_look.inner_outer_blend(n_dot_v);
    let texel_lin = |t: [u8; 4]| t.map(|v| v as f32 / 255.0);

    let major = params.fit * (width.min(height) as f32) / 2.0;
    let squash = params.tilt_deg.to_radians().sin().clamp(0.02, 1.0);
    let minor = (major * squash).max(1.0);
    let cx = width as f32 / 2.0;
    let cy = height as f32 * params.centre_y_frac;

    let x0 = (cx - major).floor().max(0.0) as u32;
    let x1 = (cx + major).ceil().min(width as f32) as u32;
    let y0 = (cy - minor).floor().max(0.0) as u32;
    let y1 = (cy + minor).ceil().min(height as f32) as u32;

    let tw = texture.width() as f32;
    let th = texture.height() as f32;

    // Rotate the texture lookup by the material's ViewingAngle MINUS the ship
    // heading: the disc OUTLINE stays put, but the degree-scale / ticks rotate
    // WITH the heading (heading-up — subtracting in the lookup frame displays a
    // +heading rotation, matching the spokes / ring / cardinals). This rotation
    // is constant for the whole disc, so hoist the trig out of the pixel loop
    // (the sweep loop below already does the same).
    let disc_rot = params.texture_rotation_deg - params.heading_deg;
    let disc_rotates = disc_rot != 0.0;
    let (disc_cos, disc_sin) = {
        let a = disc_rot.to_radians();
        (a.cos(), a.sin())
    };

    for y in y0..y1 {
        for x in x0..x1 {
            // Output pixel centre relative to the disc centre, in [-1, 1] disc
            // coords (undo the ellipse squash to sample the round source).
            let nx = (x as f32 + 0.5 - cx) / major;
            let ny = (y as f32 + 0.5 - cy) / minor;
            if nx * nx + ny * ny > 1.0 {
                continue; // outside the disc
            }
            let (rx, ry) = if disc_rotates {
                (nx * disc_cos - ny * disc_sin, nx * disc_sin + ny * disc_cos)
            } else {
                (nx, ny)
            };
            // Map disc [-1,1] → texture [0,1] → texel.
            let u = (rx * 0.5 + 0.5) * (tw - 1.0);
            let v = (ry * 0.5 + 0.5) * (th - 1.0);
            // The disc textures carry no sRGB-read flag: texels are linear.
            let texel = texel_lin(sample_bilinear(texture, u, v));
            let (c, a) = params.disc_look.shade(texel, [disc_rgb[0], disc_rgb[1], disc_rgb[2], params.alpha], disc_t);
            plane.over(x as i32, y as i32, c, a);
        }
    }

    // SWEEP wedge (`r_radarmapscreen_idle_animation`): the scan beam. The texture
    // is a quarter wedge whose BRIGHT APEX (pivot) sits near the top, fading
    // down-and-out — so the apex maps to the disc CENTRE and the wedge fans out to
    // the rim (the beam reaches the centre). Earlier the texture CENTRE was mapped
    // to the disc centre, putting the bright apex out at the disc top — the
    // "compressed to the outside" the owner saw. `SWEEP_APEX`/`SWEEP_TEX_RADIUS`
    // are the wedge geometry derived from the decoded texture; the rest-frame
    // angle is owner-tuned (the beam rotates live).
    if let Some(sweep) = sweep {
        if params.sweep_alpha > 0.0 && sweep.width() > 0 && sweep.height() > 0 {
            let sw = sweep.width() as f32;
            let sh = sweep.height() as f32;
            // The sweep has its OWN rest-frame angle (the beam rotates live); it is
            // independent of the disc texture's ViewingAngle. `a=0` points the
            // wedge down-and-right (apex→down-right in the texture).
            let sweep_t = params.sweep_look.inner_outer_blend(n_dot_v);
            let a = params.sweep_angle_deg.to_radians();
            let (ca, sa) = (a.cos(), a.sin());
            for y in y0..y1 {
                for x in x0..x1 {
                    let nx = (x as f32 + 0.5 - cx) / major;
                    let ny = (y as f32 + 0.5 - cy) / minor;
                    if nx * nx + ny * ny > 1.0 {
                        continue;
                    }
                    // Disc offset rotated to the rest-frame beam angle, then placed
                    // relative to the wedge apex: disc centre → apex (brightest).
                    let (rx, ry) = (nx * ca - ny * sa, nx * sa + ny * ca);
                    let u = (params.sweep_apex[0] + rx * params.sweep_tex_radius) * (sw - 1.0);
                    let v = (params.sweep_apex[1] + ry * params.sweep_tex_radius) * (sh - 1.0);
                    if u < 0.0 || v < 0.0 || u > sw - 1.0 || v > sh - 1.0 {
                        continue; // outside the wedge texture → no beam here
                    }
                    let texel = texel_lin(sample_bilinear(sweep, u, v));
                    let vertex = [sweep_rgb[0], sweep_rgb[1], sweep_rgb[2], params.sweep_alpha];
                    let (c, a) = params.sweep_look.shade(texel, vertex, sweep_t);
                    plane.over(x as i32, y as i32, c, a);
                }
            }
        }
    }

    // Radial spokes (`Circle_Line_*`): the authored thin `line_a` bars. Each is
    // placed by its node geometry — centre at `anchor`, length `length_frac` of
    // the plane, rotated by `rotation_deg` about its own centre — projected into
    // the tilted disc plane (so they foreshorten with the ellipse), and drawn as
    // the authored hairline quad shaded by the `line_a` material (its `Gradient`
    // acts on the VIEW angle, not along the bar). Colour + alpha are the
    // per-spoke vertex colour (Accent1/Base).
    if !params.spokes.is_empty() {
        // Map a plane point `[0,1]²` → screen px: rotate about the plane centre by
        // the ship heading (heading-up — the spokes turn WITH the heading), then
        // project through the disc tilt (the plane square inscribes the disc,
        // `[-1,1]` ↦ `±major`/`±minor`). At rest (heading 0) this is the identity.
        let head = params.heading_deg.to_radians();
        let (hc, hs) = (head.cos(), head.sin());
        let to_screen = |p: [f32; 2]| -> (f32, f32) {
            let (dx, dy) = (p[0] - 0.5, p[1] - 0.5);
            let (rx, ry) = (dx * hc - dy * hs, dx * hs + dy * hc);
            (cx + 2.0 * rx * major, cy + 2.0 * ry * minor)
        };
        let spoke_t = params.spoke_look.inner_outer_blend(n_dot_v);
        for spoke in &params.spokes {
            let theta = spoke.rotation_deg.to_radians();
            let (st, ct) = (theta.sin(), theta.cos());
            let h = spoke.length_frac * 0.5;
            // Endpoints of the bar centreline in plane space (long axis = the
            // node's vertical, rotated by orientation.z about the anchor).
            let e1 = [spoke.anchor[0] + h * st, spoke.anchor[1] - h * ct];
            let e2 = [spoke.anchor[0] - h * st, spoke.anchor[1] + h * ct];
            // Place the spoke at its AUTHORED plane endpoints through the SAME
            // plane→screen camera as the disc (no per-spoke reach rescaling): its
            // on-screen radial span is the authored `Circle_Line` geometry × the one
            // camera. Clamp a 45° outer end (lands at radius ~1.007, just past the
            // rim) onto the disc so it doesn't poke past the ellipse.
            let clamp_disc = |p: [f32; 2]| -> [f32; 2] {
                let r = (2.0 * p[0] - 1.0).hypot(2.0 * p[1] - 1.0);
                if r > 1.0 {
                    [0.5 + (p[0] - 0.5) / r, 0.5 + (p[1] - 0.5) / r]
                } else {
                    p
                }
            };
            let p1 = to_screen(clamp_disc(e1));
            let p2 = to_screen(clamp_disc(e2));
            // The quad's half-width is authored (`sizing.width` of the plane).
            let half_w = spoke.width_frac * major;
            let c = lin3(spoke.colour);
            let (c, a) = params.spoke_look.shade(params.spoke_texel, [c[0], c[1], c[2], spoke.alpha], spoke_t);
            draw_hairline(&mut plane, p1, p2, half_w, c, a);
        }
    }

    // Outer heading-tape ring (`HeadingTape`): the `coordinates_novalue` tick-row
    // (the atlas window `uv_start`/`uv_size` — DATA) wrapped around the disc
    // perimeter. `uv_size.x` (>1) tiles the row around the full ring; `uv_size.y`
    // is the band height. Tilt-projected like the disc; the curl radius/band are
    // owner-tuned view constants (the runtime `radialTransform` is absent at rest).
    if let (Some(ring), Some(atlas)) = (params.heading_ring.as_ref(), heading)
        && ring.fill_alpha > 0.0
        && atlas.width() > 0
        && atlas.height() > 0
    {
        let (aw, ah) = (atlas.width() as f32, atlas.height() as f32);
        let steps = ((major * 8.0) as u32).clamp(360, 4096);
        let band_steps = 6u32;
        let ring_t = ring.look.inner_outer_blend(n_dot_v);
        // The tape rotates with the ship heading (heading-up) on top of the
        // material ViewingAngle base — so the ring + its markers turn together.
        let rot = (params.texture_rotation_deg + params.heading_deg).to_radians();
        for i in 0..steps {
            let frac = i as f32 / steps as f32; // 0..1 around the ring
            let ang = frac * std::f32::consts::TAU + rot;
            let (sa, ca) = (ang.sin(), ang.cos());
            let u = ring.uv_start[0] + frac * ring.uv_size[0];
            let uu = u.rem_euclid(1.0) * (aw - 1.0);
            for b in 0..band_steps {
                let bt = b as f32 / (band_steps - 1) as f32; // 0..1 across the band
                let v = (ring.uv_start[1] + bt * ring.uv_size[1]).clamp(0.0, 1.0);
                let r = HEADING_RING_RADIUS + (bt - 0.5) * HEADING_RING_BAND;
                let texel = texel_lin(sample_bilinear(atlas, uu, v * (ah - 1.0)));
                let (c, a) = ring.look.shade(texel, [tint[0], tint[1], tint[2], ring.fill_alpha], ring_t);
                // disc-plane: angle 0 = North (up), clockwise.
                let px = cx + r * sa * major;
                let py = cy - r * ca * minor;
                plane.over(px.round() as i32, py.round() as i32, c, a);
            }
        }

        // Cardinal "exit" markers (`⌐▽⌐`, the atlas's 9th-degree-column glyph) at
        // the `Headings` list positions (`cardinal_angles_deg`), rotated WITH the
        // heading (heading-up) so they turn with the ship like the rest of the
        // ring. The atlas cell + colour are data (`cardinal_uv_*` / the
        // `NorthPoint` authored colour).
        let head = params.heading_deg.to_radians();
        // Marker size, the ENGINE way: a cardinal marker is ONE degree cell of the
        // heading scale. The degree readout authors its width as a fraction of the
        // ring (`HeadingDegreeReadout` W = 0.02778 = 1/36 → 36 cells over 360°, one
        // per 10° — `cardinal_cell_fraction`). So the marker spans that cell's arc
        // along the ring (tangential), and the radial extent keeps the glyph's atlas
        // aspect so the `└▽┘` isn't squashed.
        let cell_arc = ring.cardinal_cell_fraction * std::f32::consts::TAU * HEADING_RING_RADIUS * major;
        let tangential_half = (0.5 * cell_arc).max(2.0);
        let glyph_aspect = if ring.cardinal_uv_size[0].abs() > 1e-4 {
            (ring.cardinal_uv_size[1] / ring.cardinal_uv_size[0]).abs()
        } else {
            1.0
        };
        let radial_half = (tangential_half * glyph_aspect).max(2.0);
        let pad = radial_half.max(tangential_half).ceil() as i32 + 1;
        let cardinal_colour = lin3(ring.cardinal_colour);
        for &marker_deg in &ring.cardinal_angles_deg {
            let ang = marker_deg.to_radians() + head;
            let (sa, ca) = (ang.sin(), ang.cos());
            let mcx = cx + HEADING_RING_RADIUS * sa * major;
            let mcy = cy - HEADING_RING_RADIUS * ca * minor;
            // Glyph-local frame: rotate the screen offset by -ang so the OUTWARD
            // radial (sin ang, -cos ang) maps to local "up" (the cell top, v=0) —
            // the glyph faces outward, perpendicular to the ring.
            for dy in -pad..=pad {
                for dx in -pad..=pad {
                    let (fx, fy) = (dx as f32, dy as f32);
                    let lx = fx * ca + fy * sa; // tangential (across the glyph)
                    let ly = -fx * sa + fy * ca; // radial: <0 = outward
                    let fu = lx / (2.0 * tangential_half) + 0.5;
                    // Map the cell BOTTOM (the `▽` chevron) to the OUTWARD side so
                    // the marker faces out, not in.
                    let fv = -ly / (2.0 * radial_half) + 0.5;
                    if !(0.0..=1.0).contains(&fu) || !(0.0..=1.0).contains(&fv) {
                        continue; // outside the glyph cell
                    }
                    let su = (ring.cardinal_uv_start[0] + fu * ring.cardinal_uv_size[0]) * (aw - 1.0);
                    let sv = (ring.cardinal_uv_start[1] + fv * ring.cardinal_uv_size[1]) * (ah - 1.0);
                    let texel = sample_bilinear(atlas, su, sv);
                    let lum = (0.299 * texel[0] as f32 + 0.587 * texel[1] as f32 + 0.114 * texel[2] as f32) / 255.0;
                    let a = lum * (texel[3] as f32 / 255.0) * ring.cardinal_alpha;
                    plane.over((mcx + fx).round() as i32, (mcy + fy).round() as i32, cardinal_colour, a);
                }
            }
        }
    }

    // Bright outer boundary ring: the `Circle_Ripple_Textured` WidgetCircle fills
    // the disc plane with an `Accent1` stroke — a crisp tinted ellipse at the
    // disc edge (the reference's bright outer ring). Drawn over the disc.
    if params.outer_ring_alpha > 0.0 {
        draw_ellipse_stroke(&mut plane, cx, cy, major, minor, tint, params.outer_ring_alpha);
    }
    // Own-ship centre marker: the white triangle the radar shows for the player
    // vehicle (pointing up = the ship's facing at the neutral heading).
    if params.ship_marker {
        let s = (major * 0.045).max(3.0);
        fill_triangle(
            &mut plane,
            (cx, cy - s * 1.2),
            (cx - s, cy + s * 0.8),
            (cx + s, cy + s * 0.8),
            [1.0, 1.0, 1.0],
            1.0,
        );
    }
    plane.into_rgba()
}

/// Stroke an axis-aligned ellipse outline (segmented, composited).
fn draw_ellipse_stroke(plane: &mut LinearPlane, cx: f32, cy: f32, rx: f32, ry: f32, c: [f32; 3], a: f32) {
    let segments = (rx.max(ry) * 6.0).clamp(96.0, 4096.0) as u32;
    let mut prev: Option<(f32, f32)> = None;
    for i in 0..=segments {
        let t = std::f32::consts::TAU * (i as f32 / segments as f32);
        let p = (cx + rx * t.cos(), cy + ry * t.sin());
        if let Some((px, py)) = prev {
            let steps = ((p.0 - px).abs().max((p.1 - py).abs())).ceil().max(1.0) as i32;
            for s in 0..=steps {
                let f = s as f32 / steps as f32;
                plane.over((px + (p.0 - px) * f).round() as i32, (py + (p.1 - py) * f).round() as i32, c, a);
            }
        }
        prev = Some(p);
    }
}

/// Draw one radar spoke: the authored quad from `p1` to `p2`, `half_w` px
/// either side of its centreline, at shaded colour `c` and coverage `a`. Each
/// pixel's coverage is the share of its width the quad covers across the bar,
/// so a sub-pixel hairline stays as faint as the game's filtered quad.
fn draw_hairline(plane: &mut LinearPlane, p1: (f32, f32), p2: (f32, f32), half_w: f32, c: [f32; 3], a: f32) {
    let (dx, dy) = (p2.0 - p1.0, p2.1 - p1.1);
    let len2 = dx * dx + dy * dy;
    if len2 <= 1e-6 || a <= 0.0 || half_w <= 0.0 {
        return;
    }
    let pad = half_w + 1.0;
    let min_x = (p1.0.min(p2.0) - pad).floor().max(0.0) as i32;
    let max_x = (p1.0.max(p2.0) + pad).ceil() as i32;
    let min_y = (p1.1.min(p2.1) - pad).floor().max(0.0) as i32;
    let max_y = (p1.1.max(p2.1) + pad).ceil() as i32;
    for y in min_y..max_y {
        for x in min_x..max_x {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let t = ((px - p1.0) * dx + (py - p1.1) * dy) / len2;
            if !(0.0..=1.0).contains(&t) {
                continue;
            }
            let perp = (px - (p1.0 + dx * t)).hypot(py - (p1.1 + dy * t));
            // Overlap of the pixel's span [perp−½, perp+½] with the quad [−w, w].
            let cover = ((perp + 0.5).min(half_w) - (perp - 0.5).max(-half_w)).clamp(0.0, 1.0);
            plane.over(x, y, c, a * cover);
        }
    }
}

/// Fill a triangle (scanline, composited) — the own-ship marker.
fn fill_triangle(plane: &mut LinearPlane, a: (f32, f32), b: (f32, f32), d: (f32, f32), col: [f32; 3], alpha: f32) {
    let edge = |p: (f32, f32), q: (f32, f32), r: (f32, f32)| {
        (r.0 - p.0) * (q.1 - p.1) - (r.1 - p.1) * (q.0 - p.0)
    };
    if edge(a, b, d).abs() < 1e-3 {
        return;
    }
    let min_x = a.0.min(b.0).min(d.0).floor() as i32;
    let max_x = a.0.max(b.0).max(d.0).ceil() as i32;
    let min_y = a.1.min(b.1).min(d.1).floor() as i32;
    let max_y = a.1.max(b.1).max(d.1).ceil() as i32;
    for y in min_y..=max_y {
        for x in min_x..=max_x {
            let p = (x as f32 + 0.5, y as f32 + 0.5);
            let (w0, w1, w2) = (edge(b, d, p), edge(d, a, p), edge(a, b, p));
            if (w0 >= 0.0 && w1 >= 0.0 && w2 >= 0.0) || (w0 <= 0.0 && w1 <= 0.0 && w2 <= 0.0) {
                plane.over(x, y, col, alpha);
            }
        }
    }
}

/// Bilinear texture sample at floating `(u, v)` in pixel coords (clamped).
fn sample_bilinear(tex: &RgbaImage, u: f32, v: f32) -> [u8; 4] {
    // Clamp the source coords AND the neighbour-pixel indices: for a >=2px
    // texture this is identical to `width - 1.001` (u0 stays <= width-2, so the
    // index clamp is a no-op), but for a degenerate 1px-wide/tall texture
    // `width - 1.001` is negative — `f32::clamp(0.0, negative)` panics (min > max)
    // — and `u0 + 1` would read out of bounds. Saturating keeps it total.
    let max_x = tex.width().saturating_sub(1);
    let max_y = tex.height().saturating_sub(1);
    let u = u.clamp(0.0, (tex.width() as f32 - 1.001).max(0.0));
    let v = v.clamp(0.0, (tex.height() as f32 - 1.001).max(0.0));
    let (u0, v0) = (u.floor() as u32, v.floor() as u32);
    let (fu, fv) = (u - u0 as f32, v - v0 as f32);
    let p = |dx: u32, dy: u32| tex.get_pixel((u0 + dx).min(max_x), (v0 + dy).min(max_y)).0;
    let (a, b, c, d) = (p(0, 0), p(1, 0), p(0, 1), p(1, 1));
    let mut out = [0u8; 4];
    for i in 0..4 {
        let top = a[i] as f32 * (1.0 - fu) + b[i] as f32 * fu;
        let bot = c[i] as f32 * (1.0 - fu) + d[i] as f32 * fu;
        out[i] = (top * (1.0 - fv) + bot * fv).round() as u8;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    /// WOR-2214: the cardinal `└▽┘` markers are the `Headings` list entries whose
    /// atlas cell is the last (9th) column. With the authored `Headings` array
    /// (`rc_radarmapscreen_volumetricnavelements`, including its duplicated `25`)
    /// and the list's `orientation.z = 118`, they land where the fleet captures
    /// show them at heading 0 (DRAK Cutter Scout / CNOU Mustang Alpha, unprojected:
    /// about -22°, 62°, 158°, 248°), not at N/E/S/W.
    #[test]
    fn heading_list_cardinals_follow_the_list_rotation_and_entries() {
        let mut entries: Vec<i64> = (0..=34).rev().collect();
        entries[10] = 25; // authored duplicate (24 is absent in the game array)
        entries.push(35);
        let mut angles = heading_list_cardinal_angles(&entries, 118.0, 9);
        angles.sort_by(f32::total_cmp);
        let captured = [62.0_f32, 158.0, 248.0, 338.0];
        assert_eq!(angles.len(), captured.len(), "{angles:?}");
        for (got, want) in angles.iter().zip(captured) {
            assert!((got - want).abs() <= 6.0, "cardinal at {got}°, capture {want}° ({angles:?})");
        }
    }

    /// A solid white circular source projects to a tinted, vertically-squashed
    /// ellipse: wider than tall, coloured by the tint, transparent outside.
    fn white_disc_texture(n: u32) -> RgbaImage {
        let mut t = RgbaImage::new(n, n);
        let c = n as f32 / 2.0;
        for (x, y, px) in t.enumerate_pixels_mut() {
            let dx = (x as f32 + 0.5 - c) / c;
            let dy = (y as f32 + 0.5 - c) / c;
            if dx * dx + dy * dy <= 1.0 {
                *px = Rgba([255, 255, 255, 255]);
            }
        }
        t
    }

    fn bounds(img: &RgbaImage) -> (i32, i32, i32, i32) {
        let (mut a, mut b, mut c, mut d) = (i32::MAX, i32::MIN, i32::MAX, i32::MIN);
        for (x, y, px) in img.enumerate_pixels() {
            if px.0[3] > 0 {
                a = a.min(x as i32);
                b = b.max(x as i32);
                c = c.min(y as i32);
                d = d.max(y as i32);
            }
        }
        (a, b, c, d)
    }

    #[test]
    fn projects_tinted_squashed_ellipse_from_texture() {
        let tex = white_disc_texture(128);
        // Isolate the disc projection (no ring/ship overlays) for the tint/squash
        // assertions.
        let p = RadarPlaneParams {
            tilt_deg: 30.0,
            outer_ring_alpha: 0.0,
            ship_marker: false,
            ..Default::default()
        };
        let img = project_radar_disc(400, 400, &tex, None, None, &p);
        let (x0, x1, y0, y1) = bounds(&img);
        let w = (x1 - x0) as f32;
        let h = (y1 - y0) as f32;
        assert!(w > h * 1.4, "tilted disc must be wider than tall (w={w}, h={h})");
        // Disc pixel carries the orange tint, not white.
        let p = img.get_pixel(200, 200).0;
        assert!(p[3] > 0, "disc must be opaque");
        assert!(p[0] > p[2], "tint must be warmer (R>B)");
    }

    #[test]
    fn black_texture_background_is_transparent() {
        // A texture with zero alpha yields a fully transparent disc: coverage
        // is the texel alpha (the UIMesh equation), never a fill. (Ring/ship
        // overlays disabled so only the texture mapping is under test.)
        let tex = RgbaImage::from_pixel(64, 64, Rgba([0, 0, 0, 0]));
        let p = RadarPlaneParams { outer_ring_alpha: 0.0, ship_marker: false, ..Default::default() };
        let img = project_radar_disc(200, 200, &tex, None, None, &p);
        assert!(img.pixels().all(|p| p.0[3] == 0), "black texture must composite transparent");
    }

    #[test]
    fn outer_ring_and_ship_marker_draw() {
        // With overlays on, a black texture still gets the tinted outer ring and
        // the white own-ship triangle (the data-driven WidgetCircle + own-ship
        // marker over the disc).
        let tex = RgbaImage::from_pixel(64, 64, Rgba([0, 0, 0, 0]));
        let img = project_radar_disc(400, 400, &tex, None, None, &RadarPlaneParams::default());
        let mut ring = 0u32;
        let mut white = 0u32;
        for px in img.pixels() {
            if px.0[3] > 0 {
                if px.0[0] > 220 && px.0[1] > 220 && px.0[2] > 220 {
                    white += 1;
                } else if px.0[0] > 120 && px.0[2] < px.0[0] {
                    ring += 1;
                }
            }
        }
        assert!(ring > 50, "expected tinted outer-ring pixels, got {ring}");
        assert!(white > 5, "expected white own-ship marker pixels, got {white}");
    }

    #[test]
    fn sweep_wedge_composites_over_disc() {
        // Black (transparent) disc so only the sweep shows; a sweep bright in the
        // left half. With sweep_alpha > 0 the projection gains tinted pixels.
        let disc = RgbaImage::from_pixel(64, 64, Rgba([0, 0, 0, 0]));
        let mut sweep = RgbaImage::new(64, 64);
        for (x, _y, px) in sweep.enumerate_pixels_mut() {
            if x < 32 {
                *px = Rgba([255, 255, 255, 255]);
            }
        }
        let p = RadarPlaneParams {
            outer_ring_alpha: 0.0,
            ship_marker: false,
            sweep_alpha: 0.6,
            ..Default::default()
        };
        let img = project_radar_disc(200, 200, &disc, Some(&sweep), None, &p);
        let lit = img.pixels().filter(|px| px.0[3] > 0).count();
        assert!(lit > 100, "sweep wedge must composite over the (black) disc, got {lit}");
        // No sweep texture → nothing (the black disc stays transparent).
        let none = project_radar_disc(200, 200, &disc, None, None, &p);
        assert!(none.pixels().all(|px| px.0[3] == 0), "no sweep + black disc → transparent");
    }

    #[test]
    fn spokes_are_data_driven_and_per_colour() {
        // Black (transparent) disc, no ring/ship/sweep — only authored spokes.
        // One Accent-orange cardinal (North, anchor 0.5,0.2, len 0.4) and one
        // Base-grey diagonal (anchor 0.75,0.25, 45°, len 0.3) — like the real
        // Circle_Line nodes' per-spoke colours.
        let disc = RgbaImage::from_pixel(64, 64, Rgba([0, 0, 0, 0]));
        let spokes = vec![
            RadarSpoke {
                anchor: [0.5, 0.2],
                length_frac: 0.4,
                width_frac: 0.002,
                rotation_deg: 0.0,
                colour: [1.0, 0.6, 0.2],
                alpha: 0.5,
            },
            RadarSpoke {
                anchor: [0.75, 0.25],
                length_frac: 0.3,
                width_frac: 0.002,
                rotation_deg: 45.0,
                colour: [0.7, 0.7, 0.7],
                alpha: 0.5,
            },
        ];
        let p = RadarPlaneParams {
            outer_ring_alpha: 0.0,
            ship_marker: false,
            spokes: spokes.clone(),
            ..Default::default()
        };
        let img = project_radar_disc(400, 400, &disc, None, None, &p);
        // Both colours present: warm (R>B) from the Accent spoke, neutral
        // (R≈G≈B) from the Base spoke.
        let warm = img.pixels().filter(|px| px.0[3] > 0 && px.0[0] > px.0[2] + 10).count();
        let neutral = img
            .pixels()
            .filter(|px| px.0[3] > 0 && (px.0[0] as i32 - px.0[2] as i32).abs() <= 6)
            .count();
        assert!(warm > 20, "Accent (warm) spoke must draw, got {warm}");
        assert!(neutral > 20, "Base (neutral) spoke must draw, got {neutral}");
        let lit = img.pixels().filter(|px| px.0[3] > 0).count();
        assert!(lit > 60, "spokes must draw their full length, got {lit}");
        // No spokes → fully transparent (black disc).
        let none = project_radar_disc(
            400,
            400,
            &disc,
            None,
            None,
            &RadarPlaneParams { outer_ring_alpha: 0.0, ship_marker: false, ..Default::default() },
        );
        assert!(none.pixels().all(|px| px.0[3] == 0), "no spokes + black disc → transparent");
    }

    /// WOR-2028 regression: a hairline spoke hands off the `UIMesh` coverage of
    /// its quad (node alpha × texture alpha × view-angle alpha × opacity × pixel
    /// cover), not an sRGB-encoded or bloomed alpha. The old path drew
    /// alpha 0.1 × Glow 0.23 as a ~10px Gaussian at sRGB-encoded alpha 34/255,
    /// about 20x the game's spoke.
    #[test]
    fn spoke_hands_off_the_shaded_hairline_coverage() {
        let line = UiMeshLook {
            emissive: 0.23,
            diffuse: [1.0; 3],
            opacity: 0.99,
            inner_angle: 0.0,
            outer_angle: 1.0,
            gradient: 1.0,
            inner_alpha: 0.5,
            outer_alpha: 1.0,
            outer_color: [0.8; 3],
        };
        let texel = [1.0, 1.0, 1.0, 0.425];
        let spoke = RadarSpoke {
            anchor: [0.5, 0.25],
            length_frac: 0.4,
            width_frac: 0.002,
            rotation_deg: 0.0,
            colour: [1.0, 1.0, 1.0],
            alpha: 0.1,
        };
        let p = RadarPlaneParams {
            outer_ring_alpha: 0.0,
            ship_marker: false,
            spoke_look: line,
            spoke_texel: texel,
            spokes: vec![spoke],
            ..Default::default()
        };
        let disc = RgbaImage::from_pixel(8, 8, Rgba([0, 0, 0, 0]));
        let img = project_radar_disc(1024, 1024, &disc, None, None, &p);
        let peak = img.pixels().max_by_key(|px| px.0[3]).unwrap().0;
        let t = line.inner_outer_blend(1.0);
        let (c, a) = line.shade(texel, [1.0, 1.0, 1.0, 0.1], t);
        assert!(peak[3] > 0, "spoke must draw");
        assert!(peak[3] <= (a * 255.0).ceil() as u8, "spoke alpha {} > shaded coverage {a}", peak[3]);
        // Colour is the straight shaded colour, not premultiplied.
        let want = (crate::uimesh_look::linear_to_srgb(c[0]) * 255.0).round() as i32;
        assert!((peak[0] as i32 - want).abs() <= 1, "spoke colour {} vs {want}", peak[0]);
    }

    /// WOR-2210 regression (RenderDoc pixel debug of the Mustang grid draw,
    /// LIVE 4.10.201): the disc faces its RTT camera (normal (0,0,−1),
    /// |N·V| ≥ 0.99), so the inner/outer blend is 0, and the vertex colour is
    /// the brand `Base` sRGB-decoded. With those, `shade` matched the game's
    /// alpha and colour within 4 % at every debugged pixel; the old view angle
    /// (|N·V| = sin(tilt), t = 0.4) gave 1.5x the alpha.
    #[test]
    fn disc_is_shaded_face_on() {
        let grid = UiMeshLook {
            emissive: 0.64,
            diffuse: [1.0; 3],
            opacity: 1.0,
            inner_angle: 0.0,
            outer_angle: 1.0,
            gradient: 1.0,
            inner_alpha: 0.5,
            outer_alpha: 1.0,
            outer_color: [0.799_102_84; 3],
        };
        let base = [0.859, 0.969, 0.239];
        let vertex = base.map(srgb_to_linear);
        let p = RadarPlaneParams {
            disc_rgb: base,
            alpha: 0.098,
            disc_look: grid,
            outer_ring_alpha: 0.0,
            ship_marker: false,
            ..Default::default()
        };
        let tex = RgbaImage::from_pixel(8, 8, Rgba([128, 128, 128, 255]));
        let img = project_radar_disc(256, 256, &tex, None, None, &p);
        let px = img.get_pixel(128 + 60, 128).0;
        let texel = [128.0 / 255.0, 128.0 / 255.0, 128.0 / 255.0, 1.0];
        let (c, a) = grid.shade(texel, [vertex[0], vertex[1], vertex[2], 0.098], 0.0);
        assert!((px[3] as f32 - a * 255.0).abs() <= 1.0, "alpha {} vs {}", px[3], a * 255.0);
        for i in 0..3 {
            let want = crate::uimesh_look::linear_to_srgb(c[i]) * 255.0;
            assert!((px[i] as f32 - want).abs() <= 1.5, "channel {i}: {} vs {want}", px[i]);
        }
    }

    #[test]
    fn empty_dims_do_not_panic() {
        let tex = white_disc_texture(16);
        let _ = project_radar_disc(0, 0, &tex, None, None, &RadarPlaneParams::default());
        let _ = project_radar_disc(100, 100, &RgbaImage::new(0, 0), None, None, &RadarPlaneParams::default());
    }

    #[test]
    fn sample_bilinear_handles_degenerate_single_pixel_texture() {
        // A 1px-wide/tall texture makes `width - 1.001` negative; the old
        // `clamp(0.0, negative)` panicked (min > max) and `u0 + 1` read out of
        // bounds. Sampling must stay total and return the lone pixel.
        let mut one = RgbaImage::new(1, 1);
        one.put_pixel(0, 0, Rgba([10, 20, 30, 40]));
        assert_eq!(sample_bilinear(&one, 0.0, 0.0), [10, 20, 30, 40]);
        assert_eq!(sample_bilinear(&one, 5.0, 5.0), [10, 20, 30, 40]);

        let mut strip = RgbaImage::new(1, 4);
        strip.put_pixel(0, 2, Rgba([1, 2, 3, 4]));
        let _ = sample_bilinear(&strip, 0.0, 2.0);

        // And the full disc projection over a 1px source must not panic.
        let _ = project_radar_disc(32, 32, &RgbaImage::new(1, 1), None, None, &RadarPlaneParams::default());
    }
}
