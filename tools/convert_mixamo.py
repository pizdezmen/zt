"""Собирает все FBX с Mixamo в один player.glb для Bevy.

Запуск (нужен Blender 4.4+ или `pip install bpy`):
    blender --background --python tools/convert_mixamo.py -- <папка_с_fbx> <выход.glb>
    python tools/convert_mixamo.py <папка_с_fbx> <выход.glb>        # если стоит модуль bpy

Модель (меш + скелет) берётся из BASE_FILE, анимации из всех остальных FBX.
Каждая анимация получает имя по файлу: "Crouched Walking.fbx" -> "crouched_walking".
Для клипов из IN_PLACE убирается горизонтальное смещение бёдер (root motion),
чтобы персонажа двигал код, а не анимация. В конце tools/jumps_in_place.py
убирает из прыжков подъём вверх: высоту прыжка даёт физика.
"""
import glob
import os
import sys

import bpy

BASE_FILE = "Breathing Idle.fbx"
SKIP = {"Left Strafe Walking (1).fbx"}  # дубль
IN_PLACE = {
    "Crouched Walking.fbx",
    "Crawling.fbx",
    "Running Jump.fbx",
    "Running Slide.fbx",
    "Jump Over.fbx",
    "Standing Dodge Left.fbx",
}
HIPS = 'pose.bones["mixamorig:Hips"].location'


def clip_name(path: str) -> str:
    return os.path.splitext(os.path.basename(path))[0].lower().replace(" ", "_")


def import_fbx(path: str):
    before = set(bpy.data.objects)
    bpy.ops.import_scene.fbx(filepath=path)
    new = [o for o in bpy.data.objects if o not in before]
    arm = next(o for o in new if o.type == "ARMATURE")
    return new, arm


def fcurves_of(action):
    # Blender 4.4+: «слоистые» экшены; раньше: action.fcurves
    if hasattr(action, "layers") and len(action.layers):
        for layer in action.layers:
            for strip in layer.strips:
                for bag in strip.channelbags:
                    yield from bag.fcurves
    else:
        yield from action.fcurves


def strip_root_motion(action):
    for fc in fcurves_of(action):
        if fc.data_path != HIPS or len(fc.keyframe_points) < 2:
            continue
        kps = fc.keyframe_points
        t0, v0 = kps[0].co
        t1, v1 = kps[-1].co
        if t1 == t0:
            continue
        slope = (v1 - v0) / (t1 - t0)
        for kp in kps:
            d = slope * (kp.co[0] - t0)
            kp.co[1] -= d
            kp.handle_left[1] -= d
            kp.handle_right[1] -= d
        fc.update()


def add_track(arm, action, name):
    track = arm.animation_data.nla_tracks.new()
    track.name = name
    start = int(action.frame_range[0])
    strip = track.strips.new(name, start, action)
    if hasattr(strip, "action_slot") and len(getattr(action, "slots", [])):
        strip.action_slot = action.slots[0]
    track.mute = False


def main(src: str, out: str):
    bpy.ops.wm.read_factory_settings(use_empty=True)
    scene = bpy.context.scene
    scene.render.fps = 30

    files = sorted(f for f in glob.glob(os.path.join(src, "*.fbx")) if os.path.basename(f) not in SKIP)
    base = os.path.join(src, BASE_FILE)
    _, arm = import_fbx(base)
    arm.name = "Player"
    if arm.animation_data is None:
        arm.animation_data_create()
    base_action = arm.animation_data.action
    base_action.name = clip_name(base)
    arm.animation_data.action = None
    add_track(arm, base_action, base_action.name)

    for f in files:
        if os.path.abspath(f) == os.path.abspath(base):
            continue
        objs, other = import_fbx(f)
        action = other.animation_data.action
        other.animation_data.action = None
        name = clip_name(f)
        action.name = name
        action.use_fake_user = True
        if os.path.basename(f) in IN_PLACE:
            strip_root_motion(action)
        for o in objs:
            bpy.data.objects.remove(o, do_unlink=True)
        add_track(arm, action, name)
        print("clip:", name, tuple(action.frame_range), flush=True)

    bpy.ops.export_scene.gltf(
        filepath=out,
        export_format="GLB",
        export_animation_mode="NLA_TRACKS",
        export_anim_single_armature=True,
        export_skins=True,
        export_yup=True,
    )
    print("written", out, os.path.getsize(out), "bytes")

    # Высоту прыжка даёт физика, из клипов прыжков подъём тела убираем.
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    import jumps_in_place
    jumps_in_place.main(out)


if __name__ == "__main__":
    argv = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else sys.argv[1:]
    main(argv[0], argv[1])
