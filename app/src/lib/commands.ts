import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type { DnaInput, Gender } from "./dna";

export interface DiscoverResult {
  path: string;
  source: string;
}

export interface FileDirEntry {
  kind: "file";
  name: string;
  compressed_size: number;
  uncompressed_size: number;
}

export interface DirectoryDirEntry {
  kind: "directory";
  name: string;
}

export type DirEntry = FileDirEntry | DirectoryDirEntry;

export interface P4kSearchResult {
  path: string;
  uncompressed_size: number;
  /** Unix seconds since epoch (decoded from the ZIP DOS timestamp on the
   *  Rust side). 0 means unset / invalid. */
  modified_unix: number;
}

export interface P4kSearchResponse {
  results: P4kSearchResult[];
  total: number;
}

export interface LoadProgress {
  fraction: number;
  message: string;
}

export interface SystemPalette {
  scheme: string;
  background: string;
  foreground: string;
  accent: string;
  success: string;
  warning: string;
  danger: string;
}

export interface AppVersion {
  version: string;
}

/** Get app version information including commit SHA as semver build metadata. */
export async function getAppVersion(): Promise<AppVersion> {
  return invoke<AppVersion>("get_app_version");
}

/** Get the OS system theme (dark/light, accent, palette). */
export async function getSystemTheme(): Promise<SystemPalette> {
  return invoke<SystemPalette>("get_system_theme");
}

/** Listen for OS theme changes. */
export function onSystemThemeChanged(
  callback: (palette: SystemPalette) => void,
): Promise<UnlistenFn> {
  return listen<SystemPalette>("system-theme-changed", (event) => {
    callback(event.payload);
  });
}

/** Discover all Data.p4k installations across channels. */
export async function discoverP4k(): Promise<DiscoverResult[]> {
  return invoke<DiscoverResult[]>("discover_p4k");
}

export interface P4kInfo {
  entry_count: number;
  total_bytes: number;
}

/** Open a P4k file and load it into the backend. */
export async function openP4k(path: string): Promise<P4kInfo> {
  return invoke<P4kInfo>("open_p4k", { path });
}

/** List directory contents from the loaded P4k. */
export async function listDir(path: string): Promise<DirEntry[]> {
  return invoke<DirEntry[]>("list_dir", { path });
}

/** Search file paths from the loaded P4k. */
/**
 * Search the loaded P4k.
 *
 * `limit`: max results to materialize (truncates after sort). Omit / pass
 * `undefined` to load all matches. The response's `total` is always the
 * true match count regardless of `limit`.
 */
export async function p4kSearch(
  query: string,
  limit?: number,
): Promise<P4kSearchResponse> {
  return invoke<P4kSearchResponse>("p4k_search", { query, limit });
}

/** List only subdirectory names under a path (fast). */
export async function listSubdirs(path: string): Promise<string[]> {
  return invoke<string[]>("list_subdirs", { path });
}

/** Open a file picker for Data.p4k. Returns the selected path or null. */
export async function browseP4k(): Promise<string | null> {
  const { open } = await import("@tauri-apps/plugin-dialog");
  const result = await open({
    title: "Select Data.p4k",
    filters: [{ name: "P4K Archive", extensions: ["p4k"] }],
    multiple: false,
    directory: false,
  });
  return result ?? null;
}

/** Listen for progress events during P4k loading. */
export function onLoadProgress(
  callback: (progress: LoadProgress) => void,
): Promise<UnlistenFn> {
  return listen<LoadProgress>("load-progress", (event) => {
    callback(event.payload);
  });
}

// ── Export types ──

export interface EntityDto {
  name: string;
  id: string;
  display_name: string | null;
  is_npc_or_internal: boolean;
  armor_type: string | null;
}

export interface CategoryDto {
  name: string;
  entities: EntityDto[];
}

export interface ExportRequest {
  geometry_tag?: string;
  record_ids: string[];
  names: string[];
  output_dir: string;
  lod: number;
  mip: number;
  export_kind: string;
  material_mode: string;
  include_attachments: boolean;
  include_interior: boolean;
  include_lights: boolean;
  threads: number;
  overwrite_existing_assets: boolean;
  include_nodraw: boolean;
  include_animations: boolean;
  include_object_type_directory: boolean;
}

