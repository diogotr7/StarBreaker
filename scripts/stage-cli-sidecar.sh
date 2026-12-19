#!/usr/bin/env bash
# Stage the release `starbreaker` CLI as the app's Tauri sidecar (WOR-1748).
#
# Copies target/release/starbreaker[.exe] to
# app/src-tauri/binaries/starbreaker-cli-<host triple>[.exe], the name the
# `externalBin` entry in app/src-tauri/tauri.sidecar.conf.json asks for. A
# bundle build that merges that file (`tauri build --config
# src-tauri/tauri.sidecar.conf.json`) then ships the CLI beside the app, and
# the app writes its path into the add-on's app_link.json.
#
# The sidecar is NOT in tauri.conf.json: tauri-build copies every externalBin
# on each cargo build of starbreaker-app and fails when it is missing, so a
# plain `cargo build` / `cargo test --workspace` would need a staged CLI.
#
# Build the CLI first (`cargo build --release -p starbreaker`). Usage:
#   scripts/stage-cli-sidecar.sh [cli-binary]   # default target/release/starbreaker[.exe]
# Pass the binary when the build output is elsewhere (a worktree whose cargo
# config moves target/).
set -euo pipefail

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd -- "$SCRIPT_DIR/.." && pwd)"

triple="$(rustc -vV | sed -n 's/^host: //p')"
[[ -n "$triple" ]] || { echo "stage-cli-sidecar: no host triple from rustc -vV" >&2; exit 1; }
ext=""
[[ "$triple" == *windows* ]] && ext=".exe"

src="${1:-$REPO_ROOT/target/release/starbreaker$ext}"
[[ -f "$src" ]] || { echo "stage-cli-sidecar: $src missing; run cargo build --release -p starbreaker" >&2; exit 1; }

dest_dir="$REPO_ROOT/app/src-tauri/binaries"
mkdir -p "$dest_dir"
cp "$src" "$dest_dir/starbreaker-cli-$triple$ext"
echo "stage-cli-sidecar: $dest_dir/starbreaker-cli-$triple$ext"
