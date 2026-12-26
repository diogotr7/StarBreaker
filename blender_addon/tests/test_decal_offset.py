from __future__ import annotations

import contextlib
import io
import json
import os
from pathlib import Path
import sys
import types
import unittest
from unittest import mock


ADDON_ROOT = Path(__file__).resolve().parents[1]
STARBREAKER_ROOT = ADDON_ROOT.parent
REPO_ROOT = STARBREAKER_ROOT.parent
VULTURE_ALT_A = REPO_ROOT / "ships/Data/Objects/Spaceships/Ships/DRAK/Vulture/drak_vulture_alt_a_TEX0.materials.json"

sys.path.insert(0, str(ADDON_ROOT))


if "starbreaker_addon" not in sys.modules:
    package = types.ModuleType("starbreaker_addon")
    package.__path__ = [str(ADDON_ROOT / "starbreaker_addon")]
    sys.modules["starbreaker_addon"] = package

if "starbreaker_addon.runtime" not in sys.modules:
    runtime_package = types.ModuleType("starbreaker_addon.runtime")
    runtime_package.__path__ = [str(ADDON_ROOT / "starbreaker_addon" / "runtime")]
    sys.modules["starbreaker_addon.runtime"] = runtime_package

if "starbreaker_addon.runtime.importer" not in sys.modules:
    importer_package = types.ModuleType("starbreaker_addon.runtime.importer")
    importer_package.__path__ = [str(ADDON_ROOT / "starbreaker_addon" / "runtime" / "importer")]
    sys.modules["starbreaker_addon.runtime.importer"] = importer_package


if "mathutils" not in sys.modules:
    mathutils = types.ModuleType("mathutils")

    class Matrix(tuple):
        def __new__(cls, rows):
            return tuple.__new__(cls, rows)

        def inverted(self):
            return self

    class Quaternion(tuple):
        def __new__(cls, values):
            return tuple.__new__(cls, values)

    mathutils.Matrix = Matrix
    mathutils.Quaternion = Quaternion
    sys.modules["mathutils"] = mathutils


if "bpy" not in sys.modules:
    bpy = types.ModuleType("bpy")
    bpy.types = types.SimpleNamespace(
        Context=object,
        Material=object,
        NodeLinks=object,
        Nodes=object,
        Object=object,
        ShaderNodeTexImage=object,
    )
    bpy.data = types.SimpleNamespace(node_groups=[], images=[])
    sys.modules["bpy"] = bpy

if "numpy" not in sys.modules:
    numpy = types.ModuleType("numpy")
    sys.modules["numpy"] = numpy


from starbreaker_addon.runtime.constants import (PROP_HAS_POM, PROP_MATERIAL_IDENTITY, PROP_MATERIAL_SIDECAR, PROP_PALETTE_SCOPE, PROP_SUBMATERIAL_JSON, PROP_TEMPLATE_KEY)
from starbreaker_addon.manifest import MaterialSidecar, SceneInstanceRecord, SubmaterialRecord
from starbreaker_addon.runtime.importer.builders import (BuildersMixin, _parallax_height_sampler_extension)
from starbreaker_addon.runtime.importer.decals import DecalsMixin
from starbreaker_addon.runtime.importer.materials import MaterialsMixin
from starbreaker_addon.runtime.importer.materials import (
    _material_datablock_is_valid,
)
from starbreaker_addon.runtime.importer.orchestration import OrchestrationMixin
from starbreaker_addon.runtime.importer.relief_pom_kind import mesh_decal_pom_payload_is_control_only
from starbreaker_addon.runtime.importer.translated import TranslatedMixin
from starbreaker_addon.runtime.importer.utils import (
    _canonical_material_sidecar_path,
    _material_identity,
    _scene_attachment_offset_to_blender,
)
from starbreaker_addon.templates import template_plan_for_submaterial


class FakeNodeTree:
    def __init__(self):
        self.nodes = []
        self.links = []

    def get(self, key, default=None):
        return getattr(self, key, default)

    def __setitem__(self, key, value):
        setattr(self, key, value)


class FakeMaterial(dict):
    def __init__(self, name: str, **props):
        library = props.pop("library", None)
        super().__init__(props)
        self.name = name
        self.node_tree = FakeNodeTree()
        self.use_nodes = True
        self.library = library

    def copy(self):
        return FakeMaterial(self.name, library=None, **dict(self))

    def user_remap(self, new) -> None:
        self.remapped_to = new


class FakeLink:
    def __init__(self, from_socket, to_socket):
        self.from_socket = from_socket
        self.to_socket = to_socket

    @property
    def from_node(self):
        return self.from_socket.node

    @property
    def to_node(self):
        return self.to_socket.node


class FakeSocket:
    def __init__(self, name: str, *, is_output: bool):
        self.name = name
        self.is_output = is_output
        self.links: list[FakeLink] = []
        self.default_value = None
        self.node = None


class FakeSocketCollection:
    def __init__(self, sockets: list[FakeSocket]):
        self._sockets = sockets
        self._by_name = {socket.name: socket for socket in sockets}

    def __getitem__(self, index: int):
        return self._sockets[index]

    def __iter__(self):
        return iter(self._sockets)

    def get(self, name: str, default=None):
        return self._by_name.get(name, default)


class FakeLinks(list):
    def new(self, from_socket, to_socket):
        link = FakeLink(from_socket, to_socket)
        self.append(link)
        from_socket.links.append(link)
        to_socket.links.append(link)
        return link

    def remove(self, link):
        if link in self:
            super().remove(link)
        if link in link.from_socket.links:
            link.from_socket.links.remove(link)
        if link in link.to_socket.links:
            link.to_socket.links.remove(link)


class FakeNodeGroupTree:
    def __init__(self, name: str, **props):
        self.name = name
        for key, value in props.items():
            setattr(self, key, value)

    def get(self, key, default=None):
        return getattr(self, key, default)


class FakeNode:
    def __init__(
        self,
        bl_idname: str,
        *,
        name: str = "",
        node_tree: FakeNodeGroupTree | None = None,
        inputs: list[str] | None = None,
        outputs: list[str] | None = None,
    ):
        self.bl_idname = bl_idname
        self.name = name
        self.label = ""
        self.node_tree = node_tree
        self.location = types.SimpleNamespace(x=0.0, y=0.0)
        self.blend_type = ""
        self.inputs = FakeSocketCollection([FakeSocket(socket, is_output=False) for socket in (inputs or [])])
        self.outputs = FakeSocketCollection([FakeSocket(socket, is_output=True) for socket in (outputs or [])])
        self._props = {}
        for socket in [*self.inputs._sockets, *self.outputs._sockets]:
            socket.node = self

    def __setitem__(self, key, value):
        self._props[key] = value

    def get(self, key, default=None):
        return self._props.get(key, default)


class FakeNodes(list):
    def new(self, bl_idname: str):
        if bl_idname == "ShaderNodeRGB":
            node = FakeNode(bl_idname, outputs=["Color"])
        elif bl_idname == "ShaderNodeMixRGB":
            node = FakeNode(bl_idname, inputs=["Fac", "Color1", "Color2"], outputs=["Color"])
        elif bl_idname == "ShaderNodeMath":
            node = FakeNode(bl_idname, inputs=["Value", "Value"], outputs=["Value"])
        elif bl_idname == "ShaderNodeSeparateColor":
            node = FakeNode(bl_idname, inputs=["Color"], outputs=["Red", "Green", "Blue", "Alpha"])
        elif bl_idname == "ShaderNodeMix":
            node = FakeNode(bl_idname, inputs=["Factor", "A", "B", "C"], outputs=["Result"])
        elif bl_idname == "ShaderNodeGroup":
            node = FakeNode(
                bl_idname,
                inputs=[
                    "Base Color",
                    "Base Alpha",
                    "Primary Color",
                    "Primary Normal",
                    "Normal Color",
                    "Normal Strength",
                    "Use Normal",
                    "Roughness",
                    "Metallic",
                    "Height",
                    "Bump Strength",
                    "Use Bump",
                    "Alpha",
                    "Emission Strength",
                    "Host Tint",
                    "TexSlot1_DecalSource",
                    "TexSlot3_NormalGloss",
                    "TexSlot4_Height",
                    "Param_DecalDiffuseOpacity",
                    "Param_DecalAlphaMultiplier",
                ],
                outputs=["Color", "Alpha", "Shader"],
            )
        elif bl_idname == "ShaderNodeOutputMaterial":
            node = FakeNode(bl_idname, inputs=["Surface"], outputs=[])
        elif bl_idname == "ShaderNodeTexImage":
            node = FakeNode(bl_idname, inputs=["Vector"], outputs=["Color", "Alpha"])
        elif bl_idname == "ShaderNodeNormalMap":
            node = FakeNode(bl_idname, inputs=["Strength", "Color"], outputs=["Normal"])
        else:
            node = FakeNode(bl_idname)
        self.append(node)
        return node

    def get(self, name: str, default=None):
        for node in self:
            if node.name == name:
                return node
        return default