export interface ExportProgress {
  current: number;
  total: number;
  fraction: number;
  entity_name: string;
  entity_id: string;
  stage: string;
  error: string | null;
}

export interface ExportDone {
  success: number;
  errors: number;
  succeeded_ids: string[];
}

export interface SocpakDto {
  path: string;
  category: string;
  subcategory: string;
}

export interface SocpakHierarchyRequest {
  socpak_paths: string[];
}

export interface SocpakHierarchyNode {
  path: string;
  name: string;
  entity_name: string | null;
  class_name: string | null;
  depth: number;
  mesh_count: number;
  light_count: number;
  children: SocpakHierarchyNode[];
}

export interface SocpakExportRequest {
  socpak_paths: string[];
  output_dir: string;
  lod: number;
  mip: number;
  material_mode: string;
  include_lights: boolean;
  overwrite_existing_assets: boolean;
  include_nodraw: boolean;
  socpak_path_filter?: string[] | null;
}

export interface SocpakExportDone {
  file_count: number;
  package_names: string[];
}

export interface SocpakExportProgress {
  current: number;
  total: number;
  fraction: number;
  socpak_path: string;
  package_name: string;
  stage: string;
  files_written: number;
  files_total: number;
  error: string | null;
}

// ── Export commands ──

/** Scan DataCore for entity categories. Requires P4k to be loaded. */
export async function scanCategories(): Promise<CategoryDto[]> {
  return invoke<CategoryDto[]>("scan_categories");
}

/** Start batch export. Progress reported via events. */
export async function startExport(request: ExportRequest): Promise<void> {
  return invoke<void>("start_export", { request });
}

/** Cancel an in-progress export. */
export async function cancelExport(): Promise<void> {
  return invoke<void>("cancel_export");
}

/** List socpak archive paths, optionally filtered by substring. */
export async function scanSocpaks(query = ""): Promise<SocpakDto[]> {
  return invoke<SocpakDto[]>("scan_socpaks", { query: query || null });
}

/** Crawl selected socpaks and their inherited child containers. */
export async function inspectSocpakHierarchy(
  request: SocpakHierarchyRequest,
): Promise<SocpakHierarchyNode[]> {
  return invoke<SocpakHierarchyNode[]>("inspect_socpak_hierarchy", { request });
}

/** Export selected socpaks as a decomposed Blender package. */
export async function exportSocpaks(
  request: SocpakExportRequest,
): Promise<SocpakExportDone> {
  return invoke<SocpakExportDone>("export_socpaks", { request });
}

/** Listen for socpak export progress. */
export function onSocpakExportProgress(
  callback: (progress: SocpakExportProgress) => void,
): Promise<UnlistenFn> {
  return listen<SocpakExportProgress>("socpak-export-progress", (event) => {
    callback(event.payload);
  });
}

/** A star, planet or moon with the bodies that go around it. */
export interface PlanetBody {
  id: string;
  name: string;
  /** "star", "planet" or "moon"; null when the game data does not say. */
  kind: string | null;
  /** Why the body cannot be exported. */
  blocked: string | null;
  /** Whether the user can choose an area of it. */
  has_areas: boolean;
  children: PlanetBody[];
}

export interface PlanetSystem {
  id: string;
  bodies: PlanetBody[];
}

export interface PlanetExportDone {
  /** Ids of the bodies that have a package now. */
  exported: string[];
  /** "<id>: <cause>" of each body that failed. */
  errors: string[];
}

/** Every star system of the game data as a tree. */
export async function planetList(): Promise<PlanetSystem[]> {
  return invoke<PlanetSystem[]>("planet_list");
}

/** One area of a planet or moon: the numbers of `starbreaker planet export --at --width --detail`, in degrees and metres. */
export interface PlanetArea {
  latitude: number;
  longitude: number;
  width: number;
  /** Metres between two points; null for the finest detail that fits. */
  detail: number | null;
}

/** The objects of an area: the options `--objects` and `--ground-cover-width`, in metres. */
export interface PlanetObjects {
  rocks: boolean;
  trees: boolean;
  plants: boolean;
  /** Of the square with ground cover; null for the whole area, 0 for none. */
  ground_cover_width: number | null;
}

