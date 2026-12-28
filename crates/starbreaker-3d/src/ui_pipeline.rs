//! Bridge between the decomposed export pipeline and `starbreaker-ui`.
//!
//! Sub-modules: `canvas_fetcher` — [`CanvasFetcher`] with O(1) name index (B2b);
//! `p4k_fetchers` — P4K-backed [`SwfFetcher`] and [`AssetFetcher`]; `style_fetcher` —
//! manufacturer style resolution; `draw_cache` — per-export hull and raster storage.
//! [`render_ui_binding_png`] and
//! [`compile_ui_binding_ir_json`] borrow [`UiExportData`] across bindings.

use std::collections::HashMap;
use std::str::FromStr;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use starbreaker_datacore::Database;
use starbreaker_p4k::MappedP4k;
use starbreaker_ui::pipeline::{CanvasFetcher, PipelineInputs, UiBindingView, UiRenderDiagnostics};

use crate::types::UiBinding;

mod canvas_fetcher;
mod draw_cache;
mod hologram_fetcher;
mod manufacturer;
mod p4k_fetchers;
pub(crate) mod screen_aspect;
mod ship_values;
mod style_fetcher;
use canvas_fetcher::{CanvasNameIndex, DatacoreCanvasFetcher};
use draw_cache::UiDrawCache;
use hologram_fetcher::P4kHologramFetcher;
use p4k_fetchers::{P4kAssetFetcher, P4kSwfFetcher};
pub use manufacturer::{entity_brand_style, root_manufacturer_id};
pub use ship_values::UiShipData;
use style_fetcher::ManufacturerStyleFetcher;

pub(super) fn datacore_ui_lookup_type_names() -> &'static [&'static str] {
    &[
        // DataCore stores the full name as "<Type>.<Stem>" in name_offset
        // (e.g. "BuildingBlocks_Canvas.M_Eng_MFDContent").  These are all
        // record families the UI resolver fetches through file-URL basenames.
        "BuildingBlocks_Canvas",
        "BuildingBlocks_Style",
        "BuildingBlocks_FontStyle",
        "BuildingBlocks_Timeline",
        "TagDatabase",
        // MFD responsive layout: the aspect→tag library (e.g.
        // `AspectRatioToTag_MFD`) the pipeline reads to map a screen aspect to a
        // "Content Canvas Scaling" layout tag.
        "BuildingBlocks_AspectRatioLibrary",
    ]
}

// ──────────────────────────────────────────────────────────────────────────────
// Shared per-export state (B2d)
// ──────────────────────────────────────────────────────────────────────────────

/// Data shared across all screen bindings in one export or CLI replay.
pub struct UiExportData<'a> {
    db: &'a Database<'a>,
    canvas_names: OnceLock<CanvasNameIndex>,
    draw_cache: UiDrawCache,
    /// Localization key→display-string map from `global.ini`.
    pub map: HashMap<String, String>,
    /// INI-backed loc fetcher, used as `Option<&dyn LocFetcher>`.
    pub ini: starbreaker_ui::bb_loc_p4k::IniLocFetcher,
}

impl<'a> UiExportData<'a> {
    /// Load localization once and prepare to index UI names on the first binding.
    pub fn load(db: &'a Database<'a>, p4k: &MappedP4k) -> Self {
        Self {
            db,
            canvas_names: OnceLock::new(),
            draw_cache: UiDrawCache::default(),
            map: crate::pipeline::load_localization_map(p4k),
            ini: starbreaker_ui::bb_loc_p4k::load_global_ini(|path| p4k.read_file(path).ok()),
        }
    }

    fn canvas_fetcher(&self) -> DatacoreCanvasFetcher<'_> {
        let names = self.canvas_names.get_or_init(|| CanvasNameIndex::build(self.db));
        DatacoreCanvasFetcher::new(self.db, names)
    }
}

