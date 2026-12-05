"""Exercise public import, refresh, palette, paint and wear paths in strict mode.

Run in Blender with ``-- <output directory>``. All geometry, graph values,
palettes and images here are visibly synthetic; this tests lifecycle routing,
not visual parity with the game. Live package renders are a separate gate.
"""
from __future__ import annotations

import json
import os
from pathlib import Path
import sys

import bpy
from mathutils import Vector

TESTS = Path(__file__).resolve().parent
sys.path[:0] = [str(TESTS.parent), str(TESTS)]
import shader_graph_samples as samples
import translated_blender_probe as probe
from starbreaker_addon import register
from starbreaker_addon.manifest import PackageBundle
from starbreaker_addon.runtime import package_ops
from starbreaker_addon.runtime import shader_graph_plan as planning
from starbreaker_addon.runtime.constants import (
    PROP_IMPORTED_SLOT_MAP, PROP_MATERIAL_SOURCE, MATERIAL_BUILT_TRANSLATED,
    PROP_SHADER_FAMILY, SCENE_WEAR_STRENGTH_PROP, PROP_MATERIAL_SIDECAR,
)
from starbreaker_addon.runtime.importer import PackageImporter


def write_json(path, value):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value), encoding='utf-8')


def fixture(root):
    """A full package with synthetic meshes and five types of graph surface."""
    bpy.ops.wm.read_homefile(app_template='')
    bpy.ops.mesh.primitive_plane_add()
    plane = bpy.context.object
    plane.name = 'synthetic surface'
    plane.data[PROP_IMPORTED_SLOT_MAP] = '[0]'
    plane.data.materials.append(bpy.data.materials.new('synthetic:surface'))
    mesh = root / 'Data/synthetic.blend'
    mesh.parent.mkdir(parents=True, exist_ok=True)
    bpy.data.libraries.write(str(mesh), {plane})
    instances = []
    # Arbitrary test values. No game data or game defaults are copied here.
    families = [('character', 'HumanSkin_V2', 'skin'), ('ship', 'HardSurface', 'standard'),
                ('screen', 'DisplayScreen', 'unlit'), ('glass', 'GlassPBR', 'glass'),
                ('decal', 'MeshDecal', 'standard')]
    for category, family, lighting in families:
        inputs = [samples.parameter('Instance Wear'),
                  {'name': 'Tint', 'class': 'palette_entry', 'type': 'vector', 'entry': 1, 'part': 'diffuse'}]
        outputs = {'albedo': {'input': 'Tint'}, 'smoothness': {'input': 'Instance Wear'},
                   'emission': [0.2, 0.3, 0.4], 'lighting_type': lighting}
        textures = {}
        ops = []
        if category == 'screen':
            inputs += [samples.UV, samples.texture('Map', 'srgb')]
            ops = [{'id': 'read', 'op': 'sample', 'args': [{'input': 'UV'}], 'texture': 'Map'}]
            outputs['emission'] = {'op': 'read', 'output': 'color'}
            textures['Map'] = planning.RENDER_TO_TEXTURE
        if category == 'glass':
            outputs.update(transmission=[0.6, 0.7, 0.8], specular_weight=0.5)
        key = 'synthetic-lifecycle-' + category
        document = samples.document(key, inputs, ops, outputs)
        document['family'] = family
        write_json(root / planning.graph_relative_path(key), document)
        record = {'index': 0, 'submaterial_name': 'surface', 'shader_family': family,
                  'activation_state': 'active', planning.SIDECAR_FIELD:
                  {'variant_key': key, 'values': {'Instance Wear': 0.0}, 'textures': textures}}
        sidecar = f'Data/{category}.materials.json'
        write_json(root / sidecar, {'source_material_path': f'Data/{category}.mtl', 'submaterials': [record]})
        instance = {'entity_name': category, 'mesh_asset': 'Data/synthetic.blend',
                    'material_sidecar': sidecar, 'palette_id': 'synthetic-a'}
        if category == 'screen':
            image = 'Data/synthetic-screen.png'
            probe.write_png(root / image)
            instance['ui_bindings'] = [{'generated_image_path': image}]
        instances.append(instance)
    alternate = dict(next(i for i in instances if i['entity_name'] == 'screen'))
    alternate['entity_name'] = 'screen alternate'
    alternate['ui_bindings'] = [{'generated_image_path': 'Data/synthetic-screen-alternate.png'}]
    probe.write_png(root / 'Data/synthetic-screen-alternate.png')
    instances.append(alternate)
    paint_sidecar = 'Data/paint.materials.json'
    write_json(root / paint_sidecar, json.loads((root / 'Data/ship.materials.json').read_text()))
    scene = root / 'Packages/synthetic/scene.json'
    write_json(scene, {'package_rule': {'package_dir': 'Packages/synthetic'},
        'root_entity': instances[1], 'children': [i for i in instances if i is not instances[1]]})
    write_json(scene.with_name('palettes.json'), {'palettes': [
        {'id': 'synthetic-a', 'primary': [0.2, 0.4, 0.6]},
        {'id': 'synthetic-b', 'primary': [0.7, 0.3, 0.1]}]})
    write_json(scene.with_name('liveries.json'), {'liveries': [
        {'id': 'synthetic-exterior', 'palette_id': 'synthetic-a',
         'material_sidecars': ['Data/ship.materials.json']}]})
    write_json(scene.with_name('paints.json'), {'paint_variants': [
        {'palette_id': 'synthetic-b', 'exterior_material_sidecar': paint_sidecar}]})
    return scene


