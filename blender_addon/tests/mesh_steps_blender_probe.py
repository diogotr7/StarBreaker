"""Run in Blender: the mesh steps of contract version 10 (WOR-1219), in Cycles.

``blender -b --factory-startup --python mesh_steps_blender_probe.py -- <result.json>``

A synthetic plane carries the six step attributes that the exporter writes
(``docs/decomposed-export-contract.md``, "Mesh steps"). The add-on builds two
graphs that send the six step inputs to surface values; the probe renders them
(the helpers of ``translated_blender_probe.py``) for a plain, a turned and
scaled, and a mirrored object, from the front and from the back, and writes
them next to the values of the contract: ``position_step_*`` in world axes,
the UV steps as stored, and the three y steps negated where
``dot(a' x b', Incoming) > 0``. ``test_translated_mesh_steps.py`` runs this
file and compares. All values are synthetic.
"""

from __future__ import annotations

import json
import math
import sys
import tempfile
from pathlib import Path

import bpy
from mathutils import Matrix, Vector

TESTS = Path(__file__).resolve().parent
sys.path[:0] = [str(TESTS.parent), str(TESTS)]

import shader_graph_samples as samples  # noqa: E402
import translated_blender_probe as probe  # noqa: E402
from starbreaker_addon.manifest import MaterialSidecar, PaletteRecord, SubmaterialRecord  # noqa: E402
from starbreaker_addon.runtime import shader_graph_plan as planning  # noqa: E402
from starbreaker_addon.runtime.constants import MATERIAL_BUILT_TRANSLATED, PROP_MATERIAL_SOURCE  # noqa: E402
from starbreaker_addon.runtime.importer.graph_emit import STEP_ATTRIBUTES  # noqa: E402

#: Stored values (object space). ``b = a x N`` with ``N = +Z``, so ``N . (a x b) = -1``.
A = Vector((0.8, 0.6, 0.0))
B = A.cross(Vector((0.0, 0.0, 1.0)))
STORED = {
    "position_step_x": A, "position_step_y": B,
    "uv_step_x": Vector((0.1, 0.2, 0.0)), "uv_step_y": Vector((0.3, -0.4, 0.0)),
    "uv2_step_x": Vector((-0.5, 0.6, 0.0)), "uv2_step_y": Vector((0.7, 0.8, 0.0)),
}
#: Two graphs, each with three step inputs on three vector outputs.
GRAPHS = {
    "steps-position": {"albedo": "position_step_x", "reflectance": "position_step_y", "emission": "uv_step_y"},
    "steps-uv": {"albedo": "uv_step_x", "reflectance": "uv2_step_x", "emission": "uv2_step_y"},
}
#: Object transforms; all keep the plane on z = 0 under the camera.
OBJECTS = {
    "plain": Matrix.Identity(4),
    "turned and scaled": Matrix.Rotation(math.radians(30.0), 4, "Z") @ Matrix.Diagonal((2.0, 0.5, 1.0, 1.0)),
    "mirrored": Matrix.Diagonal((-1.0, 1.0, 1.0, 1.0)),
}


def document(key: str, outputs: dict[str, str]) -> dict:
    inputs = [{"name": name, "class": "mesh_attribute", "type": "vector", "attribute": name} for name in outputs.values()]
    return samples.document(key, inputs, [], {output: {"input": name} for output, name in outputs.items()})


def add_steps(mesh) -> None:
    for name, value in STORED.items():
        attribute = mesh.attributes.new(STEP_ATTRIBUTES[name], "FLOAT_VECTOR", "POINT")
        for item in attribute.data:
            item.vector = value


def expected(matrix: Matrix, front: bool) -> dict[str, Vector]:
    linear = matrix.to_3x3()
    world_a, world_b = linear @ A, linear @ B
    incoming = Vector((0.0, 0.0, 1.0 if front else -1.0))  # to the camera
    sign = -1.0 if world_a.cross(world_b).dot(incoming) > 0.0 else 1.0
    return {
        "position_step_x": world_a, "position_step_y": world_b * sign,
        "uv_step_x": STORED["uv_step_x"], "uv_step_y": STORED["uv_step_y"] * sign,
        "uv2_step_x": STORED["uv2_step_x"], "uv2_step_y": STORED["uv2_step_y"] * sign,
    }


def main(result_path: str) -> None:
    scene, plane, camera = probe.setup_scene()
    add_steps(plane.data)
    directory = tempfile.TemporaryDirectory()
    root = Path(directory.name)
    importer = probe.Importer(root)
    palette = PaletteRecord.from_value({"id": "probe"})
    rows = []
    for key, outputs in GRAPHS.items():
        graph_path = root / planning.graph_relative_path(key)
        graph_path.parent.mkdir(parents=True, exist_ok=True)
        graph_path.write_text(json.dumps(document(key, outputs)), encoding="utf-8")
        record = SubmaterialRecord.from_value({"index": 0, "submaterial_name": key, "shader_family": "Synthetic", planning.SIDECAR_FIELD: {"variant_key": key}})
        sidecar = MaterialSidecar.from_value({"source_material_path": f"Data/{key}.mtl", "submaterials": []})
        material = bpy.data.materials.new(key)
        importer._build_managed_material(material, f"Data/{key}.materials.json", sidecar, record, palette, key)
        if material.get(PROP_MATERIAL_SOURCE) != MATERIAL_BUILT_TRANSLATED:
            rows.append({"case": key, "output": "built from the graph", "got": [0.0], "want": [1.0], "tolerance": 0.0, "note": str(importer.translation_report())})
            continue
        plane.data.materials.clear()
        plane.data.materials.append(material)
        for object_name, matrix in OBJECTS.items():
            plane.matrix_world = matrix
            for front in (True, False):
                probe.look(camera, front)
                got = probe.surface_values(scene, material)
                want = expected(matrix, front)
                case = f"{key} / {object_name} / {'front' if front else 'back'}"
                for output, name in outputs.items():
                    rows.append({"case": case, "output": f"{output} ({name})", "got": got[output], "want": list(want[name]), "tolerance": probe.EXACT})
    Path(result_path).write_text(json.dumps({"blender": bpy.app.version_string, "rows": rows}), encoding="utf-8")
    directory.cleanup()


if __name__ == "__main__":
    main(sys.argv[sys.argv.index("--") + 1])