/// Build the shared default-value registry once for an export.
///
/// The registry is a pure function of the localization map and the per-ship
/// derived values — both constant across an entire export — so constructing it
/// once here and passing it to every [`render_ui_binding_png`] call avoids
/// cloning and re-merging the multi-MB localization map for each of a ship's
/// hundreds of screen renders, which dominated capital-ship export time.
pub fn build_default_registry(
    export_data: &UiExportData<'_>,
    ship_data: &UiShipData,
) -> starbreaker_ui::DefaultValueRegistry {
    starbreaker_ui::DefaultValueRegistry::with_pipeline_defaults_and_derived_values(
        Some(export_data.map.clone()),
        ship_data.derived_values.as_ref(),
    )
}

// ──────────────────────────────────────────────────────────────────────────────
// Public entry points
// ──────────────────────────────────────────────────────────────────────────────

/// Render `binding` to a PNG byte vector using live DataCore + P4K access.
///
/// Load [`UiExportData`] once and pass it to every binding in the export,
/// using the same archive and root entity for all bindings.
///
/// Returns the PNG bytes on success, or a descriptive error string on failure.
/// Callers should log the error and set `generated_image_path = None` rather
/// than propagating.
pub fn render_ui_binding_png(
    binding: &UiBinding,
    p4k: &MappedP4k,
    texture_mip: u32,
    root_manufacturer_id: Option<&str>,
    export_data: &UiExportData<'_>,
    ship_data: &UiShipData,
    defaults_registry: Option<&starbreaker_ui::DefaultValueRegistry>,
    root_entity_name: Option<&str>,
) -> Result<Vec<u8>, String> {
    let draw = draw_ui_binding_png(
        binding,
        p4k,
        texture_mip,
        root_manufacturer_id,
        export_data,
        ship_data,
        defaults_registry,
        root_entity_name,
        false,
    );
    draw.log_for_binding(binding);
    draw.result
}

/// Reusable render result with diagnostics to emit for each consuming screen.
#[derive(Clone)]
pub(crate) struct UiRenderOutcome {
    pub(crate) result: Result<Vec<u8>, String>,
    diagnostics: UiRenderDiagnostics,
    elapsed: Option<Duration>,
}

impl UiRenderOutcome {
    pub(crate) fn log_for_binding(&self, binding: &UiBinding) {
        self.diagnostics.log_warnings(
            binding.helper_name.as_deref(),
            binding.content_canvas_guid.as_deref(),
        );
        if let Some(elapsed) = self.elapsed {
            log::info!(
                "[timing][ui] binding={} kind={} total={:.3}s",
                binding.helper_name.as_deref().unwrap_or("?"),
                binding.binding_kind,
                elapsed.as_secs_f32(),
            );
        }
    }

    #[cfg(test)]
    pub(crate) fn from_test_result(result: Result<Vec<u8>, String>) -> Self {
        Self { result, diagnostics: UiRenderDiagnostics::default(), elapsed: None }
    }
}