/** An area to export with its objects. */
export interface ChosenArea extends PlanetArea {
  objects: PlanetObjects;
}

export interface PlanetPlace {
  name: string;
  /** Tells places with one name apart. */
  entity: string;
  latitude: number;
  longitude: number;
}

/** Where a player is on a body. */
export interface PlanetPlayerPlace {
  /** Id of the body. */
  body: string;
  /** Name of the body. */
  name: string;
  latitude: number;
  longitude: number;
}

/** What the choice of an area needs to know of a body. Lengths are in metres. */
export interface PlanetAreaBody {
  radius: number;
  /** The widest area that it can have. */
  widest: number;
  /** What a package with objects does not have. */
  objects_note: string;
  places: PlanetPlace[];
}

/** What the export of an area costs. Lengths are in metres, sizes in bytes. */
export interface PlanetAreaCost {
  points: number;
  /** Between two points. */
  step: number;
  /** What the ground of the game has: a smaller step shows nothing new. */
  finest_step: number;
  /** Main memory that Blender needs. */
  memory: number;
  /** Size of the Blender file. */
  file: number;
  /** Why the area cannot be exported. */
  blocked: string | null;
}

/** How many objects the export of an area has. If they are blocked, the count stopped early and there are more. */
export interface PlanetObjectCount {
  /** The number for each chosen kind, by its name. */
  kinds: Record<string, number>;
  objects: number;
  /** Bytes of main memory that Blender needs for them, with the ground not counted. */
  memory: number;
  /** Why they cannot be exported. */
  blocked: string | null;
}

// A body that opens waits for the one before it to close.
let lastAreaCall: Promise<unknown> = Promise.resolve();
function inOrder<T>(call: () => Promise<T>): Promise<T> {
  const next = lastAreaCall.then(call, call);
  lastAreaCall = next;
  return next;
}

/** Read the ground of a body. It stays in memory until `planetAreaClose`. */
export function planetAreaOpen(body: string): Promise<PlanetAreaBody> {
  return inOrder(() => invoke<PlanetAreaBody>("planet_area_open", { body }));
}

export function planetAreaClose(): Promise<void> {
  return inOrder(() => invoke<void>("planet_area_close"));
}

/** The open body as a PNG: longitude -180 to 180 across, latitude 90 to -90 down. */
export async function planetAreaGlobe(body: string): Promise<Blob> {
  return new Blob([await invoke<ArrayBuffer>("planet_area_globe", { body })], { type: "image/png" });
}

/** An area of the open body from above as a PNG, north at the top. */
export async function planetAreaPreview(body: string, area: PlanetArea): Promise<Blob> {
  return new Blob([await invoke<ArrayBuffer>("planet_area_preview", { body, area })], { type: "image/png" });
}

export async function planetAreaCost(body: string, area: PlanetArea): Promise<PlanetAreaCost> {
  return invoke<PlanetAreaCost>("planet_area_cost", { body, area });
}

/** Count the objects of an area of the open body. A new count stops the one before it; null when no kind is chosen. */
export async function planetAreaObjects(body: string, area: ChosenArea): Promise<PlanetObjectCount | null> {
  return invoke<PlanetObjectCount | null>("planet_area_objects", { body, area });
}

/** The place of a player in the position text of the game. It can be on another body than `body`. */
export async function planetAreaPlayer(body: string, text: string): Promise<PlanetPlayerPlace> {
  return invoke<PlanetPlayerPlace>("planet_area_player", { body, text });
}

/** A body of an export job; `area` is null for the whole body. */
export interface PlanetBodyExport {
  id: string;
  area: ChosenArea | null;
}

/** Export stars, planets and moons. Resolves when the job ends; `cancelExport` stops it. */
export async function planetExport(bodies: PlanetBodyExport[], outputDir: string): Promise<PlanetExportDone> {
  return invoke<PlanetExportDone>("planet_export", { bodies, outputDir });
}

/** Listen for the progress of `planetExport`. */
export function onPlanetExportProgress(
  callback: (progress: ExportProgress) => void,
): Promise<UnlistenFn> {
  return listen<ExportProgress>("planet-export-progress", (event) => {
    callback(event.payload);
  });
}

