//! Native Blend phase logging and the summary of slow mesh asset writes.

use std::fmt::{self, Write};
use std::time::Duration;

use super::BuiltBlendAsset;

pub(super) const SLOW_MESH: Duration = Duration::from_millis(500);

pub(super) struct MeshFileTiming {
    pub faces: u64,
    pub cut: Duration,
    pub write: Duration,
    pub pack: Duration,
}

/// Linux reports both values in KiB. A missing sample stays explicitly unavailable.
fn process_ram() -> (Option<u64>, Option<u64>) {
    let Ok(status) = std::fs::read_to_string("/proc/self/status") else {
        return (None, None);
    };
    let value = |field: &str| {
        status.lines().find_map(|line| {
            line.strip_prefix(field)?.split_whitespace().next()?.parse().ok()
        })
    };
    (value("VmRSS:"), value("VmHWM:"))
}

pub(super) fn log_phase(message: fmt::Arguments<'_>) {
    if log::log_enabled!(log::Level::Info) {
        let (rss, peak) = process_ram();
        let kib = |value: Option<u64>| value.map_or_else(|| "unavailable".to_string(), |n| n.to_string());
        log::info!("[timing][blend] {message} rss_kib={} peak_kib={}", kib(rss), kib(peak));
    }
}

pub(super) fn log_mesh_files(assets: &[BuiltBlendAsset]) {
    if !log::log_enabled!(log::Level::Info) {
        return;
    }
    let mut summary = String::new();
    for asset in assets {
        if let Some(timing) = &asset.timing {
            let _ = write!(
                summary, " {:?} (faces={} cut={:.3}s write={:.3}s pack={:.3}s)",
                asset.relative_path, timing.faces, timing.cut.as_secs_f64(),
                timing.write.as_secs_f64(), timing.pack.as_secs_f64(),
            );
        }
    }
    if !summary.is_empty() {
        log_phase(format_args!("slow mesh files:{summary}"));
    }
}
