//! P4K/DataCore-backed [`HologramFetcher`] for the SELF-STATUS vehicle
//! hologram.
//!
//! The engine draws `WidgetRuntimeImage`/`Primitive` "Own Vehicle Hologram"
//! nodes as a live 3D render of the player's ship; the 2D UI compositor cannot.
//! This fetcher resolves the render scene's ROOT vehicle hull geometry from
//! DataCore (`SGeometryResourceParams`), decodes it ([`crate::parse_skin`]) and
//! rasterises a neutral greyscale shaded-filled-faces hologram (from behind, in
//! perspective) via [`starbreaker_gfx::render_vehicle_hologram`], tinted by the
//! node's authored background fill (the per-manufacturer holo colour). It is
//! generic over the loaded ship (root entity), with no ship/screen name
//! branches. It shares the placed hull and draw results through [`UiDrawCache`].

use starbreaker_datacore::loadout::EntityIndex;
use starbreaker_datacore::Database;
use starbreaker_dds::{DdsFile, ReadSibling};
use starbreaker_gfx::{
    project_radar_disc, render_vehicle_hologram, HeadingRingParams, HologramParams,
    RadarPlaneParams, RadarSpoke, UiMeshLook,
};
use starbreaker_p4k::MappedP4k;
use starbreaker_ui::pipeline::{HologramFetcher, HologramImage, RadarColours, RadarHeadingTape, RadarSpokeInput};
use starbreaker_shadergraph::binding::AttributeEncode;

use super::draw_cache::{DrawKey, PlacedHull, RadarKey, UiDrawCache};
use crate::pipeline::datacore_path_to_p4k;

/// Resolves and rasterises the loaded ship's hologram on demand.
pub(super) struct P4kHologramFetcher<'a> {
    pub(super) p4k: &'a MappedP4k,
    pub(super) cache: &'a UiDrawCache,
    pub(super) db: &'a Database<'a>,
    /// Render scene's root entity name (the player's vehicle). `None` for
    /// non-vehicle exports — the fetcher then yields nothing.
    pub(super) root_entity_name: Option<&'a str>,
    /// The radar plane's heading-up rotation (degrees) — the shared
    /// `FlightController/Compass/Value` (0 at static rest). Rotates the radar
    /// chrome (spokes, heading ring, cardinal markers) WITH the ship heading.
    pub(super) radar_heading_deg: f32,
}