/** Listen for export progress events. */
export function onExportProgress(
  callback: (progress: ExportProgress) => void,
): Promise<UnlistenFn> {
  return listen<ExportProgress>("export-progress", (event) => {
    callback(event.payload);
  });
}

/** Listen for export completion. */
export function onExportDone(
  callback: (result: ExportDone) => void,
): Promise<UnlistenFn> {
  return listen<ExportDone>("export-done", (event) => {
    callback(event.payload);
  });
}

/** Open a folder picker for the export output directory. */
export async function browseOutputDir(): Promise<string | null> {
  const { open } = await import("@tauri-apps/plugin-dialog");
  const result = await open({
    title: "Select output directory",
    directory: true,
    multiple: false,
  });
  return result ?? null;
}

export interface BlenderAddonTarget {
  blender_version: string;
  addons_path: string;
  state: "install" | "installed" | "upgrade";
  installed_version: string | null;
}

export interface BlenderAddonTargets {
  current_version: string;
  targets: BlenderAddonTarget[];
  blender_running: boolean;
  incompatible_blender_found: boolean;
}

export async function listBlenderAddonTargets(): Promise<BlenderAddonTargets> {
  return invoke<BlenderAddonTargets>("list_blender_addon_targets");
}

export async function installBlenderAddon(
  targetPath: string,
): Promise<BlenderAddonTargets> {
  return invoke<BlenderAddonTargets>("install_blender_addon", { targetPath });
}

export async function uninstallBlenderAddon(
  targetPath: string,
): Promise<BlenderAddonTargets> {
  return invoke<BlenderAddonTargets>("uninstall_blender_addon", { targetPath });
}

export async function reloadBlenderAddon(): Promise<string> {
  return invoke<string>("reload_blender_addon");
}

// ── DataCore types ──

export interface SearchResultDto {
  name: string;
  struct_type: string;
  path: string;
  id: string;
}

export interface TreeFolderEntry {
  kind: "folder";
  name: string;
}

export interface TreeRecordEntry {
  kind: "record";
  name: string;
  struct_type: string;
  id: string;
}

export type TreeEntryDto = TreeFolderEntry | TreeRecordEntry;

export interface RecordDto {
  name: string;
  struct_type: string;
  path: string;
  id: string;
  json: string;
}

// ── DataCore commands ──

/** Search records by name substring. Returns up to 500 results. */
export async function dcSearch(query: string): Promise<SearchResultDto[]> {
  return invoke<SearchResultDto[]>("dc_search", { query });
}

/** List tree entries (folders + records) at a given path. */
export async function dcListTree(path: string): Promise<TreeEntryDto[]> {
  return invoke<TreeEntryDto[]>("dc_list_tree", { path });
}

/** Get a record's full data for the property inspector. */
export async function dcGetRecord(recordId: string): Promise<RecordDto> {
  return invoke<RecordDto>("dc_get_record", { recordId });
}

/** Export a record as JSON, saving to the given path. */
export async function dcExportJson(recordId: string, outputPath: string): Promise<void> {
  return invoke<void>("dc_export_json", { recordId, outputPath });
}

/** Export a record as XML, saving to the given path. */
export async function dcExportXml(recordId: string, outputPath: string): Promise<void> {
  return invoke<void>("dc_export_xml", { recordId, outputPath });
}

/** Export all records under a folder path. Returns count of exported records. */
export async function dcExportFolder(
  pathPrefix: string,
  format: "json" | "xml",
  outputDir: string,
): Promise<number> {
  return invoke<number>("dc_export_folder", { pathPrefix, format, outputDir });
}

/** Export an explicit list of records (by ID) into `outputDir`. Files land
 *  flat, named after each record's `file_name` field. */
export async function dcExportRecords(
  ids: string[],
  format: "json" | "xml",
  outputDir: string,
): Promise<number> {
  return invoke<number>("dc_export_records", { ids, format, outputDir });
}

export interface BacklinkDto {
  name: string;
  id: string;
}

