//! Exports the decal picture of a tint palette: [`export`] writes it and
//! returns the path it is stored under.
use super::*;

/// The picture with the channels that the game's sampler gives. The red, green
/// and blue are the masks of stencil colours 1, 2 and 3 (`CalcStencilParams` in
/// the shader include `stencilLib`), and one shader graph reads the pictures of
/// all palettes, so the graph cannot leave out a channel. The package image of a
/// one-channel file is grey; the palette gets a PNG of its own, with 0 in green
/// and blue (WOR-4855).
pub(super) fn export(
    files: &mut OutputFiles,
    p4k: &MappedP4k,
    png_cache: &mut PngCache,
    texture_cache: &mut HashMap<(String, TextureFlavor, TextureContainer), String>,
    source: &str,
    texture_mip: u32,
    existing_asset_paths: Option<&ExistingAssetPaths>,
    texture_container: TextureContainer,
) -> Option<String> {
    if !crate::pipeline::is_one_channel(p4k, source) {
        return export_texture_asset(
            files,
            p4k,
            png_cache,
            texture_cache,
            source,
            TextureFlavor::Generic,
            texture_mip,
            existing_asset_paths,
            texture_container,
        );
    }
    let red = insert_stem_suffix(&normalize_source_path(p4k, source), "_red");
    let path = texture_relative_path_from_normalized(&red, TextureFlavor::Generic, texture_mip, TextureContainer::Png);
    if let Some(existing) = existing_asset(existing_asset_paths, &path) {
        return Some(existing);
    }
    let png = crate::pipeline::load_red_texture(p4k, source, texture_mip)?;
    Some(insert_binary_file(files, path, png))
}
