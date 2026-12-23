//! Exports the projector (gobo) image of a light: [`export`] writes it and
//! returns the path it is stored under.
use super::*;

/// An EXR for an HDR (BC6H) source, which keeps values above 1.0; else a PNG;
/// else a white PNG.
pub(super) fn export(
    files: &mut OutputFiles,
    p4k: &MappedP4k,
    png_cache: &mut PngCache,
    texture_cache: &mut HashMap<(String, TextureFlavor, TextureContainer), String>,
    source: &str,
    texture_mip: u32,
    existing_asset_paths: Option<&ExistingAssetPaths>,
) -> Option<String> {
    let normalized = normalize_source_path(p4k, source);
    let exr_path = replace_extension(&normalized, ".exr");
    if let Some(existing) = existing_asset(existing_asset_paths, &exr_path) {
        return Some(existing);
    }
    if let Some(exr) = export_gobo_as_exr(p4k, source, texture_mip) {
        return Some(insert_binary_file(files, exr_path, exr));
    }
    if let Some(stored) = export_texture_asset(
        files,
        p4k,
        png_cache,
        texture_cache,
        source,
        TextureFlavor::Generic,
        texture_mip,
        existing_asset_paths,
        TextureContainer::Png,
    ) {
        return Some(stored);
    }
    log::warn!(
        "Failed to export projector texture '{source}' (EXR and PNG both failed). Using white PNG fallback."
    );
    Some(insert_binary_file(files, replace_extension(&normalized, ".png"), create_white_png_fallback()))
}