class FakeMaterialNodeTree:
    def __init__(self):
        self.nodes = FakeNodes()
        self.links = FakeLinks()

    def get(self, key, default=None):
        return getattr(self, key, default)

    def __setitem__(self, key, value):
        setattr(self, key, value)

    def clone(self):
        clone = FakeMaterialNodeTree()
        mapping: dict[int, FakeNode] = {}
        socket_mapping: dict[int, FakeSocket] = {}
        for node in self.nodes:
            copied = FakeNode(
                node.bl_idname,
                name=node.name,
                node_tree=node.node_tree,
                inputs=[socket.name for socket in node.inputs._sockets],
                outputs=[socket.name for socket in node.outputs._sockets],
            )
            copied.label = node.label
            copied.blend_type = node.blend_type
            copied.location = types.SimpleNamespace(x=node.location.x, y=node.location.y)
            clone.nodes.append(copied)
            mapping[id(node)] = copied
            for source, target in zip(node.inputs._sockets, copied.inputs._sockets):
                target.default_value = source.default_value
                socket_mapping[id(source)] = target
            for source, target in zip(node.outputs._sockets, copied.outputs._sockets):
                target.default_value = source.default_value
                socket_mapping[id(source)] = target
        for link in self.links:
            clone.links.new(socket_mapping[id(link.from_socket)], socket_mapping[id(link.to_socket)])
        return clone


class FakeNodeMaterial(FakeMaterial):
    def __init__(self, name: str, **props):
        super().__init__(name, **props)
        self.node_tree = FakeMaterialNodeTree()
        self.blend_method = "BLEND"
        self.use_screen_refraction = True
        self.users = 0

    def copy(self):
        material = FakeNodeMaterial(self.name, **dict(self))
        material.node_tree = self.node_tree.clone()
        return material


class FakeMaterialsCollection(dict):
    def __iter__(self):
        return iter(self.values())

    def get(self, name: str, default=None):
        return super().get(name, default)

    def new(self, name: str):
        material = FakeMaterial(name)
        self[name] = material
        return material

    def remove(self, material, do_unlink: bool = False):
        for key, value in list(self.items()):
            if value is material:
                del self[key]
                return


class FakeMatrixWorld:
    def __init__(self, translation: tuple[float, float, float]):
        self._rows = (
            (1.0, 0.0, 0.0, translation[0]),
            (0.0, 1.0, 0.0, translation[1]),
            (0.0, 0.0, 1.0, translation[2]),
            (0.0, 0.0, 0.0, 1.0),
        )

    def __getitem__(self, index: int):
        return self._rows[index]


class FakeSlot:
    def __init__(self, material):
        self.material = material
        self.link = "DATA"


class FakePolygon:
    def __init__(self, material_index: int, vertices: list[int]):
        self.material_index = material_index
        self.vertices = vertices


class FakeVertex:
    def __init__(self, co: tuple[float, float, float]):
        self.co = types.SimpleNamespace(x=co[0], y=co[1], z=co[2])


class FakeMesh:
    def __init__(
        self,
        polygons: list[FakePolygon],
        vertex_count: int,
        vertices: list[tuple[float, float, float]] | None = None,
    ):
        self.polygons = polygons
        self.vertices = [
            FakeVertex(co)
            for co in (
                vertices
                if vertices is not None
                else [(0.0, 0.0, 0.0) for _index in range(vertex_count)]
            )
        ]
        self.materials = []

    def get(self, _name, default=None):
        return default

    def as_pointer(self) -> int:
        return id(self)


class FakeObject:
    def __init__(self, material_slots: list[FakeSlot], mesh: FakeMesh, **props):
        self.name = props.pop("name", "FakeObject")
        self.type = "MESH"
        self.material_slots = material_slots
        self.modifiers: dict = {}
        self.data = mesh
        if hasattr(self.data, "materials") and not self.data.materials:
            self.data.materials.extend(slot.material for slot in material_slots)
        self._props = dict(props)

    def get(self, name: str, default=None):
        return self._props.get(name, default)


class MeshDecalRebindImporterUnderTest(BuildersMixin):
    def __init__(self, assembly_kind: str = "fps_weapon"):
        self.package = types.SimpleNamespace(scene=types.SimpleNamespace(raw={"assembly_kind": assembly_kind}))
        self.package_root = None


class FakePackage:
    def __init__(self, has_decal_texture: bool):
        self.has_decal_texture = has_decal_texture

    def resolve_path(self, relative_path):
        if self.has_decal_texture and relative_path:
            return Path("/tmp") / Path(relative_path).name
        return None


class DecalDefaultsImporterUnderTest(DecalsMixin):
    def __init__(self, has_decal_texture: bool):
        self.package = FakePackage(has_decal_texture)


class MaterialReuseImporterUnderTest(MaterialsMixin, TranslatedMixin):
    def __init__(self, *, assembly_kind: str | None = "fps_weapon"):
        self.material_cache = {}
        self.material_identity_index = {}
        self.material_identity_index_ready = False
        scene_raw = {}
        if assembly_kind is not None:
            scene_raw["assembly_kind"] = assembly_kind
        self.package = types.SimpleNamespace(scene=types.SimpleNamespace(raw=scene_raw))
        self.package_root = None
        self.rebuild_calls: list[str] = []

    def _palette_scope(self, palette=None) -> str:
        return "test-scope"

    def _ensure_material_identity_index(self) -> None:
        self.material_identity_index_ready = True

    def _build_managed_material(
        self,
        material,
        sidecar_path,
        sidecar,
        submaterial,
        palette,
        material_identity,
        ui_image_path=None,
    ) -> None:
        self.rebuild_calls.append(material.name)
        material[PROP_TEMPLATE_KEY] = template_plan_for_submaterial(submaterial).template_key
        material[PROP_MATERIAL_IDENTITY] = material_identity
        material[PROP_MATERIAL_SIDECAR] = _canonical_material_sidecar_path(sidecar_path, sidecar)
        material[PROP_SUBMATERIAL_JSON] = json.dumps(submaterial.raw, sort_keys=True)
        material[PROP_PALETTE_SCOPE] = self._palette_scope(palette)


class ManagedMaterialBuildImporterUnderTest(BuildersMixin, TranslatedMixin):
    _stale_materials_marked = True  # these stubs have no bpy.data.materials (material_handoff.py)

    def __init__(self):
        self.build_calls: list[str] = []

    def _build_nodraw_material(self, material) -> None:
        self.build_calls.append("nodraw")

    def _report_missing_palette_finish(self, material, palette) -> None:
        self.finish_checked = getattr(self, "finish_checked", 0) + 1

    def _build_principled_material(self, material, submaterial, palette, plan) -> None:
        self.build_calls.append("principled")

    def _apply_material_node_layout(self, material) -> None:
        return None

    def _sweep_unreachable_nodes(self, material) -> None:
        return None

    def _palette_scope(self, palette=None) -> str:
        return "test-scope"


class FakeSidecar:
    def __init__(self, submaterials):
        self.submaterials = submaterials


class FakeSubmaterial:
    def __init__(self, index: int, name: str):
        self.index = index
        self.submaterial_name = name
        self.shader_family = "MeshDecal"
        self.raw = {}


class FakePackageWithSidecars:
    def __init__(self, sidecar):
        self.sidecar = sidecar
        self.palettes = {}
        self.scene = types.SimpleNamespace(root_entity=types.SimpleNamespace(palette_id=None), children=[])

    def load_material_sidecar(self, sidecar_path):
        return self.sidecar


