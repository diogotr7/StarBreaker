#!/usr/bin/env bash
# sweep_stale_deps.sh — delete old build generations from target/{debug,release}/deps
# and target/debug/examples, keeping the newest copy of each crate.
#
# Why: a feature, flag or toolchain change gives a crate a new hash, and cargo never
# deletes the old `libfoo-<oldhash>.rlib`. Config cannot stop that, so this sweeps it.
#
# Rule: group files by (name, kind) with the 16-hex-digit hash removed, e.g.
# `libserde-<hash>.rlib` -> `libserde .rlib`; keep the newest mtime in each group and
# delete the rest. Cost of a wrong guess is a rebuild, never a broken build: if two
# live crate versions share a name (syn 1 and syn 2), cargo rebuilds the one deleted.
#
# Never deletes the bare `starbreaker-<hash>` CLI binaries in release/deps (the
# time-travel-bisect ladder, docs/optimisation-ledger.md item 4).
# Does nothing if a cargo/rustc process uses this checkout or its target dir, and holds
# the sb-cargo lock while deleting. The legacy dry run reports even during a build.
# Debug-only mode takes the sb-cargo and Cargo locks for previews and deletion.
#
# Usage: scripts/sweep_stale_deps.sh [--dry-run] [--target-dir DIR] [--debug-only]
# Debug-only options: [--manifest NEW_FILE] [--sb-cargo-lock-fd FD]
# Debug-only deletion requires a new manifest outside the target.
# Debug-only dry runs also take the locks and refuse a busy target.
set -euo pipefail

dry=0
debug_only=0
target=""
debug_args=()
while [ $# -gt 0 ]; do
    case "$1" in
        --dry-run) dry=1 ;;
        --debug-only) debug_only=1 ;;
        --manifest|--sb-cargo-lock-fd) debug_args+=("$1=${2:?missing value for $1}"); shift ;;
        --target-dir)
            if [ -z "${2-}" ]; then
                echo "sweep_stale_deps: --target-dir requires a non-empty directory" >&2
                exit 2
            fi
            target="$2"
            shift
            ;;
        -h|--help) sed -n '2,22p' "$0"; exit 0 ;;
        *) echo "unknown argument: $1" >&2; exit 2 ;;
    esac
    shift
done

# The main checkout owns target/; worktrees build into it (.paperclip/worktrees/.cargo).
common="$(git -C "$(dirname "$0")" rev-parse --path-format=absolute --git-common-dir)"
main_root="$(dirname "$common")"
[ -n "$target" ] || target="$main_root/target"
# A NUL delimiter preserves newlines at the end of a directory name.
if ! IFS= read -r -d '' target < <(realpath -ez -- "$target") || [ ! -d "$target" ]; then
    echo "sweep_stale_deps: cannot resolve target directory" >&2
    exit 1
fi

if [ "$debug_only" -eq 1 ]; then
    if [ "$dry" -eq 1 ]; then debug_args+=(--dry-run); fi
    exec uv run --no-project python "$(dirname "$0")/sweep_stale_debug.py" \
        "$target" "$main_root" "${debug_args[@]}"
fi
if [ "${#debug_args[@]}" -ne 0 ]; then
    echo "sweep_stale_deps: --manifest and --sb-cargo-lock-fd require --debug-only" >&2
    exit 2
fi

# A process whose cwd is in this repo builds into main_root/target via the worktree
# cargo config, so it counts only when we sweep that target.
root_glob="$main_root/*"
[ "$target" = "$(cd "$main_root/target" 2>/dev/null && pwd -P)" ] || root_glob="/nonexistent/*"
busy=""
for pid in $(pgrep -x 'cargo|rustc' || true); do
    cwd="$(readlink "/proc/$pid/cwd" 2>/dev/null || true)"
    cmd="$( { tr '\0' ' ' <"/proc/$pid/cmdline"; } 2>/dev/null || true)"
    case "$cwd/ $cmd" in
        $root_glob|*"$target"*) busy="$busy $pid" ;;
    esac
done
if [ -n "$busy" ] && [ "$dry" -eq 0 ]; then
    echo "sweep_stale_deps: cargo/rustc running on this target (pids:$busy); nothing done." >&2
    exit 0
fi

exec 9>"$target/.sb-cargo.lock"
if ! flock -n 9 && [ "$dry" -eq 0 ]; then
    echo "sweep_stale_deps: an sb-cargo run holds the lock; nothing done." >&2
    exit 0
fi

total=0
count=0
for dir in "$target/debug/deps" "$target/release/deps" "$target/debug/examples"; do
    [ -d "$dir" ] || continue
    prev=""
    # mtime  links  bytes  name  ->  sorted newest first within each group key.
    while IFS=$'\t' read -r key _mtime links bytes name; do
        if [ "$key" = "$prev" ]; then
            case "$dir/$name" in
                "$target"/release/deps/starbreaker-????????????????) continue ;;
            esac
            [ "$links" -eq 1 ] && total=$((total + bytes))
            count=$((count + 1))
            if [ "$dry" -eq 1 ]; then
                echo "would delete $dir/$name"
            else
                rm -f -- "$dir/$name"
            fi
        fi
        prev="$key"
    done < <(find "$dir" -maxdepth 1 -type f -printf '%T@\t%n\t%s\t%f\n' |
        awk -F'\t' '{
            if (match($4, /-[0-9a-f]{16}/)) {
                key = substr($4, 1, RSTART - 1) " " substr($4, RSTART + RLENGTH)
                print key "\t" $1 "\t" $2 "\t" $3 "\t" $4
            }
        }' | sort -t$'\t' -k1,1 -k2,2gr)
done

gib=$(awk -v b="$total" 'BEGIN { printf "%.1f", b / 1073741824 }')
if [ "$dry" -eq 1 ]; then
    echo "sweep_stale_deps: would delete $count files, freeing ${gib} GiB ($total bytes) in $target"
else
    echo "sweep_stale_deps: deleted $count files, freed ${gib} GiB ($total bytes) in $target"
fi
