"""Собирает зомби из набора Synty POLYGON City Zombies в один zombies.glb для Bevy.

Запуск (нужен Blender 4.4+ или `pip install bpy`):
    python tools/convert_synty_zombies.py <папка PolygonZombies> <выход.glb> [player.glb]
    blender --background --python tools/convert_synty_zombies.py -- <папка PolygonZombies> <выход.glb> [player.glb]

<папка PolygonZombies> — распакованная из .unitypackage папка, где лежат
Models/Zombies.fbx и Textures/PolygonZombie_Texture_01_A.png.
В Zombies.fbx около 50 зомби на одном скелете. В glb идут все, каждый отдельным
мешем со своим именем (Zombie_Police_Male_01 и т.д.), игра показывает нужного.

Анимации. У Synty свой скелет (Hips, Spine_01, Shoulder_L...), клипы Mixamo
(mixamorig:Hips...) к нему напрямую не подходят. Если передать player.glb
(собран tools/convert_mixamo.py), клипы из CLIPS переносятся на скелет Synty:
каждая кость повторяет поворот своей кости Mixamo относительно T-позы, бёдра
ещё и смещение (с поправкой на рост).

Ассеты Synty в открытый репозиторий не кладём: glb собирается только локально.
"""
import os
import sys

import bpy
from mathutils import Matrix

TEXTURE = "Textures/PolygonZombie_Texture_01_A.png"

# Клип Mixamo в player.glb -> имя клипа у зомби.
CLIPS = {
    "breathing_idle": "idle",
    "walking": "walk",
    "running": "run",
    "punching": "attack",
}

# Кость Mixamo (без "mixamorig:") -> кость Synty.
BONES = {
    "Hips": "Hips",
    "Spine": "Spine_01",
    "Spine1": "Spine_02",
    "Spine2": "Spine_03",
    "Neck": "Neck",
    "Head": "Head",
}
for side, s in (("Left", "L"), ("Right", "R")):
    BONES.update({
        f"{side}Shoulder": f"Clavicle_{s}",
        f"{side}Arm": f"Shoulder_{s}",
        f"{side}ForeArm": f"Elbow_{s}",
        f"{side}Hand": f"Hand_{s}",
        f"{side}UpLeg": f"UpperLeg_{s}",
        f"{side}Leg": f"LowerLeg_{s}",
        f"{side}Foot": f"Ankle_{s}",
        f"{side}ToeBase": f"Ball_{s}",
    })


def args():
    a = sys.argv
    a = a[a.index("--") + 1:] if "--" in a else a[1:]
    if len(a) not in (2, 3):
        sys.exit(__doc__)
    return a


def rot(m: Matrix) -> Matrix:
    """Только поворот матрицы, 4x4."""
    return m.to_quaternion().to_matrix().to_4x4()


def import_zombies(src: str):
    bpy.ops.import_scene.fbx(filepath=os.path.join(src, "Models", "Zombies.fbx"))
    arm = next(o for o in bpy.data.objects if o.type == "ARMATURE")
    arm.name = "Zombie"

    # Анимации в FBX нет (только поза), убираем пустой клип.
    for action in list(bpy.data.actions):
        bpy.data.actions.remove(action)
    for obj in bpy.data.objects:
        if obj.animation_data:
            obj.animation_data_clear()

    # В Unity текстуру ставит материал, а в FBX её нет: ставим атлас сами.
    image = bpy.data.images.load(os.path.join(src, TEXTURE))
    mat = bpy.data.materials.new("PolygonZombie")
    mat.use_nodes = True
    bsdf = mat.node_tree.nodes["Principled BSDF"]
    bsdf.inputs["Roughness"].default_value = 0.9
    tex = mat.node_tree.nodes.new("ShaderNodeTexImage")
    tex.image = image
    mat.node_tree.links.new(tex.outputs["Color"], bsdf.inputs["Base Color"])
    for obj in bpy.data.objects:
        if obj.type == "MESH":
            obj.data.materials.clear()
            obj.data.materials.append(mat)

    # Скелет в FBX повёрнут и уменьшен в 100 раз: переносим это в сами кости и меши.
    bpy.ops.object.select_all(action="SELECT")
    bpy.context.view_layer.objects.active = arm
    bpy.ops.object.transform_apply(location=False, rotation=True, scale=True)
    bpy.ops.object.select_all(action="DESELECT")
    return arm


