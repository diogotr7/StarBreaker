#!/usr/bin/env bash
# The game-data inputs of `character_gear_export_probe.py` (WOR-1447).
# Usage: character_gear_export.sh <export root> <starbreaker program> <Data.p4k>
set -euo pipefail
root=$1 program=$2 p4k=$3
build() { "$program" character build --gender=male --texture-mip=4 "--p4k=$p4k" --json --outfit "$@"; }
suit=(--wear=cds_undersuit_01_01_01 --wear=cds_armor_medium_legs_01_01_01)
core_a=--wear=cds_armor_medium_core_01_01_01
core_c=--wear=ccc_medium_armor_core_01_01_01
pack=--wear=cds_combat_heavy_backpack_01_01_01
rifle=--attach=wep_stocked_2=behr_rifle_ballistic_01
build --package=w2a "${suit[@]}" "$core_a" "$rifle" -- "$root" > "$root/fresh_a.json"
build --package=w2b "${suit[@]}" "$core_a" "$pack" "$rifle" -- "$root" > "$root/fresh_b.json"
build --package=w2c "${suit[@]}" "$core_c" "$rifle" -- "$root" > "$root/fresh_c.json"
build --package=w2a "${suit[@]}" "$core_a" "$pack" "$rifle" -- "$root" > "$root/swap_b.json"
build --package=w2a "${suit[@]}" "$core_c" "$rifle" -- "$root" > "$root/swap_c.json"
build --package=w2a "$rifle" -- "$root" > "$root/swap_d.json"