def materials(package_root):
    return [slot.material for obj in package_root.children_recursive if obj.type == 'MESH'
            for slot in obj.material_slots if slot.material]


def main(out):
    out.mkdir(parents=True, exist_ok=True)
    scene_path = fixture(out / 'fixture')
    bpy.ops.wm.read_homefile(app_template='')
    cube = bpy.data.objects.get('Cube')
    if cube is not None:
        bpy.data.objects.remove(cube, do_unlink=True)
    register()
    os.environ['STARBREAKER_STRICT_TRANSLATED'] = '1'
    package = PackageBundle.load(scene_path)
    importer = PackageImporter(bpy.context, package)
    root = importer.import_scene()
    rows = []

    def check(action):
        mats = materials(root)
        assert len(mats) == 6, (action, len(mats))
        assert all(m.get(PROP_MATERIAL_SOURCE) == MATERIAL_BUILT_TRANSLATED for m in mats), action
        screens = [m for m in mats if m[PROP_SHADER_FAMILY] == 'DisplayScreen']
        image_paths = {Path(n.image.filepath).name for m in screens
                       for n in m.node_tree.nodes if n.bl_idname == 'ShaderNodeTexImage'}
        assert image_paths == {'synthetic-screen.png', 'synthetic-screen-alternate.png'}, image_paths
        rows.append({'action': action, 'translated_slots': len(mats), 'screen_images': sorted(image_paths)})

    check('import')
    for repeat in range(2):
        count = package_ops.refresh_materials_for_package_root(bpy.context, root)
        assert count == 6, count
        check(f'refresh {repeat + 1}')
    package_ops.apply_palette_to_package_root(bpy.context, root, 'synthetic-b')
    check('palette')
    setattr(bpy.context.scene, SCENE_WEAR_STRENGTH_PROP, 0.63)
    package_ops.refresh_materials_for_package_root(bpy.context, root)
    check('wear rebuild')
    for material in materials(root):
        values = [n.inputs['Smoothness'].default_value for n in material.node_tree.nodes
                  if n.bl_idname == 'ShaderNodeGroup' and n.node_tree.name.startswith('SB To Principled')]
        assert values and all(abs(v - 0.63) < 1e-5 for v in values), values
    count = package_ops.apply_paint_to_package_root(bpy.context, root, 'synthetic-b')
    assert count > 0, count
    assert any(obj.get(PROP_MATERIAL_SIDECAR) == 'Data/paint.materials.json'
               for obj in root.children_recursive if obj.type == 'MESH')
    check('paint with another sidecar')
    # Return the base sidecars so all five surface types can render separately.
    package_ops.apply_paint_to_package_root(bpy.context, root, 'synthetic-a')
    check('restore paint')
    scene = bpy.context.scene
    scene.render.engine = 'CYCLES'
    scene.cycles.device = 'CPU'
    scene.cycles.samples = 1
    scene.cycles.use_denoising = False
    scene.render.resolution_x = scene.render.resolution_y = 64
    scene.render.resolution_percentage = 100
    bpy.ops.object.camera_add(location=(0, 0, 3))
    camera = bpy.context.object
    camera.rotation_euler = (Vector((0, 0, 0)) - camera.location).to_track_quat('-Z', 'Y').to_euler()
    camera.data.type = 'ORTHO'
    camera.data.ortho_scale = 2.5
    scene.camera = camera
    meshes = [o for o in root.children_recursive if o.type == 'MESH']
    renders = []
    for index, obj in enumerate(meshes):
        for other in meshes:
            other.hide_render = other != obj
        obj.matrix_world.identity()
        family = obj.material_slots[0].material[PROP_SHADER_FAMILY]
        scene.render.filepath = str(out / (family + f'-{index}.png'))
        bpy.context.view_layer.update()
        bpy.ops.render.render(write_still=True)
        renders.append({'family': family, 'image': Path(scene.render.filepath).name})
    write_json(out / 'result.json', {'blender': bpy.app.version_string,
        'synthetic': True, 'lifecycle': rows, 'renders': renders})


if __name__ == '__main__':
    main(Path(sys.argv[sys.argv.index('--') + 1]))