def add_track(arm, action, name):
    track = arm.animation_data.nla_tracks.new()
    track.name = name
    strip = track.strips.new(name, int(action.frame_range[0]), action)
    if hasattr(strip, "action_slot") and len(getattr(action, "slots", [])):
        strip.action_slot = action.slots[0]
    track.mute = False


def retarget(target, player_glb: str):
    before = set(bpy.data.objects)
    bpy.ops.import_scene.gltf(filepath=player_glb)
    new = [o for o in bpy.data.objects if o not in before]
    source = next(o for o in new if o.type == "ARMATURE")
    actions = {a.name: a for a in bpy.data.actions}

    prefix = "mixamorig:"
    pairs = [
        (source.pose.bones[prefix + s], target.pose.bones[t])
        for s, t in BONES.items()
        if prefix + s in source.pose.bones and t in target.pose.bones
    ]
    mapped = {t.name: s for s, t in pairs}

    s_obj = rot(source.matrix_world)
    t_obj = rot(target.matrix_world)
    to_target = t_obj.inverted() @ s_obj  # из мира источника в пространство цели

    # Рост: высота бёдер в T-позе, в метрах мира.
    s_hips = source.pose.bones[prefix + "Hips"]
    t_hips = target.pose.bones["Hips"]
    s_hips_rest = source.matrix_world @ s_hips.bone.head_local
    t_hips_rest = target.matrix_world @ t_hips.bone.head_local
    scale = t_hips_rest.z / s_hips_rest.z

    if target.animation_data is None:
        target.animation_data_create()
    scene = bpy.context.scene

    # Кости цели от корня к листьям.
    order = []
    def walk(b):
        order.append(target.pose.bones[b.name])
        for c in b.children:
            walk(c)
    for b in target.data.bones:
        if b.parent is None:
            walk(b)

    for src_name, dst_name in CLIPS.items():
        action = actions.get(src_name)
        if action is None:
            print("нет клипа", src_name, "в", player_glb)
            continue
        if source.animation_data is None:
            source.animation_data_create()
        source.animation_data.action = action
        if hasattr(source.animation_data, "action_slot") and len(getattr(action, "slots", [])):
            source.animation_data.action_slot = action.slots[0]

        out = bpy.data.actions.new(dst_name)
        out.use_fake_user = True
        target.animation_data.action = out
        start, end = (int(round(x)) for x in action.frame_range)
        for frame in range(start, end + 1):
            scene.frame_set(frame)
            # Позы в пространстве скелета цели, считаем сами от корня.
            posed = {}
            for pb in order:
                rest = pb.bone.matrix_local
                if pb.parent:
                    parent_rest = pb.parent.bone.matrix_local
                    base = posed[pb.parent.name] @ parent_rest.inverted() @ rest
                else:
                    base = rest.copy()
                src = mapped.get(pb.name)
                if src is None:
                    posed[pb.name] = base
                    pb.matrix_basis = Matrix.Identity(4)
                    continue
                # Поворот кости источника относительно её T-позы, в мире.
                delta = s_obj @ rot(src.matrix) @ rot(src.bone.matrix_local).inverted() @ s_obj.inverted()
                want = t_obj.inverted() @ delta @ t_obj @ rot(rest)
                want.translation = base.translation
                if pb.name == "Hips":
                    move = to_target @ (src.matrix.translation - src.bone.head_local).to_4d()
                    want.translation = rest.translation + move.to_3d() * scale * source.matrix_world.to_scale()[0] / target.matrix_world.to_scale()[0]
                posed[pb.name] = want
                pb.matrix_basis = base.inverted() @ want
            for pb in order:
                if pb.name in mapped:
                    pb.keyframe_insert("rotation_quaternion", frame=frame - start)
                    if pb.name == "Hips":
                        pb.keyframe_insert("location", frame=frame - start)
        target.animation_data.action = None
        for pb in target.pose.bones:
            pb.matrix_basis = Matrix.Identity(4)
        add_track(target, out, dst_name)
        print("клип:", dst_name, "кадров", end - start + 1, flush=True)

    for o in new:
        bpy.data.objects.remove(o, do_unlink=True)
    for name in list(actions):
        if name in bpy.data.actions and bpy.data.actions[name].users == 0:
            bpy.data.actions.remove(bpy.data.actions[name])


