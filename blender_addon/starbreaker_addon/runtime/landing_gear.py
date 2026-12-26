"""Resolve authored landing gear, pose each Mannequin scope on its own rig, and pose cruise and flight."""
from __future__ import annotations

import re
from dataclasses import dataclass, field

from . import package_ops as ops
from .constants import (
    PROP_ATTACHMENT_INSTANCE, PROP_ATTACHMENT_NODE, PROP_ATTACHMENT_OWNER, PROP_ENTITY_NAME,
    PROP_LANDING_GEAR_INDEX, PROP_STOWED_HIDDEN,
)
from .mannequin_scopes import rig_scope_options, skeleton_key
from .projected_decal_control import is_hidden, set_hidden

_VTOL_FRAGMENT = "vtol"  # the Mannequin FragmentID ships share for VTOL mode
_SEAT_FRAGMENT = "seatstate"  # the FragmentID an item plays when its operator sits down (Deploy) or leaves
_LADDER_FRAGMENTS = {"ladder", "left_ladder", "right_ladder"}  # the FragmentIDs ships share for cockpit ladders
_NOZZLE_FRAGMENT = "nozzle"  # the FragmentID every engine shares for its exhaust petals
_THRUST_DRIVERS = {"thrust", "thrustwithafterburner"}  # EThrusterAnimDriver values that follow the thrust
_MAIN_ENGINE_TYPE = "MainThruster"  # the item type of the engines that push the ship forward
_TURRET_DOOR_FRAGMENTS = {"turretdoortop", "turretdoorsbottom"}  # the Constellations' turret doors


@dataclass
class LandingGearAssembly:
    index: int
    bone: str
    scope: str | None
    always_visible: bool | None
    anchors: tuple
    geometry: tuple = ()
    updated_count: int = 0
    problem: str | None = None
    skeleton: str = field(default="", repr=False)
    attachment_kind: str = "external"


@dataclass
class LandingGearPose:
    assemblies: list[LandingGearAssembly]
    updated_count: int = 0
    unresolved_scopes: list[str] = field(default_factory=list)


@dataclass
class CruisePose:
    gear: LandingGearPose
    vtol_updated_count: int = 0
    unbound_vtol_clips: list[str] = field(default_factory=list)


@dataclass
class FlightPose:
    cruise: CruisePose
    arm_clip: str | None = None
    arm_updated_count: int = 0
    wing_clip: str | None = None
    wing_updated_count: int = 0
    part_clips: list[str] = field(default_factory=list)
    part_updated_count: int = 0
    outrigger_clip: str | None = None
    outrigger_updated_count: int = 0
    ladder_clips: list[str] = field(default_factory=list)
    ladder_updated_count: int = 0
    turret_door_clips: list[str] = field(default_factory=list)
    turret_door_updated_count: int = 0
    nozzle_clips: list[str] = field(default_factory=list)
    nozzle_updated_count: int = 0
    unbound_nozzle_clips: list[str] = field(default_factory=list)


def _gear_assemblies(package, objects):
    root = package.scene.root_entity.raw
    owner = root["entity_name"]
    anchors = {}
    for obj in objects:
        if obj.get(PROP_ATTACHMENT_OWNER) == owner:
            gear_index = obj.get(PROP_LANDING_GEAR_INDEX)
            bone = obj.get(PROP_ATTACHMENT_NODE)
            key = gear_index if gear_index is not None else (bone or "").casefold()
            if key != "":
                instance = obj.get(PROP_ATTACHMENT_INSTANCE, obj)
                anchors.setdefault(key, {}).setdefault(instance, []).append(obj)
    result = []
    for index, gear in enumerate((root.get("landing") or {}).get("gears", ())):
        bone = gear.get("bone") or ""
        kind = gear.get("attachment_kind")
        if kind in {"unused", "none"}:
            continue
        if kind is None and not bone and all(
            gear.get(key) is None for key in ("spring", "scope_context", "vehicle_scope_context", "skeleton_path")
        ):
            continue
        gear_index = gear.get("index", index)
        key = bone.casefold() if kind is None else gear_index
        matches = {} if kind == "hull" else anchors.get(key, {})
        assembly_anchors = tuple(next(iter(matches.values()))) if len(matches) == 1 else ()
        assembly = LandingGearAssembly(
            gear_index, bone, gear.get("scope_context"),
            gear.get("always_visible"), assembly_anchors,
            skeleton=skeleton_key(gear.get("skeleton_path")),
            attachment_kind=kind or "external",
        )
        if kind == "hull":
            result.append(assembly)
            continue
        if not assembly_anchors:
            assembly.problem = f"{bone}: expected one authored attachment, found {len(matches)}"
        else:
            assembly.geometry = tuple(dict.fromkeys(
                obj for anchor in assembly_anchors for obj in anchor.children_recursive if obj.type == "MESH"
            ))
            if not assembly.geometry:
                assembly.problem = f"{bone}: attachment has no mesh"
        result.append(assembly)
    return result