/// Draw a screen, deferring binding-specific diagnostics for cached exports.
pub(crate) fn draw_ui_binding_png(
    binding: &UiBinding,
    p4k: &MappedP4k,
    texture_mip: u32,
    root_manufacturer_id: Option<&str>,
    export_data: &UiExportData<'_>,
    ship_data: &UiShipData,
    defaults_registry: Option<&starbreaker_ui::DefaultValueRegistry>,
    root_entity_name: Option<&str>,
    defer_diagnostics: bool,
) -> UiRenderOutcome {
    let t_ui = std::env::var("SB_UI_TIMING").ok().map(|_| Instant::now());
    let db = export_data.db;
    let canvas_fetcher = export_data.canvas_fetcher();
    let hologram_fetcher = P4kHologramFetcher {
        p4k,
        db,
        root_entity_name,
        cache: &export_data.draw_cache,
        radar_heading_deg: ship_data.radar_heading_deg(),
    };
    let view = UiBindingView {
        canvas_guid: binding.canvas_guid.as_deref(),
        content_canvas_guid: binding.content_canvas_guid.as_deref(),
        binding_kind: Some(&binding.binding_kind),
        manufacturer_id: root_manufacturer_id,
        helper_name: if defer_diagnostics { None } else { binding.helper_name.as_deref() },
        default_view_index: None,
        default_screen_slot: None,
        screen_name_loc_key: binding.screen_name_loc_key.as_deref(),
        transit_location_loc_key: binding.transit_location_loc_key.as_deref(),
        host_swf_path: binding.owner_source_file.as_deref(),
        screen_aspect_w_over_h: binding.ui_screen_aspect_w_over_h,
        rtt_stage: binding.ui_rtt_stage,
        owner_style: binding.owner_brand_style.as_deref(),
        mfd_background_enabled: binding.mfd_background_enabled,
        mfd_holographic: binding.mfd_holographic,
    };
    let effective_guid = binding
        .content_canvas_guid
        .as_deref()
        .filter(|g| !g.is_empty())
        .or_else(|| binding.canvas_guid.as_deref().filter(|g| !g.is_empty()));
    let authored_canvas_size = effective_guid
        .and_then(|guid| canvas_fetcher.fetch_canvas_json(guid).ok())
        .and_then(|json| authored_canvas_size(&json));
    let target_size = binding_target_size(&binding.binding_kind, authored_canvas_size);
    let animation_sample_percent = if binding.binding_kind == "mfd" {
        Some(0.0)
    } else {
        Some(starbreaker_ui::pipeline::DEFAULT_STATIC_ANIMATION_SAMPLE_PERCENT)
    };
    let inputs = PipelineInputs {
        binding: &view,
        canvas_fetcher: &canvas_fetcher,
        swf_fetcher: &P4kSwfFetcher { p4k },
        style_fetcher: &ManufacturerStyleFetcher { db },
        asset_fetcher: &P4kAssetFetcher { p4k },
        target_size,
        // Phase 11: postprocess is disabled while compose.rs is the magenta-grid
        // placeholder.  The tint/scanline/vignette passes assume *lit* pixels
        // come from a real canvas render; running them over the placeholder
        // would mask the "not yet rendered" signal.  Re-enable in Phase 13
        // once the paint engine produces real content.
        apply_postprocess: false,
        animation_sample_percent,
        // When the caller supplies a pre-built default registry, the
        // localization map and derived values are only needed to construct that
        // registry — so skip cloning them into every render's inputs (the clone
        // + per-render registry merge dominated UI-dense ship exports).
        localization_map: if defaults_registry.is_some() {
            None
        } else {
            Some(export_data.map.clone())
        },
        loc_fetcher: Some(&export_data.ini),
        derived_values: if defaults_registry.is_some() {
            None
        } else {
            ship_data.derived_values.clone()
        },
        hologram_fetcher: Some(&hologram_fetcher),
    };
    let _ = texture_mip; // size is fixed per binding_kind; mip is applied at texture level
    let mut diagnostics = UiRenderDiagnostics::default();
    let local_registry;
    let registry = match defaults_registry {
        Some(registry) => registry,
        None => {
            local_registry = starbreaker_ui::DefaultValueRegistry::with_pipeline_defaults_and_derived_values(
                inputs.localization_map.clone(),
                inputs.derived_values.as_ref(),
            );
            &local_registry
        }
    };
    let result = starbreaker_ui::pipeline::render_for_binding_ir_with_diagnostics(
        &inputs,
        registry,
        defer_diagnostics.then_some(&mut diagnostics),
    )
    .map_err(|e| e.to_string());
    UiRenderOutcome { result, diagnostics, elapsed: t_ui.map(|t| t.elapsed()) }
}