def split_scenes(arm):
    """Каждый зомби в своей сцене glTF: своя копия скелета и один меш, чтобы
    игра создавала только нужную модель, а не все 50 сразу. Экспортёр кладёт
    в сцену всех детей скелета, поэтому скелет копируем для каждого меша."""
    main_scene = bpy.context.scene
    meshes = sorted((o for o in main_scene.objects if o.type == "MESH"), key=lambda o: o.name)
    for mesh in meshes:
        scene = bpy.data.scenes.new(mesh.name)
        scene.render.fps = main_scene.render.fps
        copy = arm.copy()  # кости общие, анимации (дорожки NLA) копируются
        scene.collection.objects.link(copy)
        scene.collection.objects.link(mesh)
        mesh.parent = copy
        for mod in mesh.modifiers:
            if mod.type == "ARMATURE":
                mod.object = copy
    bpy.data.objects.remove(arm, do_unlink=True)
    for obj in list(main_scene.collection.objects):
        main_scene.collection.objects.unlink(obj)
    for coll in list(main_scene.collection.children):
        for obj in list(coll.objects):
            coll.objects.unlink(obj)
    bpy.data.scenes.remove(main_scene)
    print("сцен:", len(bpy.data.scenes))


def rename_armatures(path: str, name: str):
    """Копии скелета Blender назвал Zombie.001, Zombie.002...: в glb всем
    возвращаем одно имя. Bevy находит кости по пути имён от скелета, так что
    клипы подходят к любому зомби только при одинаковом имени."""
    import json
    import struct

    data = open(path, "rb").read()
    json_len = struct.unpack_from("<I", data, 12)[0]
    doc = json.loads(data[20:20 + json_len])
    rest = data[20 + json_len:]
    for node in doc["nodes"]:
        if node.get("name", "").startswith(name + "."):
            node["name"] = name
    chunk = json.dumps(doc, separators=(",", ":")).encode()
    chunk += b" " * (-len(chunk) % 4)
    header = struct.pack("<III", 0x46546C67, 2, 12 + 8 + len(chunk) + len(rest))
    with open(path, "wb") as f:
        f.write(header + struct.pack("<II", len(chunk), 0x4E4F534A) + chunk + rest)


def main():
    a = args()
    src, out = a[0], a[1]
    bpy.ops.wm.read_factory_settings(use_empty=True)
    bpy.context.scene.render.fps = 30
    arm = import_zombies(src)
    for pb in arm.pose.bones:
        pb.rotation_mode = "QUATERNION"
    if len(a) == 3:
        retarget(arm, a[2])

    arm_name = arm.name
    split_scenes(arm)

    os.makedirs(os.path.dirname(os.path.abspath(out)), exist_ok=True)
    bpy.ops.export_scene.gltf(
        use_active_scene=False,
        filepath=out,
        export_format="GLB",
        export_animation_mode="NLA_TRACKS",
        export_anim_single_armature=True,
        export_skins=True,
        export_yup=True,
    )
    rename_armatures(out, arm_name)
    print("Готово:", out)


main()
