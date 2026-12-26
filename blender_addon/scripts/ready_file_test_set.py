"""Make the reference files of the ready-file check again, and check them (WOR-3339).

    uv run python blender_addon/scripts/ready_file_test_set.py <folder> \
        [--export <starbreaker>] [--only avenger,mpuv] [--blender <program>]

``--export`` first writes each scene of ``TEST_SET`` into ``<folder>/export`` with that program.
Then this add-on finishes each scene twice, ``<label>.blend`` (the reference) and
``<label>-again.blend``, and ``ready_file_check.py`` compares the two. The check also fails when
the scene does not show a feature that the table names for it. Exit code: 0 all good, 1 not.
Each program writes its log to ``<folder>/logs``.

Two Blenders run at once. Run the command through ``run-job --slot blender``.
"""

from __future__ import annotations

import argparse
from concurrent.futures import ThreadPoolExecutor
import os
from pathlib import Path
import shutil
import subprocess
import sys
from typing import NamedTuple

SCRIPTS = Path(__file__).resolve().parent


class Scene(NamedTuple):
    label: str
    package: str  # its folder in <folder>/export/Packages
    export: tuple[str, ...]  # arguments of the exporter; {folder} is the test set folder
    require: tuple[str, ...]  # features that the finished file must have


def _export(kind: str, what: str, *options: str) -> tuple[str, ...]:
    return (kind, "export", what, "{folder}/export", "--kind", "decomposed", "--lod", "0",
            "--mip", "4", "--materials", "all", *options)


def _ship(entity: str, *options: str) -> tuple[str, ...]:
    return _export("entity", entity, *options)


TEST_SET = (
    # Small, and it has all three: rooms, projectors and, with --world, a skybox.
    Scene("avenger", "AEGS Avenger Titan_LOD0_TEX4",
          _ship("AEGS_Avenger_Titan", "--world", "ObjectContainers/PU/system/pyro/pyroskybox.socpak"),
          ("rooms", "skybox", "projected_decals")),
    Scene("mpuv", "ARGO MPUV_LOD0_TEX4", _ship("ARGO_MPUV"),
          ("pom", "probes", "fog", "instance_glow", "linked_lamps")),
    Scene("orig125a", "ORIG 125a_LOD0_TEX4", _ship("ORIG_125a"), ("holo", "pom", "transparent", "raised_sheets")),
    # In these two the exporter makes the projected decals (WOR-3849), in the Avenger the add-on does.
    Scene("valkyrie", "ANVL Valkyrie_LOD0_TEX4", _ship("ANVL_Valkyrie"), ("rooms", "projected_decals")),
    Scene("room", "rmsurftnssurf base tns 001socpak_LOD0_TEX4",
          _export("socpak", "rm\\surf\\tns\\surf_base_tns_001.socpak"), ("rooms", "projected_decals")),
    # <folder>/Me.chf: any saved character file from the game.
    Scene("character", "Me_LOD0_TEX4",
          ("chf", "to-package", "{folder}/Me.chf", "{folder}/export", "--texture-mip", "4"), ("skin",)),
)


def scene_path(folder: Path, scene: Scene) -> Path:
    return folder / "export" / "Packages" / scene.package / "scene.blend"


def run(command: list, log: Path) -> int:
    # TMPDIR: a snap Blender cannot see the host's /tmp.
    with open(log, "w", encoding="utf-8") as handle:
        return subprocess.run([str(part) for part in command], stdout=handle, stderr=subprocess.STDOUT,
                              env={**os.environ, "TMPDIR": str(log.parent)}).returncode


def make(folder: Path, scene: Scene, blender: str, pool: ThreadPoolExecutor) -> list:
    """Start the two refreshes of a scene. Each result is the exit code."""
    return [pool.submit(run, [blender, "-b", "-t", "4", "--factory-startup", "--python-exit-code", "1",
                              "--python", SCRIPTS / "ready_file_refresh.py", "--",
                              scene_path(folder, scene), folder / f"{name}.blend"], folder / "logs" / f"{name}.log")
            for name in (scene.label, f"{scene.label}-again")]


def check(folder: Path, scene: Scene, blender: str) -> int:
    return run([sys.executable, SCRIPTS / "ready_file_check.py", folder / f"{scene.label}.blend",
                folder / f"{scene.label}-again.blend", "--blender", blender,
                "--require", ",".join(scene.require), "--report", folder / "logs" / f"{scene.label}.json"],
               folder / "logs" / f"{scene.label}-check.log")


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("folder", type=Path)
    parser.add_argument("--export", metavar="STARBREAKER", help="export the scenes again with this program first")
    parser.add_argument("--only", default="", help="labels of the scenes to do, comma separated")
    parser.add_argument("--blender", default=os.environ.get("BLENDER_BIN") or shutil.which("blender"))
    args = parser.parse_args(argv)
    if not args.blender:
        parser.error("no Blender found: give --blender or set BLENDER_BIN")
    labels = [label for label in args.only.split(",") if label]
    unknown = set(labels) - {scene.label for scene in TEST_SET}
    if unknown:
        parser.error(f"no such scene: {', '.join(sorted(unknown))}")
    folder = args.folder.resolve()
    (folder / "logs").mkdir(parents=True, exist_ok=True)
    result: dict[str, str] = {}
    ready = []
    for scene in TEST_SET:
        if labels and scene.label not in labels:
            continue
        if args.export and run([args.export, *(part.format(folder=folder) for part in scene.export)],
                               folder / "logs" / f"{scene.label}-export.log"):
            result[scene.label] = f"the export failed, see logs/{scene.label}-export.log"
        elif not scene_path(folder, scene).is_file():
            result[scene.label] = f"no export at {scene_path(folder, scene)}: use --export"
        else:
            ready.append(scene)
    with ThreadPoolExecutor(2) as pool:
        started = [(scene, make(folder, scene, args.blender, pool)) for scene in ready]
        checks = []
        for scene, refreshes in started:
            if any(refresh.result() for refresh in refreshes):
                result[scene.label] = f"the add-on failed, see logs/{scene.label}*.log"
            else:
                checks.append((scene, pool.submit(check, folder, scene, args.blender)))
        for scene, job in checks:
            result[scene.label] = f"NOT GOOD, see logs/{scene.label}-check.log" if job.result() else "good"
    for label, text in result.items():
        print(f"{label}: {text}")
    return 0 if all(text == "good" for text in result.values()) else 1


if __name__ == "__main__":
    raise SystemExit(main())