def _scoped_clip(package, clip, skeleton):
    clip = ops._hydrate_animation_clip(package, clip)
    bones = {}
    for key, channels in ops._normalized_bone_channels(clip).items():
        scoped = [
            channel for channel in channels
            if skeleton_key(channel.get("source_skeleton_path")) == skeleton
        ]
        if scoped:
            bones[key] = scoped
    return {**clip, "bones": bones}


def _has_no_clips(gear, clips):
    """True when no clip in the package is for this leg's skeleton. The game ships none for
    some legs (Nomad, RAFT): they keep their rest shape and fold with the hull part they are on."""
    return bool(gear.skeleton) and not any(
        skeleton_key(source.get("skeleton_path")) == gear.skeleton
        for clip in clips for source in clip.get("sources", ())
    )


def _with_default_speed(record):
    """The record with Mannequin's default speed (1.0) written where the ADB sets none.

    A written speed is trusted over the guess from tag and clip name: a hull may give its
    door-closing clip the name ``landing_gear_extend`` (Vanguard), so that guess is wrong."""
    return {**record, "animations": [{"speed": 1.0, **animation} for animation in record.get("animations") or ()]}


def _hide_stowed_gear(assemblies):
    """Hide each stowed gear the game does not draw when it is up (``alwaysVisible`` false).

    Some of it comes through the hull (Heartseeker). A mesh hidden for another reason is
    left unmarked, so ``ops._show_stowed_gear`` does not show it."""
    for gear in assemblies:
        if gear.always_visible is not False:
            continue
        for obj in gear.geometry:
            if not is_hidden(obj):
                set_hidden(obj, True)
                obj[PROP_STOWED_HIDDEN] = True


def apply_landing_gear_pose(context, root, state: str = "stowed") -> LandingGearPose:
    """Apply an authored endpoint and report geometry separately from hull motion.

    Each assembly's anchors and mesh objects are suitable for later visibility
    controls. Hull scopes (including bay doors) contribute only to the pose.
    """
    if state not in {"stowed", "deployed", "bind"}:
        raise ValueError(f"Unknown landing gear state {state!r}")
    package = ops._load_package_from_root(root)
    vehicle = package.scene.root_entity.raw
    landing = vehicle.get("landing") or {}
    objects = ops._iter_package_objects(root)
    assemblies = _gear_assemblies(package, objects)
    result = LandingGearPose(assemblies)
    if state == "bind":
        ops._restore_bind_pose(root)
        root[ops._ANIMATION_MODES_PROP] = "{}"
        context.view_layer.update()
        return result
    fragment, deploy, retract = (landing.get(key) for key in ("fragment", "deploy_tag", "retract_tag"))
    if not (fragment and deploy and retract):
        for gear in assemblies:
            gear.problem = f"{gear.bone}: package needs an export with authored landing controls"
        return result

    clips = ops._animation_clips(package)
    definitions = next(
        (record["scope_defs"] for clip in clips if not clip.get("owner_entity")
         for record in clip.get("fragments", ())
         if record.get("fragment", "").casefold() == fragment.casefold() and record.get("scope_defs")),
        (),
    )
    hull_contexts = {"ship"} | {
        gear["vehicle_scope_context"].casefold() for gear in landing.get("gears", ())
        if gear.get("vehicle_scope_context")
    }
    hull = {obj for obj in objects if obj.get(PROP_ENTITY_NAME) in (None, vehicle["entity_name"])}
    # Native source nodes may omit the entity property. Their instance anchor
    # remains authoritative for excluding attached assemblies and docked ships.
    for obj in objects:
        if obj.get(PROP_ATTACHMENT_OWNER):
            hull.difference_update((obj, *obj.children_recursive))

    ops._restore_bind_pose(root)
    context.view_layer.update()
    attempted = set()
    hull_updates = 0
    for scope in sorted(definitions, key=lambda scope: scope.get("layer", 0)):
        context_key = (scope.get("context") or "").casefold()
        rigs = [
            (gear, gear.skeleton, {obj for anchor in gear.anchors for obj in anchor.children_recursive})
            for gear in assemblies
            if gear.attachment_kind == "external" and not gear.problem
            and (gear.scope or "").casefold() == context_key and context_key
        ]
        if context_key in hull_contexts:
            rigs.append((None, skeleton_key(landing.get("hull_skeleton_path")), hull))
        elif not context_key:
            result.unresolved_scopes.append(scope["name"])
        for gear, skeleton, targets in rigs:
            if gear is not None:
                attempted.add(gear.index)
            endpoints = [(deploy, "snap_last")] if state == "deployed" else [
                (retract, "snap_last"), (deploy, "snap_first")
            ]
            updated = 0
            for tag, mode in endpoints:
                for clip, record in rig_scope_options(clips, fragment, tag, scope, skeleton):
                    record = _with_default_speed(record)
                    scoped = _scoped_clip(package, clip, skeleton)
                    count = ops._apply_animation_mode_for_clip(
                        context, root, package, scoped, mode, fragment=record, targets=targets,
                        reverse_playback=ops._effective_fragment_reverse_playback(record),
                    )
                    updated += count
                if updated:
                    break
            result.updated_count += updated
            if gear is not None:
                gear.updated_count += updated
            else:
                hull_updates += updated

    for gear in assemblies:
        if gear.problem:
            continue
        if gear.attachment_kind == "hull":
            if not hull_updates:
                gear.problem = f"{gear.bone}: no {state} channels bound to the hull"
        elif gear.index not in attempted:
            gear.problem = f"{gear.bone}: no authored scope for {gear.scope!r}"
        elif not gear.updated_count and not (hull_updates and _has_no_clips(gear, clips)):
            gear.problem = f"{gear.bone}: no {state} channels bound in {gear.scope!r}"
    if any(gear.problem for gear in assemblies):
        ops._restore_bind_pose(root)
        result.updated_count = 0
        for gear in assemblies:
            gear.updated_count = 0
    elif state == "stowed":
        _hide_stowed_gear(assemblies)
    # The generic clip map replays clips across the package. A scope pose
    # cannot be represented there because the same clip may use two endpoints.
    root[ops._ANIMATION_MODES_PROP] = "{}"
    context.view_layer.update()
    return result