class OrchestrationImporterUnderTest(OrchestrationMixin, BuildersMixin):
    def __init__(self, sidecar):
        self.package = FakePackageWithSidecars(sidecar)
        self.package_root = None
        self.import_palette_override = None
        self.import_paint_variant_sidecar = None
        self.exterior_material_sidecars = None
        self.slot_mapping_cache = {}
        self.sidecar_submaterials_by_index = {}
        self.sidecar_submaterials_by_name = {}
        self.sidecar_submaterials_by_name_all = {}

    def _ensure_runtime_shared_groups(self) -> None:
        return None

    def _effective_palette_id(self, palette_id: str | None) -> str | None:
        return palette_id

    def material_for_submaterial(self, sidecar_path, sidecar, submaterial, palette, ui_image_path=None):
        return FakeMaterial(f"material_{submaterial.index}")

    def _remove_replaced_slot_material(self, material) -> None:
        return None

    def _rebind_mesh_decal_for_host(self, obj, **_kwargs) -> int:
        return 0


class OrphanRemovalImporterUnderTest(OrchestrationMixin):
    def __init__(self):
        self._pending_orphan_materials = set()


class FakeHashableMaterial:
    library = None

    def __init__(self):
        self.users = 0

    def get(self, _key, default=None):
        return default


class FakeInvalidMaterial:
    @property
    def name(self):
        raise ReferenceError("StructRNA of type Material has been removed")


class FakeRemovedMaterial(FakeMaterial):
    """A FakeMaterial after ``bpy.data.materials.remove``: any access raises."""

    @property
    def name(self):
        raise ReferenceError("StructRNA of type Material has been removed")


