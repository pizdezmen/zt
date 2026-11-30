"""Собирает оружие из набора Synty POLYGON Apocalypse в glb для Bevy.

Запуск (нужен Blender 4.4+ или `pip install bpy`):
    python tools/convert_synty_weapons.py <набор> <папка выхода>
    blender --background --python tools/convert_synty_weapons.py -- <набор> <папка выхода>

<набор> — файл `POLYGON - Apocalypse Pack v1.09.unitypackage` или папка, где он
лежит. Распаковывать не нужно: скрипт сам берёт из него модели и текстуру.
<папка выхода> — обычно `assets/weapons`. На каждое оружие из WEAPONS
получается `<имя>.glb` (имя как `model` у предмета в assets/items.ron).

В glb подвижные части оружия отдельными узлами, игра двигает их сама:
  Body      корпус,
  Slide     затвор (откатывается назад при выстреле),
  Magazine  магазин,
  Trigger   спуск.
И пустые точки для рук (см. client/src/weapon/pose.rs):
  MuzzlePoint   дуло,
  SupportPoint  куда левую руку (цевьё, у пистолета под рукоять),
  StockPoint    приклад (у длинных стволов, упирается в плечо).
Обвесы из набора (глушитель, приклад) не берутся.
Координаты как у оружия в игре: ствол смотрит в -Z, вверх +Y, метры.
Начало координат там, где оружие держит рука (верх рукояти), как в наборе.
В конце скрипт печатает, где дуло (для проверки).

Ассеты Synty в открытый репозиторий не кладём: glb собирается только локально.
"""
import glob
import math
import os
import sys
import tarfile
import tempfile

import bpy
from mathutils import Matrix, Vector

ROOT = "Assets/PolygonApocalypse/"
# У оружия набора один общий материал PolygonApocalypse_Material_01_A.
TEXTURE = ROOT + "Textures/PolygonApocalypse_Texture_01_A.png"

# Имя файла в игре -> модель в наборе и какие части взять (суффикс узла FBX
# после имени модели -> имя узла в glb).
# Третье поле: длинный ли ствол (держат двумя руками у плеча).
WEAPONS = {
    "pistol_01": (
        "SM_Wep_Pistol_01",
        {"": "Body", "_Slide_01": "Slide", "_Magazine_01": "Magazine", "_Trigger_01": "Trigger"},
        False,
    ),
    "revolver_01": (
        "SM_Wep_Revolver_01",
        {"": "Body", "_Cylinder_01": "Frame", "_Cylinder_Spin_01": "Cylinder",
         "_Hammer_01": "Hammer", "_Trigger_01": "Trigger"},
        False,
    ),
    "smg_01": (
        "SM_Wep_SubMGun_01",
        {"": "Body", "_Slide_01": "Slide", "_Magazine_01": "Magazine", "_Trigger_01": "Trigger"},
        True,
    ),
    "rifle_01": (
        "SM_Wep_AssaultRifle_01",
        {"": "Body", "_Slide_01": "Slide", "_Magazine_01": "Magazine", "_Trigger_01": "Trigger"},
        True,
    ),
    "hunting_rifle_01": (
        "SM_Wep_HuntingRifle_01",
        {"": "Body", "_Bolt_01": "Bolt", "_Scope_01": "Scope", "_Trigger_01": "Trigger"},
        True,
    ),
    "shotgun_01": (
        "SM_Wep_Shotgun_01",
        {"": "Body", "_Handle_01": "Grip", "_Trigger_01": "Trigger"},
        True,
    ),
}


def args():
    a = sys.argv
    a = a[a.index("--") + 1:] if "--" in a else a[1:]
    if len(a) != 2:
        sys.exit(__doc__)
    return a


def find_package(path: str) -> str:
    if os.path.isfile(path):
        return path
    found = glob.glob(os.path.join(path, "*.unitypackage"))
    if len(found) != 1:
        sys.exit(f"В {path} нет .unitypackage (или их несколько)")
    return found[0]


def extract(package: str, wanted: list[str], dest: str) -> dict[str, str]:
    """Достаёт файлы из .unitypackage по их пути в Unity (см. convert_synty_vehicles.py)."""
    paths, assets = {}, {}
    with tarfile.open(package, "r:gz") as tar:
        for m in tar:
            guid, _, name = m.name.lstrip("./").partition("/")
            if name == "pathname":
                paths[guid] = tar.extractfile(m).read().decode().splitlines()[0]
            elif name == "asset":
                assets[guid] = m
        out = {}
        for guid, path in paths.items():
            if path in wanted and guid in assets:
                file = os.path.join(dest, os.path.basename(path))
                with open(file, "wb") as f:
                    f.write(tar.extractfile(assets[guid]).read())
                out[path] = file
    missing = [w for w in wanted if w not in out]
    if missing:
        sys.exit(f"В наборе нет {missing}")
    return out