def apply_cruise_pose(context, root) -> CruisePose:
    """Stow the gear, then hold VTOL off, as the ship flies in space.

    The engine drives the ``VTOL`` fragment by hand from 0 (off) to 1 (VTOL), so
    cruise is the first frame of every option. It is a higher layer than the
    gear, and a gear stow may itself turn engines to VTOL, so it goes on last.
    Bind is not cruise: some ships are authored in VTOL mode. A ship without the
    fragment keeps the stowed pose. ``apply_landing_gear_pose(..., "bind")`` resets.
    """
    result = CruisePose(apply_landing_gear_pose(context, root, "stowed"))
    if not result.gear.updated_count:
        # The gear call may leave an earlier pose in place when it cannot stow.
        ops._restore_bind_pose(root)
    package = ops._load_package_from_root(root)
    targets = set(ops._iter_package_objects(root))
    for clip in ops._animation_clips(package):
        if clip.get("owner_entity"):
            continue
        for record in clip.get("fragments", ()):
            if record.get("fragment", "").casefold() != _VTOL_FRAGMENT:
                continue
            updated = ops._apply_animation_mode_for_clip(
                context, root, package, ops._hydrate_animation_clip(package, clip),
                "snap_first", fragment=record, targets=targets,
                reverse_playback=ops._effective_fragment_reverse_playback(record),
            )
            result.vtol_updated_count += updated
            if not updated:
                result.unbound_vtol_clips.append(clip["name"])
    root[ops._ANIMATION_MODES_PROP] = "{}"
    context.view_layer.update()
    return result


def _words(name):
    return re.sub(r"[^a-zA-Z0-9]+", " ", re.sub(r"([a-z])([A-Z])", r"\1 \2", name)).lower()


def _find_arm_extend(clips):
    """An arm whose bind pose is not stowed; the first frame of its extend clip is.

    Either no fragment names the clip (the Prospector's mining arm, WOR-3029), or it is an
    item's clip that plays when an operator takes the seat (the SRV's tractor arm, WOR-3468).
    An arm that another fragment drives, such as the Constellation's docking arm, stays
    with its fragment."""
    def extends(clip):
        name = _words(clip["name"])
        fragments = clip.get("fragments")
        if not fragments:
            return re.search(r"\barm extend( caf)?$", name)
        return clip.get("owner_entity") and name.split()[-1] == "extend" and any(
            record.get("fragment", "").casefold() == _SEAT_FRAGMENT
            and "deploy" in {tag.casefold() for tag in record.get("frag_tags", ())}
            for record in fragments
        )

    return next(filter(extends, clips), None)


