"""Собирает холодное оружие из набора Synty POLYGON Apocalypse в glb для Bevy.

Запуск (нужен Blender 4.4+ или `pip install bpy`):
    python tools/convert_synty_melee.py <набор> <папка выхода>
    blender --background --python tools/convert_synty_melee.py -- <набор> <папка выхода>

<набор> — файл `POLYGON - Apocalypse Pack v1.09.unitypackage` или папка, где он
лежит. <папка выхода> — обычно `assets/weapons`. На каждое оружие из MELEE
получается `<имя>.glb` (имя как `model` у предмета в assets/items.ron).

Координаты как ждёт игра (см. client/src/weapon/melee.rs): начало там, где
рукоять в кулаке, длина оружия уходит в -Z, лезвие (у топора, ножа) к +Y.
Метры.

Ассеты Synty в открытый репозиторий не кладём: glb собирается только локально.
"""
import math
import os
import sys
import tempfile

import bpy
from mathutils import Matrix, Vector

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from convert_synty_weapons import ROOT, TEXTURE, args, extract, find_package  # noqa: E402

# Имя файла в игре -> модель в наборе и где рукоять (Y в FBX, вдоль длины).
# У моделей набора длина вдоль Y, лезвие к -Z.
MELEE = {
    "bat_01": ("SM_Wep_Bat_Wood_01", -0.08),
    "knife_01": ("SM_Wep_Melee_HuntingKnife_01", 0.01),
    "axe_01": ("SM_Wep_WoodAxe_01", 0.28),
}


def convert(fbx: str, model: str, grip_y: float, texture: str, out: str):
    bpy.ops.wm.read_factory_settings(use_empty=True)
    bpy.ops.import_scene.fbx(filepath=fbx)

    def to_world(obj):
        m = obj.matrix_basis
        if obj.parent:
            m = to_world(obj.parent) @ obj.matrix_parent_inverse @ m
        return m

    # Только сама модель, без обвесов (гвозди на бите и т.п.).
    root = next(o for o in bpy.data.objects if o.type == "MESH" and o.name == model)
    world = to_world(root)
    for obj in list(bpy.data.objects):
        if obj is not root:
            bpy.data.objects.remove(obj)

    # Рукоять в начало, длина в +Y Blender (= -Z в игре), лезвие с -Z на
    # +Z Blender (= +Y в игре): поворот на 180° вокруг Y и вокруг Z.
    shift = Matrix.Translation(Vector((0.0, -grip_y, 0.0)))
    turn = Matrix.Rotation(math.pi, 4, "Y") @ Matrix.Rotation(math.pi, 4, "Z")
    root.data.transform(turn @ shift @ world)
    root.parent = None
    root.matrix_basis = Matrix.Identity(4)

    paint = bpy.data.materials.new("Weapon")
    paint.use_nodes = True
    bsdf = paint.node_tree.nodes["Principled BSDF"]
    bsdf.inputs["Roughness"].default_value = 0.6
    tex = paint.node_tree.nodes.new("ShaderNodeTexImage")
    tex.image = bpy.data.images.load(texture)
    paint.node_tree.links.new(tex.outputs["Color"], bsdf.inputs["Base Color"])
    root.data.materials.clear()
    root.data.materials.append(paint)
    root.name = "Body"

    bpy.ops.export_scene.gltf(
        filepath=out,
        export_format="GLB",
        export_yup=True,
        export_animations=False,
        export_apply=True,
    )
    ys = [v.co.y for v in root.data.vertices]
    print(f"{os.path.basename(out)}: длина от {min(ys):.2f} до {max(ys):.2f} м от рукояти")


def main():
    src, out_dir = args()
    os.makedirs(out_dir, exist_ok=True)
    tmp = tempfile.mkdtemp()
    models = {key: ROOT + f"Models/{model}.fbx" for key, (model, _) in MELEE.items()}
    files = extract(find_package(src), list(models.values()) + [TEXTURE], tmp)
    for key, (model, grip) in MELEE.items():
        convert(files[models[key]], model, grip, files[TEXTURE], os.path.join(out_dir, f"{key}.glb"))
    print(f"Готово: {out_dir}")


if __name__ == "__main__":
    main()