class DecalOffsetTests(unittest.TestCase):
    def test_mesh_decal_pom_with_authored_vertex_diffuse_remains_control_only(self) -> None:
        payload = {
            "shader_family": "MeshDecal",
            "decoded_feature_flags": {
                "tokens": ["DIFFUSE_MAP", "VERTDATA", "PARALLAX_OCCLUSION_MAPPING", "USE_DAMAGE_MAP"],
                "has_decal": False,
                "has_stencil_map": False,
                "has_parallax_occlusion_mapping": True,
            },
            "texture_slots": [
                {
                    "slot": "TexSlot1",
                    "role": "base_color",
                    "export_path": "Data/textures/vehicles/manufacturer/orig/decals/orig_pom_decals_diff_TEX0.png",
                    "is_virtual": False,
                },
                {
                    "slot": "TexSlot3",
                    "role": "normal_gloss",
                    "export_path": "Data/textures/vehicles/manufacturer/orig/decals/ORIG_Pom_Decals_ddna_TEX0.png",
                },
                {
                    "slot": "TexSlot4",
                    "role": "height",
                    "export_path": "Data/textures/vehicles/manufacturer/orig/decals/orig_pom_decals_displ_TEX0.png",
                },
            ],
        }

        self.assertTrue(mesh_decal_pom_payload_is_control_only(payload))

    def test_mesh_decal_pom_without_visible_authoring_signals_remains_control_only(self) -> None:
        payload = {
            "shader_family": "MeshDecal",
            "decoded_feature_flags": {
                "tokens": ["DIFFUSE_MAP", "PARALLAX_OCCLUSION_MAPPING"],
                "has_decal": False,
                "has_stencil_map": False,
                "has_parallax_occlusion_mapping": True,
            },
            "texture_slots": [
                {
                    "slot": "TexSlot1",
                    "role": "base_color",
                    "export_path": "Data/Objects/fps_weapons/weapons_v7/behr/textures/behr_pom_diff_TEX0.png",
                    "is_virtual": False,
                },
                {
                    "slot": "TexSlot3",
                    "role": "normal_gloss",
                    "export_path": "Data/Objects/fps_weapons/weapons_v7/behr/textures/behr_pom_ddna_TEX0.png",
                },
                {
                    "slot": "TexSlot4",
                    "role": "height",
                    "export_path": "Data/Objects/fps_weapons/weapons_v7/behr/textures/behr_pom_height_TEX0.png",
                },
            ],
        }

        self.assertTrue(mesh_decal_pom_payload_is_control_only(payload))

    def test_mesh_decal_pom_with_alpha_blend_disabled_keeps_its_own_surface(self) -> None:
        # The metal caps on the hull of the Tyilui: Decal_POM_A_Metal (WOR-3826).
        def payload(*tokens: str) -> dict:
            return {
                "shader_family": "MeshDecal",
                "decoded_feature_flags": {
                    "tokens": ["PARALLAX_OCCLUSION_MAPPING", *tokens],
                    "has_decal": False,
                    "has_stencil_map": False,
                    "has_parallax_occlusion_mapping": True,
                },
                "texture_slots": [{"slot": "TexSlot1", "role": "base_color"}],
            }

        self.assertTrue(mesh_decal_pom_payload_is_control_only(payload()))
        self.assertFalse(mesh_decal_pom_payload_is_control_only(payload("DISABLE_ALPHA_BLEND")))

    def test_mesh_decal_pom_payload_handles_null_tokens(self) -> None:
        # decoded_feature_flags.tokens may be explicitly null; the rule must
        # treat it as empty rather than raising TypeError while iterating.
        payload = {
            "shader_family": "MeshDecal",
            "decoded_feature_flags": {
                "tokens": None,
                "has_decal": False,
                "has_stencil_map": False,
                "has_parallax_occlusion_mapping": True,
            },
            "texture_slots": [
                {
                    "slot": "TexSlot1",
                    "role": "base_color",
                    "export_path": "Data/Objects/fps_weapons/weapons_v7/behr/textures/behr_pom_diff_TEX0.png",
                    "is_virtual": False,
                },
                {
                    "slot": "TexSlot3",
                    "role": "normal_gloss",
                    "export_path": "Data/Objects/fps_weapons/weapons_v7/behr/textures/behr_pom_ddna_TEX0.png",
                },
                {
                    "slot": "TexSlot4",
                    "role": "height",
                    "export_path": "Data/Objects/fps_weapons/weapons_v7/behr/textures/behr_pom_height_TEX0.png",
                },
            ],
        }

        self.assertTrue(mesh_decal_pom_payload_is_control_only(payload))

    def test_invalid_material_datablock_is_detected(self) -> None:
        self.assertFalse(_material_datablock_is_valid(FakeInvalidMaterial()))

    def test_replaced_slot_material_cleanup_is_deferred(self) -> None:
        importer = OrphanRemovalImporterUnderTest()
        material = FakeHashableMaterial()

        importer._remove_replaced_slot_material(material)

        self.assertIn(material, importer._pending_orphan_materials)

    def test_rebuild_object_materials_skips_empty_unmapped_slots_without_warning(self) -> None:
        sidecar = FakeSidecar([
            FakeSubmaterial(0, "decal pom"),
            FakeSubmaterial(1, "tint_secondary"),
        ])
        importer = OrchestrationImporterUnderTest(sidecar)
        mesh = FakeMesh(polygons=[], vertex_count=0)
        importer.slot_mapping_cache[mesh.as_pointer()] = [0, 1, None, None]
        obj = FakeObject(
            material_slots=[FakeSlot(None), FakeSlot(None), FakeSlot(None), FakeSlot(None)],
            mesh=mesh,
            name="flair_poster_hook_mesh_005",
            starbreaker_material_sidecar="Data/Objects/props/flair/poster/flair_poster_1_a_TEX0.materials.json",
        )

        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            applied = importer.rebuild_object_materials(obj, None)

        self.assertEqual(applied, 2)
        self.assertEqual(output.getvalue(), "")
        self.assertIsNotNone(obj.material_slots[0].material)
        self.assertIsNotNone(obj.material_slots[1].material)
        self.assertIsNone(obj.material_slots[2].material)
        self.assertIsNone(obj.material_slots[3].material)

    def test_slot_layout_cache_rebuilds_when_a_cached_material_was_removed(self) -> None:
        # WOR-1353: a material removed (do_unlink) during one refresh session must not be
        # handed to the next object sharing the mesh from the slot-layout cache.
        sidecar = FakeSidecar([FakeSubmaterial(0, "decal pom")])
        importer = OrchestrationImporterUnderTest(sidecar)
        importer.material_slot_layout_cache = {}
        mesh = FakeMesh(polygons=[], vertex_count=0)
        importer.slot_mapping_cache[mesh.as_pointer()] = [0]

        def obj():
            return FakeObject(
                material_slots=[FakeSlot(None)],
                mesh=mesh,
                starbreaker_material_sidecar="Data/synthetic/test_TEX0.materials.json",
            )

        importer.rebuild_object_materials(obj(), None)
        (cached_materials, _applied), = importer.material_slot_layout_cache.values()
        removed = cached_materials[0]
        removed.__class__ = FakeRemovedMaterial

        second = obj()
        importer.rebuild_object_materials(second, None)

        material = second.material_slots[0].material
        self.assertIsNot(material, removed)
        self.assertEqual(material.name, "material_0")

    def test_ui_binding_for_object_falls_back_to_manifest_bindings_for_native_blend_meshes(self) -> None:
        sidecar_path = "Data/Materials/vehicles/manufacturer/DRAK/drak_int_master_01_TEX0.materials.json"
        mesh_asset = "Data/Objects/Spaceships/Seats/DRAK/clipper/drak_clipper_dashboard_pilot_LOD0.blend"
        importer = OrchestrationImporterUnderTest(FakeSidecar([FakeSubmaterial(0, "RTT_Screen")]))
        importer.package.scene.children = [
            SceneInstanceRecord.from_value(
                {
                    "entity_name": "DRAK_Clipper_Dashboard",
                    "mesh_asset": mesh_asset,
                    "material_sidecar": sidecar_path,
                    "parent_node_name": "hardpoint_seat_pilot_dashboard",
                    "ui_bindings": [
                        {
                            "helper_name": "Screen_Left_Upper_RTT",
                            "generated_image_path": "Data/UI/Generated/1e7b5c1786ffb083_TEX0.png",
                        }
                    ],
                }
            )
        ]
        parent = FakeObject(material_slots=[], mesh=FakeMesh(polygons=[], vertex_count=0), name="body_50_hardpoint_seat_pilot_dashboard")
        obj = FakeObject(
            material_slots=[],
            mesh=FakeMesh(polygons=[], vertex_count=0),
            name="Screen_Left_Upper_RTT",
            starbreaker_mesh_asset=mesh_asset,
            starbreaker_material_sidecar=sidecar_path,
            starbreaker_instance_json=json.dumps(
                {
                    "source_object_name": "Screen_Left_Upper_RTT",
                    "source_parent_name": "screen_top_left_geo",
                    "source_ancestors": ["Frame", "Main_Body"],
                    "ui_bindings": [],
                }
            ),
        )
        obj.parent = parent

        binding = importer._ui_binding_for_object(obj)

        self.assertEqual(
            binding,
            {
                "helper_name": "Screen_Left_Upper_RTT",
                "generated_image_path": "Data/UI/Generated/1e7b5c1786ffb083_TEX0.png",
            },
        )

    def test_object_can_show_ui_unless_its_instance_has_no_binding(self) -> None:
        # WOR-2761: a binding whose image failed, one for another mesh and an ambiguous
        # manifest match are all a UI. Only an instance with no binding has none.
        mesh_asset = "Data/Objects/synthetic.blend"

        def can_show(instance: dict | None, *manifest: list) -> bool:
            importer = OrchestrationImporterUnderTest(FakeSidecar([FakeSubmaterial(0, "screen")]))
            importer.package.scene.children = [
                SceneInstanceRecord.from_value({"mesh_asset": mesh_asset, "ui_bindings": bindings}) for bindings in manifest
            ]
            props = {} if instance is None else {"starbreaker_instance_json": json.dumps(instance)}
            obj = FakeObject(material_slots=[], mesh=FakeMesh(polygons=[], vertex_count=0), name="screen",
                             starbreaker_mesh_asset=mesh_asset, **props)
            return importer._object_can_show_ui(obj)

        self.assertFalse(can_show({"ui_bindings": []}))
        self.assertFalse(can_show({"ui_bindings": []}, []))
        self.assertTrue(can_show({"ui_bindings": [{"generated_image_path": None}]}))
        self.assertTrue(can_show({"ui_bindings": [{"helper_name": "another", "generated_image_path": "a.png"}]}))
        self.assertTrue(can_show({"ui_bindings": []}, [{"generated_image_path": "a.png"}], [{"generated_image_path": "b.png"}]))
        self.assertTrue(can_show(None))

    def test_ui_binding_for_object_uses_helper_binding_as_fallback_when_unmatched(self) -> None:
        importer = OrchestrationImporterUnderTest(FakeSidecar([FakeSubmaterial(0, "screen")]))
        obj = FakeObject(
            material_slots=[],
            mesh=FakeMesh(polygons=[], vertex_count=0),
            name="mesh_end_screen_plane",
            starbreaker_instance_json=json.dumps(
                {
                    "source_object_name": "mesh_end_screen_plane",
                    "source_parent_name": None,
                    "source_ancestors": [],
                    "ui_bindings": [
                        {
                            "helper_name": "$slot_standing_screen",
                            "generated_image_path": "Data/UI/Generated/ship/drak/Clipper/buildingblocks_canvas_i_med_medicalendofbed_a.png",
                        }
                    ],
                }
            ),
        )

        binding = importer._ui_binding_for_object(obj)

        self.assertEqual(
            binding,
            {
                "helper_name": "$slot_standing_screen",
                "generated_image_path": "Data/UI/Generated/ship/drak/Clipper/buildingblocks_canvas_i_med_medicalendofbed_a.png",
            },
        )

    def test_ui_binding_for_object_does_not_borrow_another_helpers_binding(self) -> None:
        # WOR-2170: a dashboard carries one binding per helper. A UI mesh that matches
        # none of them must not take the first one (the radar canvas landed on the HUD quad).
        importer = OrchestrationImporterUnderTest(FakeSidecar([FakeSubmaterial(0, "screen")]))
        obj = FakeObject(
            material_slots=[],
            mesh=FakeMesh(polygons=[], vertex_count=0),
            name="unmatched_plane",
            starbreaker_instance_json=json.dumps(
                {
                    "source_object_name": "unmatched_plane",
                    "source_parent_name": None,
                    "source_ancestors": [],
                    "ui_bindings": [
                        {"helper_name": "helper_a", "generated_image_path": "Data/UI/Generated/a.png"},
                        {"helper_name": "helper_b", "generated_image_path": "Data/UI/Generated/b.png"},
                    ],
                }
            ),
        )

        self.assertIsNone(importer._ui_binding_for_object(obj))

    def test_a_refresh_of_an_old_file_takes_the_decal_off_its_colour_copy(self) -> None:
        # An older add-on put a copy of the decal per host colour in an added slot, or over the
        # decal slot of the object. Nothing makes them now (WOR-3911).
        class Importer(OrchestrationImporterUnderTest):
            _rebind_mesh_decal_for_host = BuildersMixin._rebind_mesh_decal_for_host

            def material_for_submaterial(self, _path, _sidecar, submaterial, _palette, ui_image_path=None):
                return FakeMaterial(f"hull:{submaterial.submaterial_name}")

        for mark in ("primary", "rgb_1a2b3c", "87f505c1"):
            with self.subTest(mark):
                decal, paint, old = (FakeMaterial(f"hull:{name}") for name in ("poms", "paint", f"poms__host_{mark}"))
                mesh = FakeMesh(polygons=[FakePolygon(i, [0, 1, 2]) for i in (0, 1, 2)], vertex_count=3)
                mesh.materials = [decal, paint, old]
                mesh.get = lambda _name, default=None: default
                obj = FakeObject(
                    material_slots=[FakeSlot(old), FakeSlot(paint), FakeSlot(old)],
                    mesh=mesh,
                    starbreaker_material_sidecar="Data/synthetic/hull_TEX0.materials.json",
                    starbreaker_decal_host_channel="primary",
                )
                importer = Importer(FakeSidecar([FakeSubmaterial(0, "poms"), FakeSubmaterial(1, "paint")]))
                importer.package.scene = types.SimpleNamespace(root_entity=types.SimpleNamespace(entity_name="ship", palette_id=None))
                with contextlib.redirect_stdout(io.StringIO()):
                    importer.rebuild_object_materials(obj, None)
                self.assertEqual([polygon.material_index for polygon in mesh.polygons], [0, 1, 0])
                self.assertEqual([slot.material.name for slot in obj.material_slots[:2]], ["hull:poms", "hull:paint"])

    def test_illum_pom_rebind_keeps_original_material(self) -> None:
        decal = FakeMaterial(
            "drak_vulture:pom_decals",
            starbreaker_shader_family="Illum",
            **{
                PROP_HAS_POM: True,
                PROP_TEMPLATE_KEY: "decal_stencil",
            },
        )
        obj = FakeObject(
            material_slots=[FakeSlot(decal)],
            mesh=FakeMesh(polygons=[], vertex_count=0),
        )
        importer = MeshDecalRebindImporterUnderTest()

        rebound = importer._rebind_mesh_decal_for_host(obj)

        self.assertEqual(rebound, 0)
        self.assertIs(obj.material_slots[0].material, decal)

    def test_illum_decal_opacity_rebind_keeps_original_material(self) -> None:
        decal = FakeMaterial(
            "optc_s03_behr_02_mat:decals",
            starbreaker_shader_family="Illum",
            **{
                PROP_HAS_POM: False,
                PROP_TEMPLATE_KEY: "decal_stencil",
                PROP_SUBMATERIAL_JSON: json.dumps(
                    {
                        "shader_family": "Illum",
                        "decoded_feature_flags": {
                            "tokens": ["NORMAL_MAP", "DECAL", "DECAL_OPACITY_MAP"],
                            "has_decal": True,
                        }
                    }
                ),
            },
        )
        obj = FakeObject(
            material_slots=[FakeSlot(decal)],
            mesh=FakeMesh(polygons=[], vertex_count=0),
        )
        importer = MeshDecalRebindImporterUnderTest()

        rebound = importer._rebind_mesh_decal_for_host(obj)

        self.assertEqual(rebound, 0)
        self.assertIs(obj.material_slots[0].material, decal)

    def test_paint_rebuild_restores_stale_pom_host_variant_polygons_to_current_base_slot(self) -> None:
        current_poms = FakeMaterial(
            "bsnp_fps_behr_p6lr_store01_mat:poms",
            starbreaker_shader_family="MeshDecal",
            **{PROP_HAS_POM: True},
        )
        current_paint = FakeMaterial(
            "bsnp_fps_behr_p6lr_store01_mat:H_Paint_01_B",
            starbreaker_shader_family="LayerBlend_V2",
        )
        stale_poms_host = FakeMaterial(
            "bsnp_fps_behr_p6lr_mat:poms__host_87f505c1",
            starbreaker_shader_family="LayerBlend_V2",
            starbreaker_decal_host_material_name="bsnp_fps_behr_p6lr_mat:H_Paint_01_B",
            starbreaker_decal_host_material_key="87f505c1",
            starbreaker_mesh_decal_variant_mode="control_only_pom_host_material_v5",
        )
        mesh = FakeMesh(
            polygons=[
                FakePolygon(2, [0, 1, 2]),
                FakePolygon(1, [3, 4, 5]),
                FakePolygon(2, [6, 7, 8]),
            ],
            vertex_count=9,
        )
        obj = FakeObject(
            material_slots=[
                FakeSlot(current_poms),
                FakeSlot(current_paint),
                FakeSlot(stale_poms_host),
            ],
            mesh=mesh,
        )
        importer = MeshDecalRebindImporterUnderTest()

        changed = importer._restore_generated_decal_host_variant_polygons(
            obj,
            protected_slot_count=2,
        )

        self.assertEqual(changed, 2)
        self.assertEqual([polygon.material_index for polygon in mesh.polygons], [0, 1, 0])

    def test_paint_rebuild_restores_relief_clone_slot_inside_the_mapped_slot_range(self) -> None:
        # WOR-1549: the saved slot map of a mesh built once covers the clone slots
        # appended by that build (as unmapped slots). They are still generated: their
        # faces go back to the decal slot so the rebind can build clones for the new paint.
        current_poms = FakeMaterial(
            "drak_clipper_ext_c:Decal_POM_A",
            starbreaker_shader_family="MeshDecal",
            **{PROP_HAS_POM: True},
        )
        current_paint = FakeMaterial("drak_clipper_ext_c:Panel_A", starbreaker_shader_family="HardSurface")
        stale_relief_clone = FakeMaterial(
            "drak_clipper_ext:Decal_POM_A#ba1edecc__host_relief_27def86b",
            starbreaker_shader_family="HardSurface",
            starbreaker_decal_host_material_name="drak_clipper_ext:Panel_A",
            starbreaker_decal_host_material_key="27def86b",
            starbreaker_mesh_decal_variant_mode="relief_pom_host_v1",
        )
        mesh = FakeMesh(
            polygons=[FakePolygon(2, [0, 1, 2]), FakePolygon(1, [3, 4, 5])],
            vertex_count=6,
        )
        obj = FakeObject(
            material_slots=[FakeSlot(current_poms), FakeSlot(current_paint), FakeSlot(stale_relief_clone)],
            mesh=mesh,
        )
        importer = MeshDecalRebindImporterUnderTest()

        changed = importer._restore_generated_decal_host_variant_polygons(obj, protected_slot_count=3)

        self.assertEqual(changed, 1)
        self.assertEqual([polygon.material_index for polygon in mesh.polygons], [0, 1])

    def test_parallax_height_sampler_extension_always_repeats(self) -> None:
        # The POM ray-march walks the UV across the height field, so the height
        # sampler must REPEAT regardless of authored tiling. CLIP returns black
        # outside the 0-1 range and collapses the march (the reference plane
        # goes inert and the parallax degenerates to a constant UV shift, so a
        # decal like "SEMI" renders offset as "EMI-F").
        self.assertEqual(_parallax_height_sampler_extension(1.0), "REPEAT")
        self.assertEqual(_parallax_height_sampler_extension(0.75), "REPEAT")
        self.assertEqual(_parallax_height_sampler_extension(3.0), "REPEAT")

    def test_missing_mesh_decal_texture_defaults_alpha_to_zero(self) -> None:
        submaterial = SubmaterialRecord.from_value({"shader_family": "MeshDecal"})
        palette = types.SimpleNamespace(decal_texture=None)
        importer = DecalDefaultsImporterUnderTest(has_decal_texture=False)

        _, alpha = importer._virtual_tint_palette_decal_defaults(
            submaterial,
            palette,
            has_decal_texture=importer._has_palette_decal_texture(palette),
        )

        self.assertEqual(alpha, 0.0)

    def test_missing_stencil_map_texture_defaults_alpha_to_zero(self) -> None:
        submaterial = SubmaterialRecord.from_value(
            {
                "shader_family": "LayerBlend_V2",
                "decoded_feature_flags": {"has_stencil_map": True},
            }
        )
        palette = types.SimpleNamespace(decal_texture=None)
        importer = DecalDefaultsImporterUnderTest(has_decal_texture=False)

        _, alpha = importer._virtual_tint_palette_decal_defaults(
            submaterial,
            palette,
            has_decal_texture=importer._has_palette_decal_texture(palette),
        )

        self.assertEqual(alpha, 0.0)

    def test_mesh_decal_with_texture_keeps_existing_default_alpha(self) -> None:
        submaterial = SubmaterialRecord.from_value({"shader_family": "MeshDecal"})
        palette = types.SimpleNamespace(decal_texture="Data/Textures/paint/decal.png")
        importer = DecalDefaultsImporterUnderTest(has_decal_texture=True)

        _, alpha = importer._virtual_tint_palette_decal_defaults(
            submaterial,
            palette,
            has_decal_texture=importer._has_palette_decal_texture(palette),
        )

        self.assertEqual(alpha, 0.85)