def _find_wing_deploy(clips):
    """``(clip, fragment record or None)`` that spreads the wings, by clip name, else by fragment.

    Of several names the clip that drives the most parts wins: the Zeus also lists one raw
    clip per wing, and each of those moves that wing only.

    A clip the VTOL fragment drives (Talon) is skipped: cruise already holds it, and its
    last frame is VTOL on."""
    wing = re.compile(r"\bwings?\b")
    clips = [
        clip for clip in clips
        if not any(record.get("fragment", "").casefold() == _VTOL_FRAGMENT for record in clip.get("fragments", ()))
    ]
    named = [
        clip for clip in clips
        if wing.search(name := _words(clip["name"])) and "deploy" in name.split() and "retract" not in name.split()
    ]
    if named:
        return max(named, key=lambda clip: len(clip.get("sources", ()))), None
    for clip in clips:
        if "retract" in _words(clip["name"]).split():
            continue
        for record in clip.get("fragments", ()):
            label = _words(record.get("fragment", ""))
            tags = {tag.lower() for tag in record.get("frag_tags", ())}
            if wing.search(label) and "deploy" in tags | set(label.split()):
                return clip, record
    return None, None


def _find_hull_parts(clips):
    """``(clip, mode)`` of each fin, cargo tray and cockpit armor clip the model names itself.

    No fragment plays them: the game drives them from its landing gear and cargo states, which
    the package does not hold, so the clip name decides (WOR-3496). In flight the cargo tray and
    the armor are retracted and the fins are out. A fin with its own retract clip is out at the
    end of its deploy clip (L-21 Wolf). A lone fin clip starts in flight (X1 Velocity), as a lone
    wing clip does (Zeus)."""
    named = [
        clip for clip in clips
        if not clip.get("owner_entity") and not clip.get("fragments") and "/" not in clip["name"]
    ]
    names = {_words(clip["name"]) for clip in named}
    parts = []
    for clip in named:
        name = _words(clip["name"])
        words = set(name.split())
        if "retract" in words and words & {"cargo", "armor"}:
            parts.append((clip, "snap_last"))
        elif "deploy" in words and words & {"fin", "fins"}:
            parts.append((clip, "snap_last" if name.replace("deploy", "retract") in names else "snap_first"))
    return parts


def _find_outrigger_retract(clips):
    """The clip that pulls in a ground vehicle's support legs (Centurion, Ballista), which
    rest with their feet out. Found by name: its fragment has no Deploy or Retract tag."""
    return next((clip for clip in clips if {"outrigger", "retract"} <= set(_words(clip["name"]).split())), None)


def _closes(clips, fragments):
    """``(clip, record)`` of each ``Close`` record of the ship itself for these FragmentIDs. Some
    ships rest open: the Mustang's ladder is down, the Constellation's turret doors are apart.
    The record says if the clip plays in reverse."""
    return [
        (clip, record) for clip in clips if not clip.get("owner_entity") for record in clip.get("fragments", ())
        if record.get("fragment", "").casefold() in fragments
        and "close" in {tag.casefold() for tag in record.get("frag_tags", ())}
    ]


def _engine_nozzles(package, clips, objects):
    """``(clip, record, objects of that engine)`` of each nozzle clip that follows the thrust.

    The clip runs from open (first frame) to closed (last frame, engine off). A ship that hovers
    with its engines on shows the middle of it: Clipper, Gladiator, Buccaneer and Reliant game
    shots (WOR-3482). The rest pose of a model can be anywhere in the clip. Engines share bone
    names but not angles, so a clip may move its own engine only. Only main engines are posed: a
    maneuver thruster with nozzle flaps is a hover engine, off in cruise, and keeps its rest pose
    (the Liberator's, closed at the first frame, WOR-3715). The Redeemer's jaws have another driver
    and also keep their rest pose, as does an engine of an export without the driver.

    The outermost node of an engine is its mount and never moves: the clip holds it at no
    rotation, but the Paladin mounts its engines turned by 90 degrees."""
    drivers = {
        child.entity_name: child.raw.get("thruster_anim_driver") for child in package.scene.children
        if child.raw.get("item_type") == _MAIN_ENGINE_TYPE
    }
    for clip in clips:
        owner = clip.get("owner_entity")
        if (drivers.get(owner) or "").casefold() not in _THRUST_DRIVERS:
            continue
        for record in clip.get("fragments", ()):
            if record.get("fragment", "").casefold() == _NOZZLE_FRAGMENT:
                engine = {
                    part for obj in objects if obj.get(PROP_ENTITY_NAME) == owner
                    for part in (obj, *obj.children_recursive)
                }
                anchors = {part for part in engine if part.parent not in engine}
                yield clip, record, {
                    part for part in engine if part.parent not in anchors or part.type == "ARMATURE"
                }