impl P4kHologramFetcher<'_> {
    /// Resolve the root vehicle's hull geometry P4K path
    /// (`SGeometryResourceParams.Geometry.Geometry.Geometry.path`).
    fn hull_geometry_p4k_path(&self) -> Option<String> {
        let name = self.root_entity_name?;
        let idx = EntityIndex::new(self.db);
        let stem = name.rsplit('.').next().unwrap_or(name);
        let record = idx.find_record(stem)?;
        let compiled = self
            .db
            .compile_path::<String>(
                record.struct_id(),
                "Components[SGeometryResourceParams].Geometry.Geometry.Geometry.path",
            )
            .ok()?;
        let geom_path = self.db.query_single::<String>(&compiled, record).ok()??;
        Some(datacore_path_to_p4k(&geom_path))
    }

    /// Resolve the generic shield-face proxy mesh + its placement distance from
    /// the global `UIHoloVehicle_Config` record: `shieldProxyModel` (a curved
    /// unit pane shared by every ship's SELF-STATUS hologram) and
    /// `shieldDistance` (the fraction of the shield box the hull fills). Returns
    /// `None` if the config record or its asset is unavailable. Fully
    /// data-driven — both the asset path and the distance come from DataCore,
    /// not hard-coded values.
    fn shield_proxy(&self) -> Option<(crate::Mesh, f32)> {
        let record = self.db.records_by_type_name("UIHoloVehicle_Config").next()?;
        let model_path = self
            .db
            .compile_path::<String>(record.struct_id(), "shieldProxyModel")
            .ok()?;
        let proxy = self.db.query_single::<String>(&model_path, record).ok()??;
        let dist_path = self
            .db
            .compile_path::<f32>(record.struct_id(), "shieldDistance")
            .ok()?;
        let shield_distance = self.db.query_single::<f32>(&dist_path, record).ok()??;
        let p4k_path = datacore_path_to_p4k(&proxy);
        let companion = format!("{p4k_path}m");
        let mesh = match (self.p4k.read_file(&companion), self.p4k.read_file(&p4k_path)) {
            (Ok(verts), Ok(primary)) => crate::parse_skin_positioned(&verts, &primary).ok()?,
            (Ok(verts), Err(_)) => crate::parse_skin(&verts).ok()?,
            (Err(_), Ok(primary)) => crate::parse_skin(&primary).ok()?,
            (Err(_), Err(_)) => return None,
        };
        Some((mesh, shield_distance))
    }

    fn load_placed_hull(&self) -> Option<PlacedHull> {
        let p4k_path = self.hull_geometry_p4k_path()?;
        // Vertex data lives in the `m` companion (`.cgam`/`.cgfm`/`.skinm`);
        // the bare primary file holds the scene-graph/NMC. The full (non-LOD)
        // hull is used deliberately: the LOD variants don't decode cleanly yet.
        // `parse_skin_positioned` bakes the NMC node transforms so multi-part
        // geometry (wings, both engine pods, sub-objects) is assembled in world
        // space — raw `parse_skin` leaves parts detached / at the origin.
        let companion = format!("{p4k_path}m");
        let mut mesh = match (self.p4k.read_file(&companion), self.p4k.read_file(&p4k_path)) {
            (Ok(verts), Ok(primary)) => crate::parse_skin_positioned(&verts, &primary).ok()?,
            (Ok(verts), Err(_)) => crate::parse_skin(&verts).ok()?,
            (Err(_), Ok(primary)) => crate::parse_skin(&primary).ok()?,
            (Err(_), Err(_)) => return None,
        };
        if mesh.positions.is_empty() || mesh.indices.len() < 3 {
            return None;
        }
        // Wrap the hull in 4 shield faces forming a box PROPORTIONED to the
        // hull, placed via the data-driven `shieldDistance` (the hull fills that
        // fraction of the box → natural corner gaps). The proxy mesh + distance
        // both come from `UIHoloVehicle_Config`; only the fainter alpha is a
        // SELF-STATUS framing choice. `shield_index_start` marks where the
        // shield triangles begin so the renderer can fade them vs the hull.
        // Owner-tuned view choice: shrink the
        // shield box slightly toward the hull origin so the faces read smaller
        // and hug the hull more closely — keeps them clear of the left/right
        // image edges at this fill. The box GEOMETRY stays data-driven
        // (`with_shield_panes` / `shieldDistance`); this only scales the result.
        const SELF_STATUS_SHIELD_BOX_SCALE: f32 = 0.82;
        let hull_vtx = mesh.positions.len();
        let shield_index_start = match self.shield_proxy() {
            Some((pane, shield_distance)) if !pane.positions.is_empty() => {
                let (mut merged, boundary) = crate::with_shield_panes(mesh, &pane, shield_distance);
                for p in merged.positions.iter_mut().skip(hull_vtx) {
                    p[0] *= SELF_STATUS_SHIELD_BOX_SCALE;
                    p[1] *= SELF_STATUS_SHIELD_BOX_SCALE;
                    p[2] *= SELF_STATUS_SHIELD_BOX_SCALE;
                }
                mesh = merged;
                Some(boundary)
            }
            _ => None,
        };
        Some(PlacedHull {
            positions: mesh.positions,
            indices: mesh.indices,
            shield_index_start,
        })
    }

    fn draw_vehicle(&self, width: u32, height: u32, tint: [f32; 4]) -> Option<HologramImage> {
        let hull = self.cache.hull.get_or_init(|| self.load_placed_hull()).as_ref()?;
        // Shields read as a faint see-through cage, well below the hull alpha.
        const SELF_STATUS_SHIELD_ALPHA_SCALE: f32 = 0.30;
        // SELF-STATUS framing, calibrated to the in-game reference: yaw 0°
        // (nose pointing AWAY / up the frame), pitched -30° so the nose dips
        // DOWN, with perspective, filling roughly half the diagram area.
        // Semi-transparent faces (low alpha) so overlapping panels read as a
        // see-through hologram. The engine camera FOV/distance for the runtime
        // primitive isn't decoded, so these are a view choice matched to the
        // reference, not a layout fudge.
        const SELF_STATUS_YAW_DEG: f32 = 0.0;
        const SELF_STATUS_TILT_BACK_DEG: f32 = -30.0;
        // The HULL fills ~65% of its longest image axis (the rasteriser fits the
        // hull, not the shields, and centres on the origin); the shield box then
        // frames the hull inside the image edges.
        const SELF_STATUS_FIT: f32 = 0.75;
        // Filled, shaded faces only (no wireframe) with a strong perspective so
        // the flat hull reads as an angled 3D hologram rather than a top-down
        // silhouette.
        const SELF_STATUS_FACE_ALPHA: f32 = 0.25;
        const SELF_STATUS_WIRE_ALPHA: f32 = 0.0;
        const SELF_STATUS_PERSPECTIVE: f32 = 1.5;
        let params = HologramParams {
            tint,
            yaw_deg: SELF_STATUS_YAW_DEG,
            tilt_back_deg: SELF_STATUS_TILT_BACK_DEG,
            fit: SELF_STATUS_FIT,
            face_alpha: SELF_STATUS_FACE_ALPHA,
            wire_alpha: SELF_STATUS_WIRE_ALPHA,
            perspective: SELF_STATUS_PERSPECTIVE,
            shield_index_start: hull.shield_index_start,
            shield_alpha_scale: SELF_STATUS_SHIELD_ALPHA_SCALE,
        };
        let img = render_vehicle_hologram(&hull.positions, &hull.indices, width, height, &params);
        Some(HologramImage {
            width,
            height,
            rgba: img.into_raw(),
        })
    }

    fn draw_radar_plane(
        &self,
        width: u32,
        height: u32,
        colours: RadarColours,
        disc_material_path: &str,
        sweep_material_path: Option<&str>,
        spoke_material_path: Option<&str>,
        spokes: &[RadarSpokeInput],
        heading: Option<RadarHeadingTape<'_>>,
    ) -> Option<HologramImage> {
        // Resolve the disc material → its diffuse texture: the REAL radar-disc
        // art (concentric rings + degree-tick scale + axis). `disc_material_path`
        // is already the brand-correct material (the IR `primitive_material`
        // reflects the per-manufacturer override — DRAK keeps the generic,
        // Greycat/RSI swap to `ui_grin_…`/`…_RSI`). Decode the texture and
        // project it as the RTT window camera would (tilted disc → ellipse),
        // tinted by `tint` (the brand accent). The art + tint are DATA; only the
        // camera tilt is owner-tuned (the engine runtime camera transform is
        // absent at static rest — the hologram-camera boundary).
        let tint = colours.tint;
        let disc_colour = colours.disc?;
        let mtl_bytes = super::p4k_fetchers::read_p4k_asset(self.p4k, disc_material_path)?;
        let mtl = crate::mtl::parse_mtl(&mtl_bytes).ok()?;
        let sub = mtl.materials.first()?;
        let tex_ref = mtl.materials.iter().find_map(|sm| sm.diffuse_tex.clone())?;
        let texture = decode_p4k_dds_rgba(self.p4k, &tex_ref)?;
        // The disc material's `ViewingAngle` PublicParam (the radial shader's
        // view angle) orients the texture: the DRAK radar authors 180°, so the
        // disc reads rotated vs the raw texture. Data-backed + per-manufacturer.
        let texture_rotation_deg = sub.public_param_f32(&["ViewingAngle"]).unwrap_or(0.0);

        // The rotating sweep wedge (`r_radarmapscreen_idle_animation`), loaded from
        // its brand-resolved material. The sweep is a live animation; at static
        // rest it's drawn once at an owner-tuned rest-frame angle.
        let sweep_mtl = sweep_material_path
            .and_then(|path| super::p4k_fetchers::read_p4k_asset(self.p4k, path))
            .and_then(|bytes| crate::mtl::parse_mtl(&bytes).ok());
        let sweep_look = sweep_mtl.as_ref().and_then(|m| m.materials.first()).and_then(uimesh_look);
        let sweep_texture = sweep_mtl
            .as_ref()
            .and_then(|m| m.materials.iter().find_map(|sm| sm.diffuse_tex.clone()))
            .and_then(|tex| decode_p4k_dds_rgba(self.p4k, &tex));
        // The wedge apex (pivot → disc centre) + radial extent are COMPUTED from
        // the decoded sweep texture, so a per-manufacturer sweep texture tracks
        // automatically (no hard-coded apex).
        let (sweep_apex, sweep_tex_radius) = sweep_texture
            .as_ref()
            .and_then(starbreaker_gfx::sweep_wedge_geometry)
            .unwrap_or(([0.5, 0.5], 0.5));

        // The authored spokes (`Circle_Line_*`): their geometry + per-spoke colour
        // arrive from the IR (`spokes`); their shading is the brand-resolved
        // `line_a` material (`UIMesh` look + its soft-edged white texture).
        let spoke_mtl = spoke_material_path
            .and_then(|path| super::p4k_fetchers::read_p4k_asset(self.p4k, path))
            .and_then(|bytes| crate::mtl::parse_mtl(&bytes).ok());
        let spoke_sub = spoke_mtl.as_ref().and_then(|m| m.materials.first());
        let spoke_look = spoke_sub.and_then(uimesh_look);
        let spoke_texel = spoke_mtl
            .as_ref()
            .and_then(|m| m.materials.iter().find_map(|sm| sm.diffuse_tex.clone()))
            .and_then(|tex| decode_p4k_dds_rgba(self.p4k, &tex))
            .and_then(|tex| mean_texel(&tex));
        let radar_spokes: Vec<RadarSpoke> = spokes
            .iter()
            .map(|s| RadarSpoke {
                anchor: s.anchor,
                length_frac: s.length_frac,
                width_frac: s.width_frac,
                rotation_deg: s.rotation_deg,
                colour: s.colour,
                alpha: s.alpha,
            })
            .collect();

        // Brightness and alpha: each radar part is a `UIMesh` material, shaded
        // with its own material's look (`starbreaker_gfx::uimesh_look`).
        let disc_look = uimesh_look(sub)?;
        // The outer heading-tape ring (`HeadingTape`): load the brand-resolved tape
        // material's atlas (`coordinates_novalue` tick row) + carry the node's
        // authored UV window. Atlas + UV + fill alpha are DATA; the ring alpha is
        // the tape's authored fill (`fill_alpha`, the brand `Base` ~0.3) × the tape
        // material's `Glow` — not a picked constant.
        let heading_mtl = heading
            .map(|h| h.material_path)
            .and_then(|path| super::p4k_fetchers::read_p4k_asset(self.p4k, path))
            .and_then(|bytes| crate::mtl::parse_mtl(&bytes).ok());
        let heading_look = heading_mtl.as_ref().and_then(|m| m.materials.first()).and_then(uimesh_look);
        let heading_texture = heading_mtl
            .as_ref()
            .and_then(|m| m.materials.iter().find_map(|sm| sm.diffuse_tex.clone()))
            .and_then(|tex| decode_p4k_dds_rgba(self.p4k, &tex));
        // The cardinal "exit" markers (`⌐▽⌐`) are the 9th column of the atlas's
        // coordinate-label grid (the `coordinates_novalue` atlas has 8 degree
        // labels + 1 cardinal glyph per row → 9 columns; confirmed by the degree
        // readout's `1/9` cell width). The 9th column, top row, is the exit glyph;
        // its row height is the tape's authored `UVSize.y`. Drawn where the
        // `Headings` list puts its cardinal-column items, heading-rotated. Tinted by the brand accent (the `NorthPoint` cardinal
        // colour family).
        // The `coordinates_novalue` atlas is a degree grid of 4 rows × 9 columns =
        // 36 cells (8 labels + 1 cardinal glyph per row); the 9th column is the
        // cardinal `└▽┘`. 36 cells = the full 360° heading scale, so each degree
        // cell is 1/36 of the ring (matching `HeadingDegreeReadout` W = 0.02778).
        const DEGREE_GRID_ROWS: f32 = 4.0;
        const DEGREE_GRID_COLUMNS: f32 = 9.0;
        let cardinal_cell_fraction = 1.0 / (DEGREE_GRID_ROWS * DEGREE_GRID_COLUMNS);
        // The cardinal glyph cell is COMPUTED from the atlas (the `└▽┘` bbox in the
        // last column's top row) so it captures the full glyph (no clip) and tracks
        // a per-manufacturer atlas; fall back to the nominal 9th-column cell.
        let (cardinal_uv_start, cardinal_uv_size) = heading_texture
            .as_ref()
            .and_then(|atlas| starbreaker_gfx::cardinal_marker_cell(atlas, DEGREE_GRID_COLUMNS))
            .unwrap_or((
                [(DEGREE_GRID_COLUMNS - 1.0) / DEGREE_GRID_COLUMNS, 0.0],
                [1.0 / DEGREE_GRID_COLUMNS, 0.063],
            ));
        let heading_ring = heading.zip(heading_look).map(|(h, look)| HeadingRingParams {
            uv_start: h.uv_start,
            uv_size: h.uv_size,
            fill_alpha: h.fill_alpha,
            look,
            // A cardinal marker is a `Headings` list item (the list's `target`,
            // `HeadingDegreeReadout`): it draws with the item's own fill alpha ×
            // node alpha, not the tape's (WOR-2267). No item: no markers.
            cardinal_alpha: h.cardinal_fill_alpha.unwrap_or(0.0),
            cardinal_uv_start,
            cardinal_uv_size,
            cardinal_colour: tint,
            cardinal_cell_fraction,
            // The markers are the `Headings` list items whose degree cell is the
            // cardinal column, placed by the list's rotation + entry order (WOR-2214).
            cardinal_angles_deg: starbreaker_gfx::heading_list_cardinal_angles(
                h.list_entries,
                h.list_rotation_deg,
                DEGREE_GRID_COLUMNS as u32,
            ),
        });

        // ~37° matches the reference ellipse (minor/major ≈ 0.6). Owner-tuned.
        const RADAR_TILT_DEG: f32 = 37.0;
        // Rest-frame sweep position (the beam rotates live; this is the captured
        // frame — owner-tuned, like the tilt).
        const RADAR_SWEEP_ANGLE_DEG: f32 = 45.0;
        let params = RadarPlaneParams {
            tilt_deg: RADAR_TILT_DEG,
            tint_rgb: tint,
            disc_rgb: [disc_colour[0], disc_colour[1], disc_colour[2]],
            alpha: disc_colour[3],
            sweep_rgb: colours.sweep.map_or(tint, |c| [c[0], c[1], c[2]]),
            disc_look,
            sweep_look: sweep_look.unwrap_or(UiMeshLook::IDENTITY),
            spoke_look: spoke_look.unwrap_or(UiMeshLook::IDENTITY),
            spoke_texel: spoke_texel.unwrap_or([0.0; 4]),
            texture_rotation_deg,
            // The sweep draws with its node's colour, and only when its node,
            // material and texture resolve.
            sweep_alpha: match colours.sweep {
                Some(c) if sweep_texture.is_some() && sweep_look.is_some() => c[3],
                _ => 0.0,
            },
            sweep_angle_deg: RADAR_SWEEP_ANGLE_DEG,
            sweep_apex,
            sweep_tex_radius,
            heading_deg: self.radar_heading_deg,
            // The crisp `Circle_Ripple` boundary stroke is NOT in the reference —
            // the disc texture provides the soft rim. Leave it off.
            outer_ring_alpha: 0.0,
            // A spoke draws only with its material look and texture resolved.
            spokes: if spoke_look.is_some() && spoke_texel.is_some() { radar_spokes } else { Vec::new() },
            heading_ring,
            ..Default::default()
        };
        let disc = project_radar_disc(
            width,
            height,
            &texture,
            sweep_texture.as_ref(),
            heading_texture.as_ref(),
            &params,
        );
        Some(HologramImage {
            width,
            height,
            rgba: disc.into_raw(),
        })
    }
}

