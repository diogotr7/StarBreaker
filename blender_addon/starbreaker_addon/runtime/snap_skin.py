"""Carry package snap poses to skinned meshes: from rigid source nodes, or straight from a clip."""

import json


_SNAP_RIG_STATE_PROP = "starbreaker_snap_rig_state"


def _remember_snap_rig_state(obj, collection, item, value):
    state = json.loads(obj.get(_SNAP_RIG_STATE_PROP, "{}"))
    state.setdefault(collection, {}).setdefault(item.name, value)
    obj[_SNAP_RIG_STATE_PROP] = json.dumps(state, separators=(",", ":"))


def restore_snap_rig_state(obj):
    raw = obj.get(_SNAP_RIG_STATE_PROP)
    if raw is None:
        return
    from mathutils import Matrix

    state = json.loads(raw)
    for name, basis in state.get("bones", {}).items():
        bone = obj.pose.bones.get(name)
        if bone is not None:
            bone.matrix_basis = Matrix(basis)
    for name, visibility in state.get("modifiers", {}).items():
        modifier = obj.modifiers.get(name)
        if modifier is not None:
            modifier.show_viewport, modifier.show_render = visibility
    for name, mute in state.get("constraints", {}).items():
        constraint = obj.constraints.get(name)
        if constraint is not None:
            constraint.mute = mute
    del obj[_SNAP_RIG_STATE_PROP]


def _has_own_animation(arm):
    """A rig with an assigned action or NLA already has a pose evaluator."""
    animation = arm.animation_data
    return animation is not None and (animation.action or animation.nla_tracks)


def pose_rig_bones(armatures, sample):
    """Pose the bones of rigs whose parts are bones only, with no node object to follow.

    ``sample(name, bind)`` gives the ``(location, quaternion)`` of a bone in its parent's frame,
    or ``None`` to leave it. Returns the number of bones posed."""
    if not armatures:
        return 0
    from mathutils import Matrix, Quaternion, Vector

    posed = 0
    for arm in armatures:
        if _has_own_animation(arm):
            continue
        for bone in arm.pose.bones:
            rest = bone.bone.matrix_local
            if bone.parent is not None:
                rest = bone.parent.bone.matrix_local.inverted() @ rest
            result = sample(bone.name, {"location": list(rest.to_translation()),
                                        "rotation_quaternion": list(rest.to_quaternion())})
            if result is None:
                continue
            location, rotation = result
            _remember_snap_rig_state(arm, "bones", bone, [list(row) for row in bone.matrix_basis])
            bone.matrix_basis = rest.inverted() @ Matrix.LocRotScale(Vector(location), Quaternion(rotation), None)
            posed += 1
    return posed


def apply_snap_skin_pose(objects, sampled, source_names):
    """Copy the sampled rigid node motion to the bones used by skinned meshes."""
    armatures = {obj for obj in objects if obj.type == "ARMATURE"}
    if not armatures:
        return
    from mathutils import Matrix, Quaternion, Vector

    modifiers_by_armature = {}
    for obj in objects:
        if obj.type != "MESH":
            continue
        for modifier in obj.modifiers:
            if modifier.type == "ARMATURE" and modifier.object in armatures:
                modifiers_by_armature.setdefault(modifier.object, []).append((obj, modifier))

    # Index only this clip's sampled objects. Each armature uses its own
    # instance subtree so repeated source names cannot cross between instances.
    rig_anchors = {arm.parent for arm in armatures if arm.parent is not None}
    driven = {}
    for arm, meshes in modifiers_by_armature.items():
        if arm.parent is None or _has_own_animation(arm):
            continue
        sources = {}
        for obj, bind in sampled.items():
            ancestor = obj.parent
            while ancestor is not None and ancestor not in rig_anchors:
                ancestor = ancestor.parent
            if ancestor != arm.parent:
                continue
            for name in source_names(obj):
                if name in arm.pose.bones:
                    sources.setdefault(name, []).append((obj, bind))

        if not sources:
            continue
        # An exported rigid node can also carry an Armature modifier and
        # single-bone weights. Require a separate deforming mesh before
        # driving the armature, and keep those rigid nodes on object TRS.
        rigid_modifiers = []
        has_skin = False
        for mesh, modifier in meshes:
            if not modifier.use_vertex_groups or not (modifier.show_viewport or modifier.show_render):
                continue
            bone_groups = {g.index: g.name for g in mesh.vertex_groups if g.name in arm.data.bones}
            if not bone_groups:
                continue
            node_names = set(source_names(mesh))
            if mesh in sampled and node_names.intersection(sources):
                weighted = {g.group for v in mesh.data.vertices for g in v.groups
                            if g.weight > 0 and g.group in bone_groups}
                if not weighted:
                    continue
                if len(weighted) == 1:
                    bone_name = bone_groups[next(iter(weighted))]
                    if bone_name in node_names:
                        rigid_modifiers.append((mesh, modifier, bone_name))
                        continue
            if any(g.weight > 0 and g.group in bone_groups for v in mesh.data.vertices for g in v.groups):
                has_skin = True
        if not has_skin:
            continue

        driven_bones = set()
        for name, matches in sources.items():
            if len(matches) != 1:
                continue
            obj, bind = matches[0]
            bone = arm.pose.bones[name]
            # Object and bone share the source node frame. Transfer the
            # bind-relative TRS so a bind sample also gives a rest bone.
            rest = Matrix.LocRotScale(Vector(bind["location"]), Quaternion(bind["rotation_quaternion"]), None)
            posed = Matrix.LocRotScale(obj.location, obj.rotation_quaternion, None)
            _remember_snap_rig_state(arm, "bones", bone, [list(row) for row in bone.matrix_basis])
            bone.matrix_basis = rest.inverted() @ posed
            driven_bones.add(name)
        if driven_bones:
            driven[arm] = driven_bones
            for mesh, modifier, bone_name in rigid_modifiers:
                if bone_name in driven_bones:
                    _remember_snap_rig_state(mesh, "modifiers", modifier, [modifier.show_viewport, modifier.show_render])
                    modifier.show_viewport = modifier.show_render = False

    if driven:
        for obj in objects:
            for constraint in obj.constraints:
                if (
                    constraint.type == "COPY_TRANSFORMS"
                    and constraint.owner_space == constraint.target_space == "LOCAL"
                    and constraint.mix_mode == "AFTER_FULL"
                    and constraint.subtarget in driven.get(constraint.target, ())
                    and not constraint.mute
                ):
                    _remember_snap_rig_state(obj, "constraints", constraint, constraint.mute)
                    constraint.mute = True