def _is_fitted(root, clip):
    """False when the clip has bones and the package has none of them: its item is not in
    the loadout (the MPUV's arm). A clip without bones is broken data, so it stays an error."""
    bones = ops._normalized_bone_channels(clip)
    return not bones or any(
        key in bones for obj in ops._iter_candidate_bone_objects(root) for key in ops._object_bone_hash_keys(obj)
    )


def apply_flight_pose(context, root) -> FlightPose:
    """Pose the whole ship for flight: cruise, mining or tractor arm in, wings and fins out,
    cargo tray and cockpit armor in, support legs in, ladder folded, turret doors closed, engine
    nozzles half open.

    Each step is a layer: it keeps the pose of every bone its clip does not drive. A ship
    without a fitted arm, a wing clip, a fin, tray or armor clip, an outrigger clip, a ladder, a turret door fragment
    or a nozzle clip skips that step. An engine that has neither the objects nor the bones of its
    nozzle clip keeps its rest pose, and the clip is in ``unbound_nozzle_clips``.
    If any step fails, the ship returns to bind and this raises.
    ``apply_landing_gear_pose(..., "bind")`` resets.
    """
    def play(clip, record, mode, targets=None):
        return ops._apply_animation_mode_for_clip(
            context, root, package, ops._hydrate_animation_clip(package, clip), mode,
            fragment=record, reverse_playback=ops._effective_fragment_reverse_playback(record), targets=targets,
        )

    def layer(what, clip, record, mode):
        updated = play(clip, record, mode)
        if not updated:
            raise RuntimeError(f"Could not pose the {what}: {clip['name']} moved nothing")
        return updated

    try:
        result = FlightPose(apply_cruise_pose(context, root))
        package = ops._load_package_from_root(root)
        problems = [gear.problem for gear in result.cruise.gear.assemblies if gear.problem]
        if problems:
            raise RuntimeError("Could not stow the landing gear: " + ", ".join(problems))
        clips = ops._animation_clips(package)
        arm = _find_arm_extend(clips)
        if arm and _is_fitted(root, ops._hydrate_animation_clip(package, arm)):
            result.arm_updated_count = layer("arm", arm, None, "snap_first")
            result.arm_clip = arm["name"]
        wings, record = _find_wing_deploy(clips)
        if wings:
            # A wing clip that no fragment plays follows a vehicle variable. The game shows
            # its start in flight: the Zeus fins tilt out there and are upright at its end (WOR-3468).
            mode = "snap_last" if wings.get("fragments") else "snap_first"
            result.wing_updated_count = layer("wings", wings, record, mode)
            result.wing_clip = wings["name"]
        for part, mode in _find_hull_parts(clips):
            if _is_fitted(root, ops._hydrate_animation_clip(package, part)):
                result.part_updated_count += layer("hull part", part, None, mode)
                result.part_clips.append(part["name"])
        legs = _find_outrigger_retract(clips)
        if legs:
            result.outrigger_updated_count = layer("support legs", legs, None, "snap_last")
            result.outrigger_clip = legs["name"]
        for ladder, record in _closes(clips, _LADDER_FRAGMENTS):
            result.ladder_updated_count += layer("ladder", ladder, record, "snap_last")
            result.ladder_clips.append(ladder["name"])
        for doors, record in _closes(clips, _TURRET_DOOR_FRAGMENTS):
            result.turret_door_updated_count += layer("turret doors", doors, record, "snap_last")
            result.turret_door_clips.append(doors["name"])
        for nozzle, record, engine in _engine_nozzles(package, clips, ops._iter_package_objects(root)):
            # The petals are node objects, or bones of a skinned mesh (Hornet, M50, Hull C).
            updated = play(nozzle, record, "snap_middle", engine) or ops._apply_middle_pose_to_rigs(
                ops._hydrate_animation_clip(package, nozzle), engine
            )
            result.nozzle_updated_count += updated
            (result.nozzle_clips if updated else result.unbound_nozzle_clips).append(nozzle["name"])
    except Exception:
        ops._restore_bind_pose(root)
        raise
    finally:
        root[ops._ANIMATION_MODES_PROP] = "{}"
        context.view_layer.update()
    return result
