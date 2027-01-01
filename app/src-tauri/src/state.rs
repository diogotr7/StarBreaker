use std::collections::HashMap;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use parking_lot::Mutex;

use starbreaker_3d::character::HeadIdentityContext;
use starbreaker_p4k::MappedP4k;
use starbreaker_wwise::{AtlIndex, ExternalSourceIndex};

use crate::audio_commands::LoadedBank;

use crate::datacore_commands::RecordEntry;

pub struct AppState {
    pub p4k: Mutex<Option<Arc<MappedP4k>>>,
    pub dcb_bytes: Mutex<Option<Vec<u8>>>,
    pub export_cancel: Arc<AtomicBool>,
    /// Localization strings from Data\Localization\english\global.ini.
    /// Keys are lowercase for case-insensitive lookup.
    pub localization: Mutex<HashMap<String, String>>,
    /// Lightweight index of all main records for search + tree browsing.
    pub record_index: Mutex<Option<Vec<RecordEntry>>>,
    /// ATL trigger index, built once by audio_init.
    pub atl_index: Mutex<Option<AtlIndex>>,
    /// ATL external-source index, built once by audio_init.
    pub external_source_index: Mutex<Option<ExternalSourceIndex>>,
    /// Lazily-loaded banks (hierarchy + embedded media), keyed by bank filename.
    pub bank_cache: Mutex<HashMap<String, Option<Arc<LoadedBank>>>>,
    /// Maps wwise filename (bnk/wem) to full P4k path (e.g. "Data\\Sounds\\wwise\\English(US)\\Foo.bnk").
    pub wwise_paths: Mutex<HashMap<String, String>>,
    /// Per-gender cached head rig context for the Character Builder.
    /// Keyed by gender_hash value. Built lazily on first preview.
    pub head_contexts: Mutex<HashMap<u32, Arc<HeadIdentityContext>>>,
    /// The `.chf` the user loaded in the Character Builder (`crate::character_file`).
    pub loaded_chf: Mutex<Option<Arc<crate::character_file::LoadedChf>>>,
    /// The textured preview's look of the file the editor shows, and the key
    /// of that file (`crate::character_commands::preview_look_for`).
    pub preview_look: Mutex<Option<(u64, Arc<starbreaker_3d::character::preview_look::PreviewLook>)>>,
    /// The body whose area the user chooses in the Planets section.
    pub area_view: crate::planet_area_commands::AreaView,
    /// Stops the count of the objects of an area that runs now.
    pub object_count_stop: crate::planet_area_commands::ObjectCountStop,
}

impl AppState {
    pub fn new() -> Self {
        Self {
            p4k: Mutex::new(None),
            dcb_bytes: Mutex::new(None),
            export_cancel: Arc::new(AtomicBool::new(false)),
            localization: Mutex::new(HashMap::new()),
            record_index: Mutex::new(None),
            atl_index: Mutex::new(None),
            external_source_index: Mutex::new(None),
            bank_cache: Mutex::new(HashMap::new()),
            wwise_paths: Mutex::new(HashMap::new()),
            head_contexts: Mutex::new(HashMap::new()),
            loaded_chf: Mutex::new(None),
            preview_look: Mutex::new(None),
            area_view: Arc::new(Mutex::new(None)),
            object_count_stop: Default::default(),
        }
    }
}

/// Parse a global.ini localization file into a key→value map.
/// Keys are lowercased for case-insensitive lookup.
pub fn parse_localization(data: &[u8]) -> HashMap<String, String> {
    let text = String::from_utf8_lossy(data);
    let mut map = HashMap::new();
    for line in text.lines() {
        // Skip BOM, empty lines, comments
        let line = line.trim_start_matches('\u{feff}').trim();
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            map.insert(key.trim().to_lowercase(), value.trim().to_string());
        }
    }
    map
}
