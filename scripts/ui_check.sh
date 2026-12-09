#!/usr/bin/env bash
# Standard starbreaker-ui check battery (crates/starbreaker-ui/docs/ui-process-improvements.md item 4).
#
# Default (TDD tier) — run after every red/green cycle:
#   example compile check + the WHOLE starbreaker-ui test suite (lib + every
#   integration test target: guards, swf_*, pipeline_ir, brand palettes, …).
#   The two export-coupled visual guards (whole-image colour + custom-shape)
#   are skipped here via UI_SKIP_VISUAL_GUARD=1 — they need a fresh export and
#   run only in --full. Running the whole suite is what catches compile errors
#   and logic regressions in targets the old hand-picked list silently skipped
#   (e.g. swf_phase5_wiring + the pipeline_ir slot-9 regression, 2026-06-13).
#
# --full (workstream-boundary tier) — adds:
#   the export-coupled visual guards run AUTHORITATIVELY (no skip env),
#   the live-record guards made MANDATORY on a machine that has the workspace
#   tree (UI_REQUIRE_LIVE_RECORDS=1 — they skip-if-missing by default and would
#   otherwise report green on a deleted or mis-sited record mirror),
#   freeze + artifact validators, starbreaker-3d lib tests, and the
#   font-size harness (crates/starbreaker-ui/docs/ui-font-size-harness.md) against UI_CHECK_SCENE.
#
# Environment:
#   UI_CHECK_SCENE   scene.json used for the --full font harness replay.
#                    Default: the Clipper LOD1 interior scene (it carries the
#                    medical/door/annunciator bindings the font baseline
#                    covers; the LOD0 cockpit scene does NOT).
#   UI_WORKSPACE_ROOT
#                    workspace dir holding the live-record guards' OUT-OF-REPO
#                    inputs (the `ships/` record mirror, the extracted
#                    localization INI). Their own relative walk misses it from
#                    a git worktree — --full defaults this to $EXPORT_ROOT's
#                    parent. Override the workspace, never one input: a
#                    half-resolved input set makes the guards report drift that
#                    is an artifact of the environment.
set -euo pipefail
# Emit a DISTINCT final marker on every exit AND persist it to a marker file the
# pre-commit UI gate reads. Two problems it solves:
#   1. Piping the run through `| tail`/`| grep` (common) reports the FILTER's
#      exit code (0), so a real failure looks green and a background-task
#      notification says "exit code 0" on a failing run (ledger 89). The console
#      marker survives the pipe, so the pass/fail signal is unambiguous.
#   2. The marker FILE ($git-dir/ui-check-marker) lets the pre-commit gate
#      (scripts/hooks/pre-commit-ui-gate) refuse to commit renderer/script/mcp
#      changes unless the LAST ui_check was genuinely green and recent — a
#      remembered exit code can never be trusted again.
# The console output is unchanged: this trap still prints the FAILED line on
# failure, and "ui_check: ALL GREEN" stays a plain echo at the end on success.
# A marker-file write error must NEVER flip the script's own exit status.
_ui_check_marker() {
  local rc=$?
  local status
  if [[ $rc -eq 0 ]]; then
    status="ui_check: ALL GREEN"
  else
    status="ui_check: FAILED (exit $rc)"
    echo
    echo "$status — see output above"
  fi
  local git_dir head
  if git_dir="$(git rev-parse --git-dir 2>/dev/null)"; then
    head="$(git rev-parse HEAD 2>/dev/null || echo unknown)"
    # A swallowed write leaves a stale/absent marker that silently BLOCKS the
    # next UI/script commit with no diagnostic (bit executors twice this arc).
    # Warn to stderr; the `if !` keeps this off the script's exit status (the
    # trap ends with `exit "$rc"`, so the marker outcome never flips it).
    if ! printf '%s\nhead=%s\nepoch=%s\n' "$status" "$head" "$(date +%s)" \
         > "$git_dir/ui-check-marker" 2>/dev/null; then
      echo "WARNING: could not write ui_check marker ($git_dir/ui-check-marker) — the pre-commit gate will block UI/script commits until it is writable" >&2
    fi
  fi
  exit "$rc"
}
trap _ui_check_marker EXIT
cd "$(dirname "$0")/.."

FULL=0
for arg in "$@"; do
  case "$arg" in
    --full) FULL=1 ;;
    -h|--help)
      # Print the whole leading comment block (every `#` line after the
      # shebang, up to the first non-comment line). A hard-coded line range
      # silently truncates --help the moment the header grows.
      awk 'NR == 1 { next } /^#/ { sub(/^# ?/, ""); print; next } { exit }' "$0"
      # --help runs ZERO checks: exiting 0 through the trap would mint a fresh
      # "ALL GREEN" marker the pre-commit gate honours — a false-green vector.
      trap - EXIT
      exit 0
      ;;
    *) echo "unknown argument: $arg (try --help)" >&2; exit 64 ;;
  esac
done

step() { echo; echo "==> $*"; }

# Examples are diagnostics tooling; a broken example otherwise stays unnoticed
# until someone reaches for it mid-investigation (ledger item 26).
step "starbreaker-ui examples compile"
cargo check -p starbreaker-ui --examples

# Repo-only (no game data): the screen dossier must not drift from ui-reference
# §3 (registry pattern). Fast; runs in both tiers.
step "validate_ui_dossier (screen dossier <-> ui-reference §3)"
python3 scripts/validate_ui_dossier.py

