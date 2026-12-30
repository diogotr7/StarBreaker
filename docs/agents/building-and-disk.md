# Building and disk retention (detail)

Moved from `AGENTS.md` §Building (WOR-2067). The short rules stay there.

## Debug profile

Use `cargo build` (debug) for iteration, NOT `cargo build --release`.
The dev profile is optimized in this workspace (`opt-level = 1`,
dependencies at 3) — fast enough for testing. Release
builds take much longer and are only needed for deployment (MCP
server, final binaries, CLI re-exports).

Dev debug info is kept small on purpose (WOR-1681): workspace crates use
`debug = "line-tables-only"` (backtraces keep file:line, no variable/type
DWARF) and dependencies use `debug = false`. Together that is about −55%
on a clean `target/debug`. If you need a full debugger session, override
it for one build (`CARGO_PROFILE_DEV_DEBUG=true`) rather than changing
`Cargo.toml`. Incremental compilation stays on: `sb-cargo` touches every
workspace source each call, and an incremental rebuild of `starbreaker-3d`
takes ~50 s against ~150 s without it. `cargo test` always builds every
example (Cargo does this regardless of `test = false`); they stay in the
sweep as a compile check for the documented survey tools.

## Disk retention policy

`target/` and generated caches regrow; keep them bounded without a blind
`cargo clean` (the old hashed release binaries under `target/release/deps`
are the time-travel-bisect ladder — see `docs/optimisation-ledger.md` item 4):

During a sweep, never move, replace, link, mount over or restore `target`,
`target/debug`, `target/debug/deps` or `target/debug/examples`.
Hold `target/.sb-cargo.lock` exclusively for the full run of any other
shared-target cleanup. A process check alone is insufficient.
Plain `cargo clean` ignores the locks. Never run it on the shared target.

- **Disk check in `sb-cargo`:** a full workspace build or test in the shared
  target needs 75 GiB free: 40 GiB reserve plus 35 GiB growth. A second full
  build in the same `sb-cargo --run` needs only the 40 GiB reserve. With too
  little room, `sb-cargo` first runs the debug-only sweep below, then checks
  again. If there is still too little, it stops with exit code 28 and cargo
  does not run: free disk space, then run the command it prints again.
  Builds of named packages and builds in another target directory are not
  checked. Each sweep writes its list of files to `.paperclip/sweep-manifests/`.
- **Builds from the owner's account:** the automatic sweep starts without an
  agreed time and cannot see the owner's builds (read "Limit" below). The owner
  approved this (WOR-3155). If the owner is building at that moment, that build
  can fail once or rebuild some crates: run it again.
- **Stale generations — `scripts/sweep_stale_deps.sh`:** a feature, flag,
  profile or toolchain change gives a crate a new hash, and cargo never
  deletes the old copy. No config stops that, so sweep it: the script keeps
  the newest file per crate name and kind in `target/debug/deps`,
  `target/release/deps` and `target/debug/examples`, and deletes the rest.
  It never deletes the bare `starbreaker-<hash>` CLI binaries in
  `release/deps` (the bisect ladder, ~0.5 G), and it deletes nothing if it
  sees a cargo/rustc process that uses this repo or its target. It does not
  see every build: read "Limit" below. `--dry-run` lists the
  files and the bytes it would free. Run from the daily branch sweep and the
  hourly check, so it follows merges without a hook in each worktree. A
  crate that legitimately has two live versions (e.g. `syn` 1 and 2) loses
  the older one and is rebuilt next build — a rebuild, never a broken build.
- **Stale debug generations only:** pass `--debug-only` to limit the
  sweep to direct hashed regular files in `target/debug/deps` and
  `target/debug/examples`. The `deps` directory must exist. An absent
  `examples` directory counts as empty. If it appears during the sweep,
  path revalidation stops deletion. Both directories, when present, must
  be inside the debug tree.
  The Linux mode checks for active builds and holds `.sb-cargo.lock` and
  Cargo 1.97.1's three debug locks through inventory and deletion. It exits
  with status 75 if it sees that the target is busy, including during a
  debug-only dry run. It does not see every build: read "Limit" below.
  Pass `--manifest NEW_FILE` to save the JSON candidate list outside the
  target. Deletion requires that option and writes the list before unlinking.
  On exit 1, stop. Use the manifest, if written, to account for any files
  already removed. Fix the cause and start again with a new manifest.
  A preview and a deletion each take a fresh inventory. An sb-cargo wrapper
  can pass its inherited, exclusively locked descriptor with
  `--sb-cargo-lock-fd 9` and must keep that lock held until the sweep returns.
  Live use requires the separate security sign-off and applicable cleanup approval.
- **Limit: the busy check covers only one account and one path.** On the agent
  server, the agents reach the repo through a bindfs mount of the owner's
  projects folder. A build that the owner runs from their own account is
  invisible to both sweep modes above, for two reasons:
  - The mount does not forward locks, so a lock taken on one path is not
    seen on the other. This applies to `.sb-cargo.lock` and Cargo's own locks.
  - `/proc` is mounted with `hidepid=invisible`, so `pgrep` does not list
    another account's `cargo` or `rustc`.

  So a sweep that starts, or a clean dry run, does not prove that the target
  is idle. A build hit by a sweep can fail once or rebuild some crates.
- **Debug tree, time-based:** `cargo sweep --time 30` from the repo root
  (install `cargo-sweep` first) drops whole artifacts unused for 30 days,
  including `incremental/` sessions. Never blind-`clean`. It is
  atime/mtime-based, so an actively used tree reclaims little — use the
  script above for generations. Do NOT `cargo sweep` `release/deps`: its
  time cutoff would delete old ladder binaries.
- **`graphify-out/`** (only if graphify is in use): keep the live
  `graph.json` (plus `cache/`, `cost.json`, `manifest.json`) and the 3
  newest dated snapshot dirs; delete older ones:
  `ls -d 20*/ | sort | head -n -3 | xargs -r rm -rf`.
- **`ships/dcb_canvas`:** do NOT delete — several starbreaker-ui guards read it
  (`crates/starbreaker-ui/tests/live_records/mod.rs` resolves it for the
  live-IR harness, the element-presence guard, and the brand-palette fixture
  guard). It sits in the workspace `ships/` tree, a SIBLING of this repo, not
  inside it. Deleting it does not red-line the default suite — the guards skip
  when it is missing, which is why `--full` requires it (`AGENTS.md` §Testing).