/** Get records that reference the given record. */
export async function dcGetBacklinks(recordId: string): Promise<BacklinkDto[]> {
  return invoke<BacklinkDto[]>("dc_get_backlinks", { recordId });
}

// ── Audio types ──

export interface AudioInitResult {
  trigger_count: number;
  bank_count: number;
  external_source_count: number;
}

export interface AudioBankResult {
  name: string;
  trigger_count: number;
}

export interface AudioEntityResult {
  name: string;
  record_path: string;
  trigger_count: number;
}

export interface AudioTriggerResult {
  trigger_name: string;
  bank_name: string;
  duration_type: string;
  radius_max: number | null;
}

export interface AudioTriggerDetail {
  trigger_name: string;
  bank_name: string;
  duration_type: string;
  sound_count: number;
}

export interface AudioSoundResult {
  media_id: number;
  label: string;
  source_type: string;
  bank_name: string;
  path_description: string;
  media_path: string | null;
  playable: boolean;
}

export interface AudioExportInfo {
  extension: string;
}

// ── Audio commands ──

/** Build ATL index from P4k. Called once, cached. */
export async function audioInit(): Promise<AudioInitResult> {
  return invoke<AudioInitResult>("audio_init");
}

/** Search DataCore for entities with audio triggers matching query. */
export async function audioSearchEntities(query: string): Promise<AudioEntityResult[]> {
  return invoke<AudioEntityResult[]>("audio_search_entities", { query });
}

/** Search ATL index by trigger name substring. */
export async function audioSearchTriggers(query: string): Promise<AudioTriggerResult[]> {
  return invoke<AudioTriggerResult[]>("audio_search_triggers", { query });
}

/** Search ATL external sources by source name or WEM path. */
export async function audioSearchExternalSources(query: string): Promise<AudioTriggerDetail[]> {
  return invoke<AudioTriggerDetail[]>("audio_search_external_sources", { query });
}

/** List all soundbanks with trigger counts. */
export async function audioListBanks(): Promise<AudioBankResult[]> {
  return invoke<AudioBankResult[]>("audio_list_banks");
}

/** Get all triggers for a specific bank. */
export async function audioBankTriggers(bankName: string): Promise<AudioTriggerDetail[]> {
  return invoke<AudioTriggerDetail[]>("audio_bank_triggers", { bankName });
}

/** List all media in a bank by scanning HIRC directly (bypasses event resolution). */
export async function audioBankMedia(bankName: string): Promise<AudioSoundResult[]> {
  return invoke<AudioSoundResult[]>("audio_bank_media", { bankName });
}

/** Get all triggers for a specific entity, with resolved sound counts. */
export async function audioEntityTriggers(entityName: string): Promise<AudioTriggerDetail[]> {
  return invoke<AudioTriggerDetail[]>("audio_entity_triggers", { entityName });
}

/** Resolve a trigger to its leaf sounds via ATL -> bank -> HIRC. */
export async function audioResolveTrigger(triggerName: string): Promise<AudioSoundResult[]> {
  return invoke<AudioSoundResult[]>("audio_resolve_trigger", { triggerName });
}

/** Resolve an ATL external source to its WEM path. */
export async function audioResolveExternalSource(sourceName: string, language: string): Promise<AudioSoundResult[]> {
  return invoke<AudioSoundResult[]>("audio_resolve_external_source", { sourceName, language });
}

/** Decode a WEM to Ogg bytes for browser playback. */
export async function audioDecodeWem(
  mediaId: number,
  sourceType: string,
  bankName: string,
  mediaPath?: string | null,
): Promise<number[]> {
  return invoke<number[]>("audio_decode_wem", { mediaId, sourceType, bankName, mediaPath });
}

/** Get recommended export extension for a media file (ogg for Vorbis, else wem). */
export async function audioExportInfo(
  mediaId: number,
  sourceType: string,
  bankName: string,
  mediaPath?: string | null,
): Promise<AudioExportInfo> {
  return invoke<AudioExportInfo>("audio_export_info", { mediaId, sourceType, bankName, mediaPath });
}

