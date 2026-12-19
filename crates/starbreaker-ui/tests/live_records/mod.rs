//! Shared resolution of the out-of-repo inputs the guards read — the workspace
//! root, the decompiled DataCore record mirror derived from it — plus the
//! verdict applied when that mirror is absent. Every guard that reaches outside
//! the repo resolves through here ([`workspace_root`] also backs the visual
//! guards' `ships/`-prefixed artifact paths), so one override moves them all.
//!
//! The mirror (`ships/dcb_canvas/libs/foundry/records`) is NOT in this repo: it
//! lives in the workspace directory that *contains* the repo, so every guard
//! reading it has to tolerate its absence (a StarBreaker-only clone, a git
//! worktree, a machine without game data). Tolerating it *silently* is the
//! problem this module exists to fix: "no mirror" and "mirror matches" were the
//! same green.
//!
//! The fix that actually bites is [`REQUIRED_ENV`], NOT the skip message. Be
//! clear-eyed about that: `cargo test` captures a passing test's stderr, so the
//! message below is visible only under `--nocapture` or when some other test
//! fails — a default run still shows nothing, which is exactly the original
//! complaint. The message therefore serves the reader who is already
//! investigating; `UI_REQUIRE_LIVE_RECORDS=1` (set by `scripts/ui_check.sh
//! --full`) is what stops an authoritative tier reporting green on a guard that
//! checked nothing — the vacuous-guard class of `ui-process-improvements.md`
//! T5/ledger 3/61/105, at the skip gate. A tier that claims authority must set
//! it; prose cannot substitute for it.
//!
//! Key items:
//! - [`REQUIRED_ENV`] — the env var that makes an absent mirror fatal.
//! - [`WORKSPACE_ENV`] — the env var that relocates the whole out-of-repo
//!   input set (the default relative walk assumes the repo sits DIRECTLY inside
//!   the workspace that holds `ships/`, which is false in a git worktree).
//! - [`workspace_root`] / [`records_root`] — the out-of-repo paths.
//! - [`absent_verdict`] — the pure skip-or-fail decision (unit-tested below).
//! - [`present_or_report`] — what the guards call: warn-and-skip or panic.

#![allow(dead_code)]

use std::path::{Path, PathBuf};

/// Set to `1` to make every live-record guard FAIL instead of skipping when the
/// record mirror is missing. `scripts/ui_check.sh --full` sets it whenever the
/// workspace tree exists (that tier is authoritative and already depends on the
/// out-of-repo export tree); the TDD tier leaves it unset so the suite still
/// runs without game data.
pub const REQUIRED_ENV: &str = "UI_REQUIRE_LIVE_RECORDS";

/// Overrides [`workspace_root`]. The default walk is relative to this crate
/// (`../../..`), which only resolves when the repo sits directly inside the
/// workspace — from a git worktree it lands in the worktree container instead,
/// so the guards would skip (or, under [`REQUIRED_ENV`], fail) on a machine
/// that does have the data. The override is deliberately the WORKSPACE root and
/// not the mirror path: the live-record guards read several workspace-relative
/// inputs (the mirror, the extracted localization INI), and satisfying one
/// while the others stay unresolved makes the guards report drift that is an
/// artifact of the environment. One override moves them together.
pub const WORKSPACE_ENV: &str = "UI_WORKSPACE_ROOT";

/// The workspace directory that contains this repo — the mirror and the other
/// live-record inputs are siblings of the repo, not part of it, so guard paths
/// resolve one level above the repo root (`crates/starbreaker-ui/../../..`),
/// or at [`WORKSPACE_ENV`] when set.
pub fn workspace_root() -> PathBuf {
    match std::env::var(WORKSPACE_ENV) {
        Ok(explicit) if !explicit.is_empty() => PathBuf::from(explicit),
        _ => PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../..")
            .canonicalize()
            .expect("workspace root should resolve from CARGO_MANIFEST_DIR"),
    }
}

/// Root of the decompiled BuildingBlocks record mirror.
pub fn records_root() -> PathBuf {
    workspace_root().join("ships/dcb_canvas/libs/foundry/records")
}

/// What to do about an absent mirror. Kept as a value so the decision is
/// unit-testable without touching the environment or the filesystem.
#[derive(Debug, PartialEq, Eq)]
pub enum AbsentVerdict {
    /// Run without the guard, after warning.
    Skip(String),
    /// Fail: the caller asked for the guard to be authoritative.
    Fail(String),
}

/// Pure verdict for a missing mirror. `guard` names what is being skipped so
/// the message says which coverage was lost, and both arms name the path so the
/// reader can tell a missing mirror from a mis-sited one.
pub fn absent_verdict(guard: &str, root: &Path, required: bool) -> AbsentVerdict {
    let detail = format!("{guard}: record mirror not found at {}", root.display());
    if required {
        AbsentVerdict::Fail(format!(
            "{detail} — {REQUIRED_ENV}=1 requires it. The mirror is OUT OF REPO (a sibling of the \
             repo, see AGENTS.md §Testing): set {WORKSPACE_ENV} to the workspace that holds \
             `ships/`, or unset {REQUIRED_ENV} to skip this guard instead."
        ))
    } else {
        AbsentVerdict::Skip(format!(
            "SKIP {detail} (checked nothing). The mirror is OUT OF REPO: set {WORKSPACE_ENV} to \
             the workspace that holds `ships/` to run this guard, or set {REQUIRED_ENV}=1 to make \
             a missing mirror a failure."
        ))
    }
}

/// `true` when the mirror root exists and the guard can run. Otherwise applies
/// [`absent_verdict`]: warns and returns `false`, or panics under
/// [`REQUIRED_ENV`].
pub fn present_or_report(guard: &str, root: &Path) -> bool {
    if root.is_dir() {
        return true;
    }
    let required = std::env::var(REQUIRED_ENV).as_deref() == Ok("1");
    match absent_verdict(guard, root, required) {
        AbsentVerdict::Skip(message) => {
            eprintln!("{message}");
            false
        }
        AbsentVerdict::Fail(message) => panic!("{message}"),
    }
}

#[test]
fn absent_mirror_skips_when_not_required() {
    let verdict = absent_verdict("brand palette fixture", Path::new("/nope/records"), false);
    match verdict {
        AbsentVerdict::Skip(message) => {
            assert!(
                message.contains("/nope/records") && message.contains(REQUIRED_ENV),
                "skip message must name the path and the opt-in env var, got {message:?}"
            );
        }
        AbsentVerdict::Fail(message) => panic!("expected a skip, got a failure: {message}"),
    }
}

#[test]
fn absent_mirror_fails_when_required() {
    let verdict = absent_verdict("brand palette fixture", Path::new("/nope/records"), true);
    match verdict {
        AbsentVerdict::Fail(message) => {
            assert!(
                message.contains("brand palette fixture") && message.contains("/nope/records"),
                "failure must name the guard and the path, got {message:?}"
            );
        }
        AbsentVerdict::Skip(message) => {
            panic!("{REQUIRED_ENV}=1 must fail, not skip, got {message}")
        }
    }
}