class MaterialReuseTests(unittest.TestCase):
    def test_image_node_keeps_color_and_non_color_uses_on_separate_image_datablocks(self) -> None:
        import bpy
        import tempfile

        class FakeImage:
            def __init__(self, filepath: str):
                self.filepath = filepath
                self.library = None
                self.colorspace_settings = types.SimpleNamespace(name="sRGB")
                self.alpha_mode = "STRAIGHT"

        class FakeImages(list):
            def load(self, filepath: str, *, check_existing: bool = True):
                if check_existing:
                    for image in self:
                        if image.filepath == filepath:
                            return image
                image = FakeImage(filepath)
                self.append(image)
                return image

        class ImageNodeImporter(MaterialsMixin):
            def __init__(self, root: Path, *, assembly_kind: str | None = "fps_weapon") -> None:
                scene_raw = {}
                if assembly_kind is not None:
                    scene_raw["assembly_kind"] = assembly_kind
                self.package = types.SimpleNamespace(
                    resolve_path=lambda value: root / value,
                    scene=types.SimpleNamespace(raw=scene_raw),
                )

        original_images = getattr(bpy.data, "images", None)
        original_path = getattr(bpy, "path", None)
        bpy.data.images = FakeImages()
        bpy.path = types.SimpleNamespace(abspath=lambda filepath, library=None: filepath)
        try:
            with tempfile.TemporaryDirectory() as temp_dir:
                root = Path(temp_dir)
                (root / "shared.png").write_bytes(b"not a real png; existence is enough")
                importer = ImageNodeImporter(root)
                nodes = FakeNodes()

                color_node = importer._image_node(nodes, "shared.png", x=0, y=0, is_color=True)
                non_color_node = importer._image_node(nodes, "shared.png", x=0, y=0, is_color=False)

                self.assertIsNotNone(color_node)
                self.assertIsNotNone(non_color_node)
                self.assertIsNot(color_node.image, non_color_node.image)
                self.assertNotEqual(color_node.image.colorspace_settings.name, "Non-Color")
                self.assertEqual(non_color_node.image.colorspace_settings.name, "Non-Color")
        finally:
            bpy.data.images = original_images
            if original_path is None:
                delattr(bpy, "path")
            else:
                bpy.path = original_path

    def test_image_node_uses_legacy_shared_image_datablock_for_non_fps_packages(self) -> None:
        import bpy
        import tempfile

        class FakeImage:
            def __init__(self, filepath: str):
                self.filepath = filepath
                self.library = None
                self.colorspace_settings = types.SimpleNamespace(name="sRGB")
                self.alpha_mode = "STRAIGHT"

        class FakeImages(list):
            def load(self, filepath: str, *, check_existing: bool = True):
                if check_existing:
                    for image in self:
                        if image.filepath == filepath:
                            return image
                image = FakeImage(filepath)
                self.append(image)
                return image

        class ImageNodeImporter(MaterialsMixin):
            def __init__(self, root: Path) -> None:
                self.package = types.SimpleNamespace(
                    resolve_path=lambda value: root / value,
                    scene=types.SimpleNamespace(raw={"assembly_kind": "ship"}),
                )

        original_images = getattr(bpy.data, "images", None)
        original_path = getattr(bpy, "path", None)
        bpy.data.images = FakeImages()
        bpy.path = types.SimpleNamespace(abspath=lambda filepath, library=None: filepath)
        try:
            with tempfile.TemporaryDirectory() as temp_dir:
                root = Path(temp_dir)
                (root / "shared.png").write_bytes(b"not a real png; existence is enough")
                importer = ImageNodeImporter(root)
                nodes = FakeNodes()

                color_node = importer._image_node(nodes, "shared.png", x=0, y=0, is_color=True)
                non_color_node = importer._image_node(nodes, "shared.png", x=0, y=0, is_color=False)

                self.assertIsNotNone(color_node)
                self.assertIsNotNone(non_color_node)
                self.assertIs(color_node.image, non_color_node.image)
                self.assertEqual(color_node.image.colorspace_settings.name, "Non-Color")
        finally:
            bpy.data.images = original_images
            if original_path is None:
                delattr(bpy, "path")
            else:
                bpy.path = original_path

    def test_image_node_alpha_mode_setter_marks_premultiplied_decals(self) -> None:
        image = types.SimpleNamespace(alpha_mode="STRAIGHT")

        MaterialsMixin._set_image_alpha_mode(image, "PREMUL")

        self.assertEqual(image.alpha_mode, "PREMUL")

    @unittest.skipUnless(
        VULTURE_ALT_A.is_file(),
        "Vulture fixtures not present; skipping material reuse regression test",
    )
    def test_stale_template_key_forces_managed_material_rebuild(self) -> None:
        sidecar = MaterialSidecar.from_file(VULTURE_ALT_A)
        submaterial = next(
            candidate
            for candidate in sidecar.submaterials
            if candidate.submaterial_name == "livery_decal"
        )
        self.assertEqual(template_plan_for_submaterial(submaterial).template_key, "nodraw")

        bpy = sys.modules["bpy"]
        original_materials = getattr(bpy.data, "materials", None)
        materials = FakeMaterialsCollection()
        bpy.data.materials = materials
        try:
            sidecar_path = _canonical_material_sidecar_path("", sidecar)
            palette_scope = "test-scope"
            material_identity = _material_identity(sidecar_path, sidecar, submaterial, None, palette_scope)
            stale = FakeMaterial(
                submaterial.blender_material_name or "DRAK_Vulture:livery_decal",
                **{
                    PROP_TEMPLATE_KEY: "physical_surface",
                    PROP_MATERIAL_IDENTITY: material_identity,
                    PROP_MATERIAL_SIDECAR: sidecar_path,
                    PROP_SUBMATERIAL_JSON: json.dumps(submaterial.raw, sort_keys=True),
                    PROP_PALETTE_SCOPE: palette_scope,
                },
            )
            materials[stale.name] = stale

            importer = MaterialReuseImporterUnderTest()
            material = importer.material_for_submaterial(sidecar_path, sidecar, submaterial, None)

            self.assertIs(material, stale)
            self.assertEqual(importer.rebuild_calls, [stale.name])
            self.assertEqual(material[PROP_TEMPLATE_KEY], "nodraw")
        finally:
            bpy.data.materials = original_materials

    @unittest.skipUnless(
        VULTURE_ALT_A.is_file(),
        "Vulture fixtures not present; skipping material localization regression test",
    )
    def test_linked_reusable_material_is_copied_before_rebuild(self) -> None:
        sidecar = MaterialSidecar.from_file(VULTURE_ALT_A)
        submaterial = next(
            candidate
            for candidate in sidecar.submaterials
            if candidate.submaterial_name == "livery_decal"
        )

        bpy = sys.modules["bpy"]
        original_materials = getattr(bpy.data, "materials", None)
        materials = FakeMaterialsCollection()
        bpy.data.materials = materials
        try:
            sidecar_path = _canonical_material_sidecar_path("", sidecar)
            palette_scope = "test-scope"
            material_identity = _material_identity(sidecar_path, sidecar, submaterial, None, palette_scope)
            linked = FakeMaterial(
                submaterial.blender_material_name or "DRAK_Vulture:livery_decal",
                library=object(),
                **{
                    PROP_TEMPLATE_KEY: "wrong-template",
                    PROP_MATERIAL_IDENTITY: material_identity,
                    PROP_MATERIAL_SIDECAR: sidecar_path,
                    PROP_SUBMATERIAL_JSON: json.dumps(submaterial.raw, sort_keys=True),
                    PROP_PALETTE_SCOPE: palette_scope,
                },
            )
            materials[linked.name] = linked

            importer = MaterialReuseImporterUnderTest()
            material = importer.material_for_submaterial(sidecar_path, sidecar, submaterial, None)
            second = importer.material_for_submaterial(sidecar_path, sidecar, submaterial, None)

            self.assertIsNot(material, linked)
            self.assertIs(second, material)
            self.assertIsNone(material.library)
            self.assertEqual(material[PROP_MATERIAL_IDENTITY], material_identity)
            self.assertEqual(importer.rebuild_calls, [material.name])
        finally:
            bpy.data.materials = original_materials

    @unittest.skipUnless(
        VULTURE_ALT_A.is_file(),
        "Vulture fixtures not present; skipping managed material dispatch regression test",
    )
    def test_illum_nodraw_submaterial_uses_nodraw_builder(self) -> None:
        sidecar = MaterialSidecar.from_file(VULTURE_ALT_A)
        submaterial = next(
            candidate
            for candidate in sidecar.submaterials
            if candidate.submaterial_name == "livery_decal"
        )
        importer = ManagedMaterialBuildImporterUnderTest()
        material = FakeMaterial(submaterial.blender_material_name or "DRAK_Vulture:livery_decal")

        importer._build_managed_material(
            material,
            _canonical_material_sidecar_path("", sidecar),
            sidecar,
            submaterial,
            None,
            "identity",
        )

        self.assertEqual(importer.build_calls, ["nodraw"])
        self.assertEqual(material[PROP_TEMPLATE_KEY], "nodraw")


