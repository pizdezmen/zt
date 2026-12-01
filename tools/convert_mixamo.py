"""Собирает анимации Mixamo в один player.glb для Bevy.

Какие клипы брать и как их назвать, написано в assets/player_anims.ron.

Запуск из корня репозитория (нужен Blender 4.4+ или `pip install bpy`):
    python tools/convert_mixamo.py
    blender --background --python tools/convert_mixamo.py

По умолчанию: список assets/player_anims.ron, FBX ищутся сначала в
assets/Mixamo/YBot, потом в mixamo/ (старая папка), выход
assets/characters/player.glb. Всё можно поменять:
    python tools/convert_mixamo.py --list <файл.ron> --out <выход.glb> --from <папка> [--from <папка>...]

Модель (меш + скелет) берётся из `base`, анимации из `clips`. Если какого-то
файла нет ни в одной папке, сборщик ничего не пишет и перечисляет, чего не
хватает. Для клипов с `in_place: true` убирается горизонтальное смещение
бёдер (root motion), чтобы персонажа двигал код, а не анимация. В конце
tools/jumps_in_place.py убирает из прыжков подъём вверх: высоту прыжка даёт
физика.
"""
import argparse
import os
import re
import sys

HIPS = 'pose.bones["mixamorig:Hips"].location'
DEFAULT_LIST = "assets/player_anims.ron"
DEFAULT_FROM = ["assets/Mixamo/YBot", "mixamo"]
DEFAULT_OUT = "assets/characters/player.glb"


def read_list(path: str):
    """Простое чтение assets/player_anims.ron: base и записи clips.
    Полный разбор RON не нужен, формат записей фиксированный."""
    text = re.sub(r"//[^\n]*", "", open(path, encoding="utf-8").read())
    base = re.search(r'base:\s*"([^"]+)"', text)
    if base is None or "clips" not in text:
        sys.exit(f"{path}: нет base или clips")
    clips = []
    for m in re.finditer(r"\(([^()]*)\)", text[text.index("clips"):]):
        body = m.group(1)
        name = re.search(r'name:\s*"([^"]+)"', body)
        file = re.search(r'file:\s*"([^"]+)"', body)
        if not name or not file:
            sys.exit(f"{path}: непонятная запись ({body.strip()})")
        in_place = re.search(r"in_place:\s*true", body) is not None
        clips.append((name.group(1), file.group(1), in_place))
    names = ["breathing_idle"] + [c[0] for c in clips]
    dup = sorted({n for n in names if names.count(n) > 1})
    if dup:
        sys.exit(f"{path}: имена повторяются: {dup}")
    return base.group(1), clips


def find(file: str, folders):
    for folder in folders:
        path = os.path.join(folder, file)
        if os.path.exists(path):
            return path
    return None


def import_fbx(path: str):
    import bpy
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


def main(list_path: str, folders, out: str):
    base_file, clips = read_list(list_path)
    base = find(base_file, folders)
    paths = {name: find(file, folders) for name, file, _ in clips}
    missing = [base_file] if base is None else []
    missing += [file for name, file, _ in clips if paths[name] is None]
    if missing:
        sys.exit("Нет файлов (искал в " + ", ".join(folders) + "):\n  " + "\n  ".join(missing))

    import bpy
    bpy.ops.wm.read_factory_settings(use_empty=True)
    bpy.context.scene.render.fps = 30

    _, arm = import_fbx(base)
    arm.name = "Player"
    if arm.animation_data is None:
        arm.animation_data_create()
    base_action = arm.animation_data.action
    base_action.name = "breathing_idle"
    arm.animation_data.action = None
    add_track(arm, base_action, base_action.name)

    for name, _file, in_place in clips:
        objs, other = import_fbx(paths[name])
        action = other.animation_data.action
        other.animation_data.action = None
        action.name = name
        action.use_fake_user = True
        if in_place:
            strip_root_motion(action)
        for o in objs:
            bpy.data.objects.remove(o, do_unlink=True)
        add_track(arm, action, name)
        print("clip:", name, tuple(action.frame_range), flush=True)

    os.makedirs(os.path.dirname(os.path.abspath(out)), exist_ok=True)
    bpy.ops.export_scene.gltf(
        filepath=out,
        export_format="GLB",
        export_animation_mode="NLA_TRACKS",
        export_anim_single_armature=True,
        export_skins=True,
        export_yup=True,
    )
    print("written", out, os.path.getsize(out), "bytes,", len(clips) + 1, "clips")

    # Высоту прыжка даёт физика, из клипов прыжков подъём тела убираем.
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    import jumps_in_place
    jumps_in_place.main(out)


if __name__ == "__main__":
    if "--" in sys.argv:
        argv = sys.argv[sys.argv.index("--") + 1:]
    elif "--python" in sys.argv:
        argv = []  # blender --background --python ... без своих аргументов
    else:
        argv = sys.argv[1:]
    parser = argparse.ArgumentParser(description="Собрать player.glb из FBX Mixamo")
    parser.add_argument("--list", default=DEFAULT_LIST, help="список клипов (.ron)")
    parser.add_argument("--from", dest="folders", action="append", help="папка с FBX (можно несколько)")
    parser.add_argument("--out", default=DEFAULT_OUT, help="куда записать .glb")
    a = parser.parse_args(argv)
    main(a.list, a.folders or DEFAULT_FROM, a.out)