impl HologramFetcher for P4kHologramFetcher<'_> {
    fn fetch_vehicle_hologram(&self, width: u32, height: u32, tint: [f32; 4]) -> Option<HologramImage> {
        if width == 0 || height == 0 {
            return None;
        }
        let key = DrawKey::Vehicle { size: (width, height), tint: tint.map(f32::to_bits) };
        self.cache.image(key, || self.draw_vehicle(width, height, tint))
    }

    fn fetch_radar_plane(
        &self,
        width: u32,
        height: u32,
        colours: RadarColours,
        disc_material_path: &str,
        sweep_material_path: Option<&str>,
        spoke_material_path: Option<&str>,
        spokes: &[RadarSpokeInput],
        heading: Option<RadarHeadingTape<'_>>,
    ) -> Option<HologramImage> {
        if width == 0 || height == 0 {
            return None;
        }
        let key = DrawKey::Radar(RadarKey::new(
            (width, height),
            self.radar_heading_deg,
            colours,
            disc_material_path,
            sweep_material_path,
            spoke_material_path,
            spokes,
            heading,
        ));
        self.cache.image(key, || {
            self.draw_radar_plane(
                width,
                height,
                colours,
                disc_material_path,
                sweep_material_path,
                spoke_material_path,
                spokes,
                heading,
            )
        })
    }
}