/** Export a media file to disk, decoding Vorbis to OGG when applicable. */
export async function audioExportMedia(
  mediaId: number,
  sourceType: string,
  bankName: string,
  mediaPath: string | null | undefined,
  outputPath: string,
): Promise<void> {
  return invoke<void>("audio_export_media", {
    mediaId,
    sourceType,
    bankName,
    mediaPath,
    outputPath,
  });
}

export interface FolderExtractProgress {
  current: number;
  total: number;
  name: string;
}

/** Listen for folder extract progress events. */
export function onFolderExtractProgress(
  callback: (progress: FolderExtractProgress) => void,
): Promise<UnlistenFn> {
  return listen<FolderExtractProgress>("folder-extract-progress", (event) => {
    callback(event.payload);
  });
}

/** Extract files under a P4k folder path to disk. Optional filter by extension (e.g. "mtl,xml"). */
export async function extractP4kFolder(
  pathPrefix: string,
  outputDir: string,
  filter?: string,
): Promise<number> {
  return invoke<number>("extract_p4k_folder", { pathPrefix, outputDir, filter: filter ?? null });
}

/** Extract an explicit list of P4k file paths to disk, preserving each file's
 *  full P4k path under `outputDir`. Emits the same `folder-extract-progress`
 *  events as `extractP4kFolder`. */
export async function extractP4kPaths(paths: string[], outputDir: string): Promise<number> {
  return invoke<number>("extract_p4k_paths", { paths, outputDir });
}

// ── Raw file access ──

/** Read a raw file from the P4K. */
export async function readP4kFile(path: string): Promise<ArrayBuffer> {
  const bytes = await invoke<number[]>("read_p4k_file", { path });
  return new Uint8Array(bytes).buffer;
}

// ── Geometry preview ──

/** Generate a GLB preview for a geometry file. Returns raw GLB bytes. */
export async function previewGeometry(path: string): Promise<ArrayBuffer> {
  const bytes = await invoke<number[]>("preview_geometry", { path });
  return new Uint8Array(bytes).buffer;
}

// ── XML preview ──

/** Decode a CryXMLB file and return formatted XML text. */
export async function previewXml(path: string): Promise<string> {
  return invoke<string>("preview_xml", { path });
}

// ── DDS preview ──

export interface DdsPreviewResult {
  png: number[];
  width: number;
  height: number;
  mip_level: number;
  mip_count: number;
}

/** Decode a DDS texture and return PNG bytes + metadata. */
export async function previewDds(
  path: string,
  mip?: number,
): Promise<DdsPreviewResult> {
  return invoke<DdsPreviewResult>("preview_dds", { path, mip: mip ?? null });
}

/** Save a DDS texture from P4K as a PNG file to disk. */
export async function exportDdsPng(
  path: string,
  outputPath: string,
  mip?: number,
): Promise<void> {
  return invoke<void>("export_dds_png", { path, outputPath, mip: mip ?? null });
}

/** Extract a single file from P4K to disk. */
export async function extractP4kFile(
  path: string,
  outputPath: string,
): Promise<void> {
  return invoke<void>("extract_p4k_file", { path, outputPath });
}

// ── Character builder ──

/** Build a head GLB preview from DNA. `full` includes eyes/teeth.
 *  The Rust command returns raw bytes via `ipc::Response`, so `invoke`
 *  resolves directly to an ArrayBuffer (no JSON `number[]` round-trip). */
export async function dnaPreviewGlb(dna: DnaInput, full: boolean): Promise<ArrayBuffer> {
  return invoke<ArrayBuffer>("dna_preview_glb", { dna, full });
}

/** The highest head id a face-part blend can name for `gender` (read from
 *  the head .dna's variant records). */
export async function dnaHeadIdMax(gender: Gender): Promise<number> {
  return invoke<number>("dna_head_id_max", { gender });
}

/** Build the DNA's .chf and write it to `path` (chosen via the save dialog). */
export async function dnaExportChfTo(dna: DnaInput, path: string): Promise<void> {
  return invoke<void>("dna_export_chf_to", { dna, path });
}

/** Build the head GLB and write it to `path` (chosen via the save dialog). */
export async function dnaExportGlbTo(
  dna: DnaInput,
  full: boolean,
  path: string,
): Promise<void> {
  return invoke<void>("dna_export_glb_to", { dna, full, path });
}