class TranslatedPlanTests(unittest.TestCase):
    def test_the_managed_build_gives_the_translated_builder_its_template_plan(self) -> None:
        from test_templates import synthetic_submaterial

        class Importer(ManagedMaterialBuildImporterUnderTest):
            def _build_translated_material(self, material, submaterial, palette, plan, ui_image_path=None, material_path=None) -> bool:
                self.plans.append(plan)
                return True

        submaterial = synthetic_submaterial("HardSurface")
        sidecar = MaterialSidecar.from_value({"source_material_path": "Data/x/a.mtl", "submaterials": []})
        importer = Importer()
        importer.plans = []

        importer._build_managed_material(FakeMaterial("a:b"), "", sidecar, submaterial, None, "identity")

        self.assertEqual(importer.plans, [template_plan_for_submaterial(submaterial)])
        self.assertEqual(importer.build_calls, [])


class SceneAttachmentOffsetTests(unittest.TestCase):
    def test_duplicate_no_rotation_helper_offset_is_suppressed(self) -> None:
        location = _scene_attachment_offset_to_blender(
            (0.0, -1.2599999904632568, 3.371000051498413),
            (0.0, 0.0, 0.0),
            no_rotation=True,
            parent_world_matrix=(
                (1.0000001192092896, 4.76837158203125e-7, 1.7484583736404602e-7, 0.0002016690996242687),
                (-1.7484549630353285e-7, -7.085781135174329e-7, 0.9999999403953552, -1.2602757215499878),
                (4.768372150465439e-7, -1.0000001192092896, -9.088388424061122e-7, 3.3709583282470703),
                (0.0, 0.0, 0.0, 1.0),
            ),
        )

        self.assertEqual(location, (0.0, 0.0, 0.0))

    def test_nonzero_rotation_no_rotation_attachment_keeps_offset(self) -> None:
        location = _scene_attachment_offset_to_blender(
            (0.9120000004768372, -1.2000000476837158, 1.0),
            (0.0, 0.0, 45.0),
            no_rotation=True,
            parent_world_matrix=(
                (1.0, 0.0, 0.0, 0.9120000004768372),
                (0.0, 1.0, 0.0, -1.2000000476837158),
                (0.0, 0.0, 1.0, 1.0),
                (0.0, 0.0, 0.0, 1.0),
            ),
        )

        self.assertEqual(location, (0.9120000004768372, -1.0, -1.2000000476837158))