/// The `UIMesh` look of a radar material: `Glow`, `Diffuse`, `Opacity` and the
/// view-angle PublicParams. `None` when a view-angle param is missing (every
/// radar material authors them; a material without them is not this shader).
fn uimesh_look(sub: &crate::mtl::SubMaterial) -> Option<UiMeshLook> {
    let f = |name: &str| sub.public_param_f32(&[name]);
    Some(UiMeshLook {
        emissive: AttributeEncode::LinearGlow.encode(sub.glow),
        diffuse: sub.diffuse,
        opacity: sub.opacity,
        inner_angle: f("InnerAngle")?,
        outer_angle: f("OuterAngle")?,
        gradient: f("Gradient")?,
        inner_alpha: f("InnerAlpha")?,
        outer_alpha: f("OuterAlpha")?,
        outer_color: sub.public_param_rgb(&["OuterColor"])?,
    })
}

/// Mean linear texel of a texture (the radar textures carry no sRGB-read flag).
fn mean_texel(tex: &image::RgbaImage) -> Option<[f32; 4]> {
    let n = (tex.width() as usize) * (tex.height() as usize);
    if n == 0 {
        return None;
    }
    let mut sum = [0.0f64; 4];
    for px in tex.pixels() {
        for i in 0..4 {
            sum[i] += px.0[i] as f64;
        }
    }
    Some(sum.map(|v| (v / n as f64 / 255.0) as f32))
}

