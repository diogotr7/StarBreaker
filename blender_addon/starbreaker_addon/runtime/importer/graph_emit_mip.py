"""The mip group of an image: the node of a ``sample_level`` read (WOR-2664).

Cycles samples level 0 of an image only. A ``sample_level`` read of the graph
(``docs/shader-graph-contract.md``) gives the footprint level that the game's
GPU samples at, and the HairPBR card discard needs that level: the box filter
of thin strands is lighter at a higher level, and level 0 drops the strands
that the game keeps.

``ensure_mip_group(image)`` gives one shared group per image, ``SB Mip
<image>``: inputs ``UV`` (Blender's convention) and ``Level`` (the footprint
level), outputs ``Color`` and ``Alpha``. It holds one Image Texture node per
level of the chain (``runtime/mip_chain.box_mips``, packed images
``<image> mip<k>``) and mixes the two nearest levels by the fraction of the
level, as trilinear filtering does:

    L = clamp(Level + log2(width), 0, K)
    c = level K; for k = K-1 .. 0: c = mix(level k, c, clamp(L - k, 0, 1))
"""

from __future__ import annotations

from typing import Any

import bpy
import numpy as np

from ..mip_chain import box_mips, footprint_to_image_level, mip_count, mip_pngs
from ..node_utils import new_node
from .graph_layout import arrange

GROUP_PREFIX = "SB Mip "
#: On a mip group and a mip image: the name of the image that it is made from.
PROP_MIP_SOURCE = "starbreaker_mip_source"
#: On a mip image: its level. On a mip group: the size of the source image, ``(width, height)``.
PROP_MIP_LEVEL = "starbreaker_mip_level"
PROP_MIP_SIZE = "starbreaker_mip_size"
#: A change to the nodes of a mip group gets a new number: a group of another number is made again.
MIP_GROUP_VERSION = 1
PROP_MIP_VERSION = "starbreaker_mip_version"


def _size(image: Any) -> tuple[int, int]:
    return (int(image.size[0]), int(image.size[1])) if image is not None else (0, 0)


def _find(collection: Any, **props: Any) -> Any:
    return next((item for item in collection if all(item.get(k) == v for k, v in props.items())), None)


def _byte_mip(image: Any, k: int, png: bytes) -> Any:
    mip = bpy.data.images.new(f"{image.name} mip{k}", width=1, height=1, alpha=True)
    mip.pack(data=png, data_len=len(png))
    mip.source = "FILE"
    return mip


def _float_mip(image: Any, k: int, level: Any) -> Any:
    mip = bpy.data.images.new(
        f"{image.name} mip{k}", width=level.shape[1], height=level.shape[0], alpha=image.channels == 4, float_buffer=True
    )
    if image.channels != mip.channels:
        raise ValueError(f"image {image.name!r} has {image.channels} channels; its mip has {mip.channels}")
    mip.pixels.foreach_set(level.ravel())
    mip.pack()
    return mip


def _mip_images(image: Any) -> list[Any]:
    """Levels 1 to K of ``image``: packed images, made once for each image name."""
    width, height = _size(image)
    count = mip_count(width, height)
    found = [_find(bpy.data.images, **{PROP_MIP_SOURCE: image.name, PROP_MIP_LEVEL: k}) for k in range(1, count + 1)]
    if all(item is not None and list(item.get(PROP_MIP_SIZE, ())) == [width, height] for item in found):
        return found
    pixels = np.empty(width * height * image.channels, dtype=np.float32)
    image.pixels.foreach_get(pixels)
    pixels = pixels.reshape(height, width, image.channels)
    # A byte image has PNG files that the exporter writes in the same way (`mip_chain.py`).
    levels = box_mips(pixels) if image.is_float else mip_pngs(pixels)
    made = []
    for k, (level, old) in enumerate(zip(levels, found), start=1):
        if old is not None:
            bpy.data.images.remove(old)
        mip = _float_mip(image, k, level) if image.is_float else _byte_mip(image, k, level)
        mip.colorspace_settings.name = image.colorspace_settings.name
        mip.alpha_mode = image.alpha_mode
        mip[PROP_MIP_SOURCE], mip[PROP_MIP_LEVEL], mip[PROP_MIP_SIZE] = image.name, k, [width, height]
        made.append(mip)
    return made