if [[ "$FULL" == 1 ]]; then
  # Early staleness visibility (ledger item 30): the visual guard hard-fails
  # when the test binary is >30min newer than the export stamp — surface the
  # stamp age BEFORE minutes of suites run, so a needed re-export (~50s)
  # happens first. Warning only; the in-guard check stays authoritative.
  EXPORT_ROOT="$HOME/projects/scorg_tools/ships"
  STAMP="$EXPORT_ROOT/Data/UI/Generated/.export_stamp.json"
  SCENE="${UI_CHECK_SCENE:-$EXPORT_ROOT/Packages/DRAK Clipper_LOD1_TEX2/scene.json}"
  if [[ -f "$STAMP" ]]; then
    # v2 stores deterministic input/content identities; the visual guard below
    # verifies these. Only legacy stamps have an age to report.
    STAMP_TIME=$(python3 -I -c 'import json,sys; s=json.load(open(sys.argv[1])); print("content" if s.get("schema_version") == 2 else s["written_at_epoch_s"])' "$STAMP")
    if [[ "$STAMP_TIME" == content ]]; then
      echo "export stamp v2: source/content identity checked by visual guard"
    else
      AGE_MIN=$(( ( $(date +%s) - STAMP_TIME ) / 60 ))
      echo "export stamp age: ${AGE_MIN}min"
      if (( AGE_MIN > 30 )); then
        echo "WARNING: legacy export stamp is ${AGE_MIN}min old — re-export if the visual guard reports staleness." >&2
      fi
    fi
  else
    echo "WARNING: no export stamp at $STAMP — the visual guard will fail unless game data is absent (skip path)." >&2
  fi

  # Composed-export smoke gate (alignment plan T7): checks the REAL deliverable —
  # the baked screen PNGs — through the production fetchers (guards the blank-MFD
  # class the unit mocks missed). Reads the SAME pre-existing export dir the
  # visual guards read; never triggers a re-export (the export is an external
  # precondition, like the stamp). Scoped to the ship under test (derived from
  # SCENE's package prefix) so a stale sibling-ship export can't red-line the tier.
  step "ui_export_smoke (composed-export PNG presence/non-blank, production path)"
  if [[ -d "$EXPORT_ROOT/Data/UI/Generated" ]]; then
    SMOKE_PKG="$(basename "$(dirname "$SCENE")")"   # e.g. DRAK Clipper_LOD1_TEX2
    bash scripts/ui_export_smoke.sh --export-root "$EXPORT_ROOT" --packages "${SMOKE_PKG%%_LOD*}_LOD*"
  else
    echo "SKIP ui_export_smoke: no export at $EXPORT_ROOT/Data/UI/Generated (re-export first)." >&2
  fi

  # The live-record guards (brand-palette fixture, live-IR, element presence)
  # read the decompiled mirror in the OUT-OF-REPO `ships/` tree and skip when it
  # is absent — green while checking nothing. On a machine that HAS the
  # workspace tree, that skip can only mean the mirror was deleted or the
  # guards' relative walk missed it (it assumes the repo sits directly inside
  # the workspace — false in a git worktree), so make it fatal here and name the
  # workspace explicitly (the workspace, not the mirror: these guards read more
  # than one out-of-repo input and a half-resolved set reports phantom drift).
  # A machine with no workspace tree at all keeps the old skip tolerance: this
  # tier is already a no-op there (no export, no stamp).
  export UI_WORKSPACE_ROOT="${UI_WORKSPACE_ROOT:-$(dirname "$EXPORT_ROOT")}"
  if [[ -d "$EXPORT_ROOT" ]]; then
    export UI_REQUIRE_LIVE_RECORDS=1
    LIVE_RECORDS_NOTE="live records required"
  else
    echo "SKIP live-record requirement: no workspace tree at $EXPORT_ROOT (the guards will skip and say so)." >&2
    LIVE_RECORDS_NOTE="live records absent — guards skip"
  fi

  step "starbreaker-ui FULL test suite (export-coupled visual guards authoritative, $LIVE_RECORDS_NOTE)"
  cargo test -p starbreaker-ui

  step "validate_ui_snapshot_freeze"
  bash scripts/validate_ui_snapshot_freeze.sh

  step "validate_ui_regression_artifacts --quick"
  bash scripts/validate_ui_regression_artifacts.sh --quick

  step "starbreaker-3d lib tests"
  cargo test -p starbreaker-3d --lib

  # SCENE (UI_CHECK_SCENE or the Clipper LOD1 default) is defined above.
  if [[ -f "$SCENE" ]]; then
    step "font-size harness (scene: $SCENE)"
    DUMP="$(mktemp /tmp/ui_check_fontdump.XXXXXX.tsv)"
    SB_UI_FONT_DUMP=1 cargo run -q -p starbreaker -- ui render --scene "$SCENE" \
      --out-dir "$(mktemp -d /tmp/ui_check_render.XXXXXX)" 2>&1 \
      | grep '^FONTDUMP' > "$DUMP"
    python3 scripts/font_size_check.py "$DUMP"
  else
    echo "SKIP font harness: scene not found: $SCENE (set UI_CHECK_SCENE)" >&2
  fi
else
  # TDD tier: the WHOLE crate suite (lib + every integration target), with the
  # two export-coupled visual guards skipped — they need a fresh export and are
  # exercised authoritatively in --full. Running the whole suite (vs the old
  # hand-picked --test list) is what surfaces breakage in every target.
  step "starbreaker-ui test suite (export-coupled visual guards skipped — see --full)"
  UI_SKIP_VISUAL_GUARD=1 cargo test -p starbreaker-ui
fi

echo
echo "ui_check: ALL GREEN"