/// Reads split-mip DDS sibling files (`.1`, `.2`, … / `.dds.a`) from the P4K for
/// [`DdsFile::from_split`].
struct RadarDdsSiblingReader<'a> {
    p4k: &'a MappedP4k,
    base_path: String,
}

impl ReadSibling for RadarDdsSiblingReader<'_> {
    fn read_sibling(&self, suffix: &str) -> Option<Vec<u8>> {
        let path = format!("{}{suffix}", self.base_path);
        self.p4k
            .entry_case_insensitive(&path)
            .and_then(|entry| self.p4k.read(entry).ok())
    }
}

/// Decode a P4K DDS texture (handling split-mip siblings) to RGBA, resolving the
/// texture reference's actual archive path via the shared asset candidates
/// (`.tif` → `.dds`, `Data\` prefix).
fn decode_p4k_dds_rgba(p4k: &MappedP4k, tex_ref: &str) -> Option<image::RgbaImage> {
    let base_path = super::p4k_fetchers::p4k_asset_candidates(tex_ref)
        .into_iter()
        .find(|candidate| p4k.entry_case_insensitive(candidate).is_some())?;
    let data = p4k.read_file(&base_path).ok()?;
    let reader = RadarDdsSiblingReader { p4k, base_path };
    let dds = DdsFile::from_split(&data, &reader)
        .or_else(|_| DdsFile::headers_only(&data))
        .ok()?;
    let rgba = dds.decode_rgba(0).ok()?;
    let (w, h) = dds.dimensions(0);
    image::RgbaImage::from_raw(w, h, rgba)
}