/** One customizer item feature (hair, brows, beard) or another item of the file. */
export interface ChfItemRow {
  /** The feature's localized name; empty for an item of no feature. */
  feature: string;
  port: string;
  /** Class name; empty: the port is empty. */
  class: string;
  /** Display name (DataCore), else the class name. */
  name: string;
}

export interface ChfPatternRow {
  feature: string;
  /** Image file stem; empty: no image. */
  image: string;
}

export interface ChfColourRow {
  material: string;
  name: string;
  /** sRGB RGBA, 0..1. */
  rgba: [number, number, number, number];
}

/** What a character file holds (`starbreaker_3d::character::file_summary`). */
export interface ChfSummary {
  gender: Gender;
  version: number;
  items: ChfItemRow[];
  other_items: ChfItemRow[];
  patterns: ChfPatternRow[];
  colours: ChfColourRow[];
}

export interface LoadedChf {
  path: string;
  dna: DnaInput;
  summary: ChfSummary;
}

/** Read a .chf and keep the whole file as the editor's character. */
export async function chfLoad(path: string): Promise<LoadedChf> {
  return invoke<LoadedChf>("chf_load", { path });
}

/** Forget the loaded character (the editor uses the game's default file). */
export async function chfUnload(): Promise<void> {
  return invoke<void>("chf_unload");
}

/** The game's saved-character folder beside the open Data.p4k, if any. */
export async function chfDefaultFolder(): Promise<string | null> {
  return invoke<string | null>("chf_default_folder");
}

export type ChoiceSetKind = "file" | "selected" | "all";

export interface CharacterExportRequest {
  output_dir: string;
  package: string;
  dna: DnaInput;
  texture_mip: number;
  /** Catalogue classes to wear; empty: naked. */
  wear: string[];
  choices: ChoiceSetKind;
  styles: string[];
}

export interface CharacterExportResult {
  ok: boolean;
  scene: string;
  created: boolean;
  written: number;
  kept: number;
  not_worn: string[];
  error: string | null;
}

/** Start "Export to Blender" (progress: `export-progress` / `export-done`). */
export async function characterExportBlender(request: CharacterExportRequest): Promise<void> {
  return invoke<void>("character_export_blender", { request });
}

/** Listen for the result of "Export to Blender". */
export function onCharacterExportResult(
  callback: (result: CharacterExportResult) => void,
): Promise<UnlistenFn> {
  return listen<CharacterExportResult>("character-export-result", (event) => {
    callback(event.payload);
  });
}

export interface OutfitSet {
  key: string;
  pieces: string[];
  names: string[];
}

/** The armour sets of the export root's catalogue for a sex. */
export async function characterCatalogue(outputDir: string, gender: Gender): Promise<OutfitSet[]> {
  return invoke<OutfitSet[]>("character_catalogue", { outputDir, gender });
}

export interface ChoiceSlotEstimate {
  id: string;
  label: string;
  kind: string;
  options: number;
  written: number;
  bytes: number;
}

export interface ChoiceEstimate {
  written: number;
  bytes: number;
  slots: ChoiceSlotEstimate[];
}

/** Count and estimated size of a face choice set for the editor's character. */
export async function characterChoicesEstimate(
  dna: DnaInput,
  choices: ChoiceSetKind,
  styles: string[],
): Promise<ChoiceEstimate> {
  return invoke<ChoiceEstimate>("character_choices_estimate", { dna, choices, styles });
}

export interface ExpressionSet {
  emotion: string;
  variations: number[];
}

/** List idle face-anim emotions + variations for a gender. */
export async function dnaListExpressions(gender: Gender): Promise<ExpressionSet[]> {
  return invoke<ExpressionSet[]>("dna_list_expressions", { gender });
}

/** Build a looping expression-animation GLB. Returns a raw ArrayBuffer (the
 *  Rust command returns ipc::Response, so invoke resolves to an ArrayBuffer). */
export async function dnaExpressionAnimGlb(
  dna: DnaInput,
  emotion: string,
  variation: number,
  intensity: number,
): Promise<ArrayBuffer> {
  return invoke<ArrayBuffer>("dna_expression_anim_glb", { dna, emotion, variation, intensity });
}
