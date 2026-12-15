# Testing: traps and out-of-repo fixtures (detail)

Moved from `AGENTS.md` §Testing (WOR-2067). Read when a test run looks green
but should not be, when a guard skips, or when you work from a worktree or a
StarBreaker-only clone.

## Why plain `cargo test --workspace` is red on an export machine

Two starbreaker-ui guards are coupled to an export: on a machine that HAS the
workspace export tree, they fail with "STALE EXPORT" after any rebuild until a
ship is re-exported (~50 s). So re-export first, or skip them the way
`ui_check.sh` does with `UI_SKIP_VISUAL_GUARD=1`.

`scripts/ui_check.sh` is THE entrypoint for UI / renderer work
(`crates/starbreaker-ui/docs/ui-workflow.md`). It is not a substitute for the
workspace sweep — its default tier runs the starbreaker-ui suite only, not
starbreaker-3d / p4k / datacore. Use `--full` at workstream boundaries.

## Trap 1: never pipe a test run into `tail` / `grep`

The pipeline reports the FILTER's exit status, so a failing run reads as
exit 0 — including in background-task notifications (ledger 89). Trust
`ui_check.sh`'s `ALL GREEN` marker, check `PIPESTATUS`, or do not pipe.

## Trap 2: some fixtures live OUTSIDE this repo

The decompiled record mirror several starbreaker-ui guards read
(`ships/dcb_canvas/...`) and the export tree `--full` reads are both in the
workspace `ships/` tree — a *sibling* of this repo (`scorg_tools/ships/`), not
part of it. The guards resolve it relative to their crate (`../../..`), so in a
StarBreaker-only clone, or in a git worktree, it is absent and they skip.
`scripts/ui_check.sh --full` sets `UI_REQUIRE_LIVE_RECORDS=1` whenever the
workspace tree exists, so a deleted or mis-sited mirror FAILS there rather than
passing vacuously, and `UI_WORKSPACE_ROOT` relocates the whole out-of-repo
input set when the relative walk cannot reach it. Override the workspace, never
one input: these guards read several workspace-relative paths (the mirror, the
extracted localization INI), and a half-resolved set makes them report drift
that is an artifact of the environment, not a regression.