#[cfg(test)]
mod radar_brightness_tests {
    //! Live data (skips without Data.p4k): the radar disc is shaded with its
    //! material's `UIMesh` look (WOR-2028): its coverage is the texture alpha ×
    //! the view-angle alpha × `Opacity`, and its colour carries the `Glow` gain.
    use super::*;

    const DISC_MTL: &str = "Materials/UI/Starmap/ui_r_radarmapscreen_radial_grid.mtl";

    #[test]
    fn radar_disc_coverage_is_the_shaded_texture() {
        let Some(p4k) = crate::test_p4k::p4k() else { return };
        let dcb = p4k
            .read_file("Data\\Game2.dcb")
            .or_else(|_| p4k.read_file("Data\\Game.dcb"))
            .expect("Game.dcb should be readable");
        let db = Database::from_bytes(&dcb).expect("Game.dcb should parse");
        let mtl = crate::mtl::parse_mtl(&super::super::p4k_fetchers::read_p4k_asset(p4k, DISC_MTL).unwrap())
            .unwrap();
        let look = uimesh_look(&mtl.materials[0]).expect("disc material is a UIMesh look");
        assert!(look.emissive > 0.0, "disc material emissive {}", look.emissive);
        let texture = mtl.materials.iter().find_map(|sm| sm.diffuse_tex.clone()).unwrap();
        let texture = decode_p4k_dds_rgba(p4k, &texture).unwrap();
        let max_tex_a = texture.pixels().map(|px| px.0[3]).max().unwrap() as f32 / 255.0;
        let cache = UiDrawCache::default();
        let fetcher = P4kHologramFetcher {
            p4k,
            db: &db,
            root_entity_name: None,
            radar_heading_deg: 0.0,
            cache: &cache,
        };
        let (w, h) = (256u32, 256u32);
        let img = fetcher
            .fetch_radar_plane(
                w,
                h,
                RadarColours { tint: [1.0; 3], disc: Some([1.0; 4]), sweep: None },
                DISC_MTL,
                None,
                None,
                &[],
                None,
            )
            .expect("radar plane renders");
        // Max disc alpha outside the own-ship marker (a fixed white triangle at
        // the centre, not part of the disc material).
        let mut max_a = 0u8;
        for y in 0..h {
            for x in 0..w {
                let (dx, dy) = (x as f32 - w as f32 / 2.0, y as f32 - h as f32 / 2.0);
                if dx.hypot(dy) < 0.1 * w as f32 {
                    continue;
                }
                max_a = max_a.max(img.rgba[((y * w + x) * 4 + 3) as usize]);
            }
        }
        // Coverage never exceeds the brightest texel's shaded coverage (the
        // old path drew sRGB-encoded `luminance × Glow` instead).
        // The plane faces its RTT camera (WOR-2210): |N·V| = 1.
        let t = look.inner_outer_blend(1.0);
        let (_, limit) = look.shade([1.0, 1.0, 1.0, max_tex_a], [1.0; 4], t);
        let limit = (limit * 255.0).ceil() as u8 + 1;
        assert!(max_a > 0, "disc should draw");
        assert!(max_a <= limit, "disc alpha {max_a} exceeds the shaded coverage ({limit})");
    }