class TestReusableMaterialIdentityCollision(unittest.TestCase):
    """B5: reuse by preferred NAME must not hand back a datablock whose stored
    identity differs from the incoming cache key (two keys, one material)."""

    SIDECAR_PATH = "Data/Objects/Ships/screen_TEX0.materials.json"
    PALETTE_SCOPE = "test-scope"

    def _sidecar(self) -> MaterialSidecar:
        return MaterialSidecar(
            geometry_path=None,
            normalized_export_relative_path=self.SIDECAR_PATH,
            source_material_path="Data/screen.mtl",
            palette_contract={},
            submaterials=[],
            raw={},
        )

    def _submaterial(self) -> SubmaterialRecord:
        return SubmaterialRecord.from_value({
            "index": 0,
            "submaterial_name": "screen",
            "blender_material_name": "SCREEN_MAT",
        })

    @contextlib.contextmanager
    def _materials(self, **props):
        sidecar = self._sidecar()
        submaterial = self._submaterial()
        bpy = sys.modules["bpy"]
        original = getattr(bpy.data, "materials", None)
        collection = FakeMaterialsCollection()
        bpy.data.materials = collection
        existing = FakeMaterial(
            "SCREEN_MAT",
            **{
                PROP_MATERIAL_SIDECAR: self.SIDECAR_PATH,
                PROP_SUBMATERIAL_JSON: json.dumps(submaterial.raw),
                PROP_PALETTE_SCOPE: self.PALETTE_SCOPE,
                **props,
            },
        )
        collection[existing.name] = existing
        try:
            yield sidecar, submaterial, existing
        finally:
            bpy.data.materials = original

    def _reuse(self, sidecar, submaterial, cache_key):
        importer = MaterialReuseImporterUnderTest()
        return importer._reusable_material(
            self.SIDECAR_PATH, sidecar, submaterial, None, self.PALETTE_SCOPE, cache_key
        )

    def test_stored_identity_mismatch_blocks_name_based_reuse(self) -> None:
        base = _material_identity(self.SIDECAR_PATH, self._sidecar(), self._submaterial(), None, self.PALETTE_SCOPE)
        # Existing datablock was built for the "|ui:" variant of the same submaterial.
        with self._materials(**{PROP_MATERIAL_IDENTITY: f"{base}|ui:screen_a.png"}) as (
            sidecar,
            submaterial,
            _existing,
        ):
            self.assertIsNone(self._reuse(sidecar, submaterial, base))

    def test_stored_identity_match_still_reuses(self) -> None:
        base = _material_identity(self.SIDECAR_PATH, self._sidecar(), self._submaterial(), None, self.PALETTE_SCOPE)
        with self._materials(**{PROP_MATERIAL_IDENTITY: base}) as (sidecar, submaterial, existing):
            self.assertIs(self._reuse(sidecar, submaterial, base), existing)

    def test_legacy_material_without_identity_still_reuses(self) -> None:
        base = _material_identity(self.SIDECAR_PATH, self._sidecar(), self._submaterial(), None, self.PALETTE_SCOPE)
        with self._materials() as (sidecar, submaterial, existing):
            self.assertIs(self._reuse(sidecar, submaterial, base), existing)

    def _reused_or_rebuilt(self, **props) -> list[str]:
        base = _material_identity(self.SIDECAR_PATH, self._sidecar(), self._submaterial(), None, self.PALETTE_SCOPE)
        template_key = template_plan_for_submaterial(self._submaterial()).template_key
        with self._materials(**{PROP_MATERIAL_IDENTITY: base, PROP_TEMPLATE_KEY: template_key, **props}) as (
            sidecar,
            submaterial,
            existing,
        ):
            importer = MaterialReuseImporterUnderTest()
            importer._palette_scope = lambda palette=None: self.PALETTE_SCOPE
            self.assertIs(importer.material_for_submaterial(self.SIDECAR_PATH, sidecar, submaterial, None), existing)
            return importer.rebuild_calls

    def test_reuse_keeps_a_material_of_the_selected_source(self) -> None:
        self.assertEqual(self._reused_or_rebuilt(), [])

    def test_reuse_rebuilds_a_material_of_the_other_source(self) -> None:
        # The scene setting is `Hand port` and the material came from a graph.
        self.assertEqual(self._reused_or_rebuilt(starbreaker_material_source="translated"), ["SCREEN_MAT"])


class _FakeImage(dict):
    def __init__(self, filepath: str, color_space: str = "sRGB") -> None:
        super().__init__()
        self.filepath = filepath
        self.name = Path(filepath).name
        self.library = None
        self.alpha_mode = "STRAIGHT"
        self.colorspace_settings = types.SimpleNamespace(name=color_space)


class _FakeImages(list):
    def load(self, filepath: str, check_existing: bool = False):
        # Blender: `check_existing` gives the first image of that file, whatever its settings.
        image = next((i for i in self if i.filepath == filepath), None) if check_existing else None
        if image is None:
            image = _FakeImage(filepath)
            self.append(image)
        return image


