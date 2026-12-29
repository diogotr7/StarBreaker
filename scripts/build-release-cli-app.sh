#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd -- "$SCRIPT_DIR/.." && pwd)"

cd "$REPO_ROOT"
cargo build --release -p starbreaker

# Not `cargo build -p starbreaker-app`: that makes a development binary, which
# loads its UI from the Vite dev server and shows "Could not connect to
# localhost" without it. `tauri build` builds the UI and embeds it.
cd "$REPO_ROOT/app"
npm run build-exe