    /// WOR-2210: the colour gain of a radar part is the shader's
    /// `MatEmissiveColor.a`, which the engine fills from the material `Glow` as
    /// `400 × Glow²`. RenderDoc replay of the DRAK Cutter Scout radar (LIVE
    /// 4.10.201, eid 5349): `radial_grid_screen` (Glow 0.04) draws with
    /// `MatEmissiveColor.a` = 0.64, `radial_idle_screen` (0.07) with 1.96,
    /// `headingtape_simple_screen` (0.03) with 0.36.
    #[test]
    fn radar_part_gain_is_the_material_linear_glow() {
        let Some(p4k) = crate::test_p4k::p4k() else { return };
        for (mtl, captured) in [
            ("Materials/UI/Starmap/ui_r_radarmapscreen_radial_grid_screen.mtl", 0.64),
            ("Materials/UI/Starmap/ui_r_radarmapscreen_radial_idle_screen.mtl", 1.96),
            ("Materials/UI/Starmap/ui_r_radarmapscreen_headingtape_simple_screen.mtl", 0.36),
        ] {
            let parsed = crate::mtl::parse_mtl(&super::super::p4k_fetchers::read_p4k_asset(p4k, mtl).unwrap())
                .unwrap();
            let look = uimesh_look(&parsed.materials[0]).expect("radar material is a UIMesh look");
            assert!((look.emissive - captured).abs() < 1e-3, "{mtl}: gain {} != captured {captured}", look.emissive);
        }
    }
}