def convert(fbx: str, model: str, parts: dict[str, str], long: bool, texture: str, out: str):
    bpy.ops.wm.read_factory_settings(use_empty=True)
    bpy.ops.import_scene.fbx(filepath=fbx)

    # Матрицы считаем сами: matrix_world у детей после импорта не обновлена.
    def to_world(obj):
        m = obj.matrix_basis
        if obj.parent:
            m = to_world(obj.parent) @ obj.matrix_parent_inverse @ m
        return m

    keep = {}
    for obj in list(bpy.data.objects):
        suffix = obj.name.removeprefix(model)
        if obj.type == "MESH" and suffix in parts:
            keep[parts[suffix]] = (obj, to_world(obj))
    for obj in list(bpy.data.objects):
        if not any(obj is o for o, _ in keep.values()):
            bpy.data.objects.remove(obj)
    missing = [p for p in parts.values() if p not in keep]
    if missing:
        sys.exit(f"{model}: нет частей {missing}")

    # Ствол в FBX смотрит в -Y Blender (= +Z glTF). В игре вперёд это -Z,
    # поворачиваем на 180° вокруг вертикали.
    turn = Matrix.Rotation(math.pi, 4, "Z")
    paint = bpy.data.materials.new("Weapon")
    paint.use_nodes = True
    bsdf = paint.node_tree.nodes["Principled BSDF"]
    bsdf.inputs["Roughness"].default_value = 0.6
    tex = paint.node_tree.nodes.new("ShaderNodeTexImage")
    tex.image = bpy.data.images.load(texture)
    paint.node_tree.links.new(tex.outputs["Color"], bsdf.inputs["Base Color"])
    for name, (obj, world) in keep.items():
        obj.data.transform(turn @ world)
        obj.parent = None
        obj.matrix_basis = Matrix.Identity(4)
        obj.data.materials.clear()
        obj.data.materials.append(paint)
        obj.name = name

    # Дуло: передний край корпуса и затвора, по центру ствола.
    front = [obj.data.vertices for name, (obj, _) in keep.items() if name in ("Body", "Slide")]
    verts = [v.co for vs in front for v in vs]
    tip_y = max(v.y for v in verts)
    near = [v for v in verts if v.y > tip_y - 0.01]
    tip_z = sum(v.z for v in near) / len(near)
    body = [v.co for v in keep["Body"][0].data.vertices]
    if long:
        # Приклад: задний край корпуса. Цевьё: низ корпуса на середине ствола.
        back_y = min(v.y for v in body)
        back = [v for v in body if v.y < back_y + 0.02]
        stock = (0.0, back_y, sum(v.z for v in back) / len(back))
        mid_y = tip_y * 0.55
        under = [v.z for v in body if abs(v.y - mid_y) < 0.03] or [0.0]
        support = (0.0, mid_y, min(under) + 0.015)
    else:
        # Короткий: левая ладонь под рукоятью слева, приклада нет.
        stock = (0.0, 0.0, 0.0)
        support = (-0.03, -0.01, -0.07)
    for name, at in (("MuzzlePoint", (0.0, tip_y, tip_z)), ("SupportPoint", support), ("StockPoint", stock)):
        empty = bpy.data.objects.new(name, None)
        empty.location = at
        bpy.context.scene.collection.objects.link(empty)

    bpy.ops.export_scene.gltf(
        filepath=out,
        export_format="GLB",
        export_yup=True,
        export_animations=False,
        export_apply=True,
    )
    # Blender вперёд +Y, вверх Z. В игре: y = z Blender, z = -y Blender.
    print(f"{os.path.basename(out)}: дуло (0.0, {tip_z:.3f}, {-tip_y:.3f})")


def main():
    src, out_dir = args()
    os.makedirs(out_dir, exist_ok=True)
    tmp = tempfile.mkdtemp()
    models = {key: ROOT + f"Models/{model}.fbx" for key, (model, _, _) in WEAPONS.items()}
    files = extract(find_package(src), list(models.values()) + [TEXTURE], tmp)
    for key, (model, parts, long) in WEAPONS.items():
        convert(files[models[key]], model, parts, long, files[TEXTURE], os.path.join(out_dir, f"{key}.glb"))
    print(f"Готово: {out_dir}")


if __name__ == "__main__":
    main()