def ensure_mip_group(image: Any) -> Any:
    """The mip group of ``image`` (``None``: an image with all channels 0, one level)."""
    name = image.name if image is not None else ""
    width, height = _size(image)
    tree = _find(bpy.data.node_groups, **{PROP_MIP_SOURCE: name})
    if (
        tree is not None
        and tree.get(PROP_MIP_VERSION) == MIP_GROUP_VERSION
        and list(tree.get(PROP_MIP_SIZE, ())) == [width, height]
    ):
        return tree
    if tree is None:
        tree = bpy.data.node_groups.new(f"{GROUP_PREFIX}{name}", "ShaderNodeTree")
        tree.interface.new_socket("UV", in_out="INPUT", socket_type="NodeSocketVector")
        tree.interface.new_socket("Level", in_out="INPUT", socket_type="NodeSocketFloat")
        tree.interface.new_socket("Color", in_out="OUTPUT", socket_type="NodeSocketVector")
        tree.interface.new_socket("Alpha", in_out="OUTPUT", socket_type="NodeSocketFloat")
    nodes, links = tree.nodes, tree.links
    nodes.clear()
    group_in, group_out = nodes.new("NodeGroupInput"), nodes.new("NodeGroupOutput")
    images = [image] + (_mip_images(image) if width and height else [])
    reads = []
    for k, level_image in enumerate(images):
        read = nodes.new("ShaderNodeTexImage")
        read.extension = "REPEAT"
        read.image = level_image
        read.label = f"Level {k}"
        links.new(group_in.outputs["UV"], read.inputs[0])
        reads.append(read)
    color, alpha = reads[-1].outputs[0], reads[-1].outputs[1]
    if len(reads) > 1:
        offset = nodes.new("ShaderNodeMath")
        offset.operation = "ADD"
        offset.use_clamp = False
        links.new(group_in.outputs["Level"], offset.inputs[0])
        offset.inputs[1].default_value = footprint_to_image_level(0.0, width)
        offset.label = "Image level"
        for k in range(len(reads) - 2, -1, -1):
            fraction = nodes.new("ShaderNodeMath")
            fraction.operation = "SUBTRACT"
            fraction.use_clamp = True  # clamp(L - k, 0, 1): the weight of the levels above k
            links.new(offset.outputs[0], fraction.inputs[0])
            fraction.inputs[1].default_value = float(k)
            # The sockets of a Mix node by data type, as the graph emitter uses them:
            # FLOAT: factor 0, A 2, B 3, result 0; VECTOR: factor 1, A 4, B 5, result 1.
            mixed = []
            for data_type, factor, first, below, above in (
                ("VECTOR", 1, 4, reads[k].outputs[0], color),
                ("FLOAT", 0, 2, reads[k].outputs[1], alpha),
            ):
                mix = new_node(nodes, "ShaderNodeMix")
                mix.data_type = data_type
                if data_type == "VECTOR":
                    mix.factor_mode = "NON_UNIFORM"  # the float fraction is used for all three components
                mix.clamp_factor = False
                links.new(fraction.outputs[0], mix.inputs[factor])
                links.new(below, mix.inputs[first])
                links.new(above, mix.inputs[first + 1])
                mixed.append(mix.outputs[factor])
            color, alpha = mixed
    links.new(color, group_out.inputs["Color"])
    links.new(alpha, group_out.inputs["Alpha"])
    arrange(tree)
    tree[PROP_MIP_SOURCE], tree[PROP_MIP_SIZE], tree[PROP_MIP_VERSION] = name, [width, height], MIP_GROUP_VERSION
    return tree