/// Compile `binding` to canonical UI IR JSON using the same live DataCore + P4K
/// inputs as [`render_ui_binding_png`].
pub fn compile_ui_binding_ir_json(
    binding: &UiBinding,
    p4k: &MappedP4k,
    texture_mip: u32,
    root_manufacturer_id: Option<&str>,
    export_data: &UiExportData<'_>,
    ship_data: &UiShipData,
) -> Result<String, String> {
    let db = export_data.db;
    let canvas_fetcher = export_data.canvas_fetcher();
    let view = UiBindingView {
        canvas_guid: binding.canvas_guid.as_deref(),
        content_canvas_guid: binding.content_canvas_guid.as_deref(),
        binding_kind: Some(&binding.binding_kind),
        manufacturer_id: root_manufacturer_id,
        helper_name: binding.helper_name.as_deref(),
        default_view_index: binding.dashboard_view_index,
        default_screen_slot: binding.dashboard_screen_slot,
        screen_name_loc_key: binding.screen_name_loc_key.as_deref(),
        transit_location_loc_key: binding.transit_location_loc_key.as_deref(),
        host_swf_path: binding.owner_source_file.as_deref(),
        screen_aspect_w_over_h: binding.ui_screen_aspect_w_over_h,
        rtt_stage: binding.ui_rtt_stage,
        owner_style: binding.owner_brand_style.as_deref(),
        mfd_background_enabled: binding.mfd_background_enabled,
        mfd_holographic: binding.mfd_holographic,
    };
    let effective_guid = binding
        .content_canvas_guid
        .as_deref()
        .filter(|g| !g.is_empty())
        .or_else(|| binding.canvas_guid.as_deref().filter(|g| !g.is_empty()));
    let authored_canvas_size = effective_guid
        .and_then(|guid| canvas_fetcher.fetch_canvas_json(guid).ok())
        .and_then(|json| authored_canvas_size(&json));
    let target_size = binding_target_size(&binding.binding_kind, authored_canvas_size);
    let animation_sample_percent = if binding.binding_kind == "mfd" {
        Some(0.0)
    } else {
        Some(starbreaker_ui::pipeline::DEFAULT_STATIC_ANIMATION_SAMPLE_PERCENT)
    };
    let inputs = PipelineInputs {
        binding: &view,
        canvas_fetcher: &canvas_fetcher,
        swf_fetcher: &P4kSwfFetcher { p4k },
        style_fetcher: &ManufacturerStyleFetcher { db },
        asset_fetcher: &P4kAssetFetcher { p4k },
        target_size,
        apply_postprocess: false,
        animation_sample_percent,
        localization_map: Some(export_data.map.clone()),
        loc_fetcher: Some(&export_data.ini),
        derived_values: ship_data.derived_values.clone(),
        // IR compilation does not rasterise the hologram bitmap (the node is
        // present in the IR regardless); only the PNG render path needs it.
        hologram_fetcher: None,
    };
    let _ = texture_mip;
    let ir = starbreaker_ui::pipeline::compile_ir_for_binding(&inputs).map_err(|e| e.to_string())?;
    serde_json::to_string_pretty(&ir).map_err(|e| e.to_string())
}

// ──────────────────────────────────────────────────────────────────────────────
// Helpers
// ──────────────────────────────────────────────────────────────────────────────

/// Map `binding_kind` to a canvas raster size.
fn binding_target_size(binding_kind: &str, authored_canvas_size: Option<(u32, u32)>) -> (u32, u32) {
    match binding_kind {
        "mfd" => (1600, 900),
        "radar" => (1024, 1024),
        _ => authored_canvas_size.unwrap_or((2048, 1024)),
    }
}

fn authored_canvas_size(canvas_json: &serde_json::Value) -> Option<(u32, u32)> {
    let record = canvas_json.get("_RecordValue_")?;
    let size = record.get("size")?;
    let width = size.get("x")?.as_f64()?;
    let height = size.get("y")?.as_f64()?;
    if width <= 0.0 || height <= 0.0 {
        return None;
    }
    let width = width.round() as u32;
    let height = height.round() as u32;
    if width == 0 || height == 0 {
        return None;
    }
    Some((width, height))
}

/// Parse a GUID string, tolerating surrounding braces and optional hyphens.
pub(super) fn parse_guid(value: &str) -> Option<starbreaker_datacore::starbreaker_common::CigGuid> {
    use starbreaker_datacore::starbreaker_common::CigGuid;
    let trimmed = value.trim().trim_matches('{').trim_matches('}');
    CigGuid::from_str(trimmed).ok()
}

#[cfg(test)]
mod tests;