class StoredValueImageTests(unittest.TestCase):
    """A translated material reads the stored values of a texture (`CHANNEL_PACKED`).
    The hand-made builders must not get that image, and it must not get theirs."""

    PATH = "C:/exports/Data/Textures/decals_diff_TEX0.png"

    def setUp(self) -> None:
        bpy = sys.modules["bpy"]
        original = getattr(bpy.data, "images", None)
        self.addCleanup(setattr, bpy.data, "images", original)
        self.images = bpy.data.images = _FakeImages()
        self.importer = MaterialReuseImporterUnderTest()

    def test_the_stored_value_image_is_not_the_image_of_the_hand_made_builders(self) -> None:
        load = self.importer._load_image_for_color_space
        hand = load(self.PATH, is_color=True)
        self.importer._set_image_alpha_mode(hand, "PREMUL")  # the illum decal builder
        stored = load(self.PATH, is_color=True, stored_values=True)
        self.assertIsNot(stored, hand)
        self.assertEqual((hand.alpha_mode, stored.alpha_mode), ("PREMUL", "CHANNEL_PACKED"))
        self.assertIs(load(self.PATH, is_color=True, stored_values=True), stored)
        self.assertIs(load(self.PATH, is_color=True), hand)
        self.assertEqual(len(self.images), 2)

    def test_packed_alpha_character_images_do_not_change_other_consumers(self) -> None:
        load = self.importer._load_image_for_color_space
        hand = load(self.PATH, is_color=True)
        hand.alpha_mode = "PREMUL"
        packed = load(self.PATH, is_color=True, channel_packed=True)
        stored = load(self.PATH, is_color=True, stored_values=True)
        self.assertIsNot(packed, hand)
        self.assertIsNot(packed, stored)
        self.assertEqual((hand.alpha_mode, packed.alpha_mode), ("PREMUL", "CHANNEL_PACKED"))
        self.assertIs(load(self.PATH, is_color=True, channel_packed=True), packed)
        self.images.remove(hand)
        shared = self.importer._load_shared_image(self.PATH, is_color=True)
        self.assertIsNot(shared, packed)
        self.assertIsNot(shared, stored)
        self.assertEqual(shared.alpha_mode, "STRAIGHT")

    def test_an_older_character_tree_with_shared_packed_alpha_needs_a_rebuild(self) -> None:
        image = self.images.load(self.PATH)
        image.alpha_mode = "CHANNEL_PACKED"
        material = types.SimpleNamespace(node_tree=types.SimpleNamespace(nodes=[types.SimpleNamespace(image=image)]))
        skin = types.SimpleNamespace(shader_family="HumanSkin_V2")
        check = self.importer._character_images_need_alpha_refresh
        self.assertTrue(check(material, skin))
        packed = self.importer._load_image_for_color_space(self.PATH, is_color=True, channel_packed=True)
        material.node_tree.nodes[0].image = packed
        self.assertFalse(check(material, skin))
        material.node_tree.nodes[0].image = self.importer._load_image_for_color_space(self.PATH, is_color=True, stored_values=True)
        self.assertFalse(check(material, skin))

    def test_hand_made_builders_do_not_take_a_stored_value_image(self) -> None:
        stored = self.importer._load_image_for_color_space(self.PATH, is_color=True, stored_values=True)
        hand = self.importer._load_image_for_color_space(self.PATH, is_color=True)
        self.assertIsNot(hand, stored)
        self.assertEqual(hand.alpha_mode, "STRAIGHT")
        # The builders of a ship load with `check_existing`. Blender then gives the first
        # image of that file, and here the first one is the stored-value image.
        self.images.remove(hand)
        shared = self.importer._load_shared_image(self.PATH, is_color=True)
        self.assertIsNot(shared, stored)
        self.assertEqual((shared.alpha_mode, stored.alpha_mode), ("STRAIGHT", "CHANNEL_PACKED"))
        self.assertIs(self.importer._load_shared_image(self.PATH, is_color=True), shared)

    def test_an_image_with_a_relative_path_is_the_image_of_its_file(self) -> None:
        # The exporter writes `//../../Data/...`: `bpy.path.abspath` keeps the `..` in it.
        # A paint change loaded each texture of the ship a second time (WOR-3791).
        exported = "C:/exports/Packages/Ship/../../Data/Textures/decals_diff_TEX0.png"
        stored = self.images.load(exported)
        stored["starbreaker_stored_values"] = True
        hand = self.images.load(exported)
        self.assertIs(self.importer._load_image_for_color_space(self.PATH, is_color=True, stored_values=True), stored)
        self.assertIs(self.importer._load_image_for_color_space(self.PATH, is_color=True), hand)
        self.assertIs(self.importer._load_shared_image(self.PATH, is_color=True), hand)
        self.images.remove(hand)
        self.assertIsNot(self.importer._load_shared_image(self.PATH, is_color=True), stored)
        self.assertEqual(len(self.images), 2)

    def test_an_image_below_a_symlink_is_the_image_of_its_file(self) -> None:
        # The export root of the package has no symlink in it (`PackageBundle.load`).
        import tempfile

        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            (root / "exports").mkdir()
            (root / "link").symlink_to(root / "exports", target_is_directory=True)
            image = self.images.load(str(root / "link" / "Packages" / ".." / "Data" / "a_diff.png"))
            (root / "exports" / "Packages").mkdir()
            self.assertIs(self.importer._load_shared_image(str(root / "exports" / "Data" / "a_diff.png"), is_color=True), image)

    def test_an_image_with_no_file_is_the_image_of_no_path(self) -> None:
        self.assertEqual(self.importer._image_file_path(_FakeImage("")), "")


class ColorImageSpaceTests(unittest.TestCase):
    """The hand-made builders read a colour image with the colour space that the exporter
    wrote in the file: a `_diff` texture is stored sRGB or linear."""

    def setUp(self) -> None:
        import tempfile

        from test_image_encoding import LINEAR_CHUNK, SRGB_CHUNK, png_bytes

        bpy = sys.modules["bpy"]
        self.addCleanup(setattr, bpy.data, "images", getattr(bpy.data, "images", None))
        self.images = bpy.data.images = _FakeImages()
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.linear = str(Path(directory.name) / "paint_diff_TEX0.png")
        self.srgb = str(Path(directory.name) / "glow_diff_TEX0.png")
        Path(self.linear).write_bytes(png_bytes(LINEAR_CHUNK))
        Path(self.srgb).write_bytes(png_bytes(SRGB_CHUNK))
        self.importer = MaterialReuseImporterUnderTest()

    def _space(self, image) -> str:
        return image.colorspace_settings.name

    def test_a_new_colour_image_gets_the_colour_space_of_its_file(self) -> None:
        load = self.importer._load_image_for_color_space
        self.assertEqual(self._space(load(self.linear, is_color=True)), "Linear Rec.709")
        self.assertEqual(self._space(load(self.srgb, is_color=True)), "sRGB")

    def test_a_data_image_stays_non_color(self) -> None:
        load = self.importer._load_image_for_color_space
        self.assertEqual(self._space(load(self.linear, is_color=False)), "Non-Color")
        self.assertEqual(self._space(load(self.srgb, is_color=False)), "Non-Color")

    def test_a_colour_image_from_an_earlier_build_is_corrected(self) -> None:
        # A saved scene has the image with the sRGB reading of an earlier add-on.
        old = self.images.load(self.linear)
        self.assertEqual(self._space(old), "sRGB")
        self.assertIs(self.importer._load_image_for_color_space(self.linear, is_color=True), old)
        self.assertEqual(self._space(old), "Linear Rec.709")
        old.colorspace_settings.name = "sRGB"
        self.assertIs(self.importer._load_shared_image(self.linear, is_color=True), old)
        self.assertEqual(self._space(old), "Linear Rec.709")

    def test_a_colour_use_does_not_change_a_shared_data_image(self) -> None:
        # The ship builders share one image for each file. A data use makes it Non-Color.
        shared = self.images.load(self.linear)
        shared.colorspace_settings.name = "Non-Color"
        self.assertIs(self.importer._load_shared_image(self.linear, is_color=True), shared)
        self.assertEqual(self._space(shared), "Non-Color")

    def test_the_image_of_a_translated_material_follows_its_graph(self) -> None:
        # The graph input says `srgb`: the file's mark is not asked.
        stored = self.importer._load_image_for_color_space(self.linear, is_color=True, stored_values=True)
        self.assertEqual(self._space(stored), "sRGB")

    def test_the_name_of_a_stored_image_does_not_depend_on_the_other_images(self) -> None:
        # Blender numbers a new image when a palette already has one of the file. The exporter
        # writes this name too, and does not know what loads first (WOR-3845).
        load = self.images.load

        def numbered(path, **kwargs):
            image = load(path, **kwargs)
            image.name = f"{os.path.basename(path)}.001"
            return image

        with mock.patch.object(self.images, "load", numbered):
            stored = self.importer._load_image_for_color_space(self.linear, is_color=True, stored_values=True)
        self.assertEqual(stored.name, f"{os.path.basename(self.linear)} (stored)")

    def test_the_picture_of_a_card_is_never_the_stored_image_of_a_screen(self) -> None:
        # A screen can show the canvas of the radar card, and its image can load first (WOR-3845).
        stored = self.importer._load_image_for_color_space(self.linear, is_color=True, stored_values=True)
        picture = self.importer._load_canvas_image(self.linear)
        self.assertIsNot(picture, stored)
        self.assertEqual((self._space(picture), self._space(stored)), ("Linear Rec.709", "sRGB"))
        self.assertIs(self.importer._load_canvas_image(self.linear), picture)


if __name__ == "__main__":
    unittest.main()
