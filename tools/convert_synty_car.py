"""Собирает машину из набора Synty POLYGON Apocalypse в car.glb для Bevy.

Запуск (нужен Blender 4.4+ или `pip install bpy`):
    python tools/convert_synty_car.py <набор> <выход.glb>
    blender --background --python tools/convert_synty_car.py -- <набор> <выход.glb>

<набор> — файл `POLYGON - Apocalypse Pack v1.09.unitypackage` или папка, где он
лежит. Распаковывать не нужно: скрипт сам берёт из него модель и текстуру.

Берётся одна легковая машина SM_Veh_Car_Medium_01, без брони
(в наборе к нему есть навесная броня, она отбрасывается). В glb узлы:
  Body           кузов,
  SteeringWheel  руль (неподвижный),
  Glass          стёкла, полупрозрачные,
  Wheel_0..3     колёса: 0 переднее левое, 1 переднее правое, 2 заднее левое,
                 3 заднее правое (как в shared/src/vehicle.rs). Начало
                 координат каждого колеса в его центре, ось вращения X.
Координаты как у машины в игре: вперёд -Z, влево -X, вверх +Y, метры.
Начало координат машины в центре коробки кузова, которой машина сталкивается
(середина между осями по длине). В конце скрипт печатает размеры, их же надо
держать в shared/src/vehicle.rs (BODY_SIZE, TRACK, WHEELBASE и т.д.).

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
MODEL = ROOT + "Models/SM_Veh_Car_Medium_01.fbx"
# Та же текстура, что у этой машины в наборе по умолчанию (материал
# Vehicle_Standard_01). Чистая без грязи: PolygonApocalypse_Veh_Texture_01.png.
TEXTURE = ROOT + "Textures/Veh/PolygonApocalypse_Veh_Texture_01_Mud.png"
# Стекло как в материале набора PolygonApocalypse_Veh_Glass.
GLASS_COLOR = (0.58, 0.675, 0.83, 0.55)

PREFIX = "SM_Veh_Car_Medium_"
WHEELS = {"Wheel_fl": 0, "Wheel_fr": 1, "Wheel_rl": 2, "Wheel_rr": 3}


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
    """Достаёт файлы из .unitypackage по их пути в Unity.

    .unitypackage это tar.gz: на каждый файл папка с именем-guid, в ней
    `pathname` (путь в проекте Unity) и `asset` (сам файл).
    """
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


def material(name, color=(1, 1, 1, 1), image=None, roughness=0.8):
    mat = bpy.data.materials.new(name)
    mat.use_nodes = True
    bsdf = mat.node_tree.nodes["Principled BSDF"]
    bsdf.inputs["Base Color"].default_value = color
    bsdf.inputs["Roughness"].default_value = roughness
    if image:
        tex = mat.node_tree.nodes.new("ShaderNodeTexImage")
        tex.image = image
        mat.node_tree.links.new(tex.outputs["Color"], bsdf.inputs["Base Color"])
    if color[3] < 1:
        bsdf.inputs["Alpha"].default_value = color[3]
        if hasattr(mat, "surface_render_method"):
            mat.surface_render_method = "BLENDED"
        else:
            mat.blend_method = "BLEND"
    return mat


def bounds(obj):
    vs = [v.co for v in obj.data.vertices]
    return (Vector([min(v[i] for v in vs) for i in range(3)]),
            Vector([max(v[i] for v in vs) for i in range(3)]))


def main():
    src, out = args()
    bpy.ops.wm.read_factory_settings(use_empty=True)
    tmp = tempfile.mkdtemp()
    files = extract(find_package(src), [MODEL, TEXTURE], tmp)
    bpy.ops.import_scene.fbx(filepath=files[MODEL])

    # Броню не берём.
    for obj in list(bpy.data.objects):
        if "Armour" in obj.name:
            bpy.data.objects.remove(obj)
    objs = {o.name.removeprefix(PREFIX): o for o in bpy.data.objects}

    # Всё без родителей, повороты и масштаб FBX (см, Y вверх) в сами вершины.
    # Матрицы считаем сами: matrix_world у детей после импорта не обновлена.
    def to_world(obj):
        m = obj.matrix_basis
        if obj.parent:
            m = to_world(obj.parent) @ obj.matrix_parent_inverse @ m
        return m

    worlds = {name: to_world(obj) for name, obj in objs.items()}
    for name, obj in objs.items():
        obj.data.transform(worlds[name])
        obj.parent = None
        obj.matrix_basis = Matrix.Identity(4)

    # В FBX машина смотрит в -Y Blender (= +Z glTF). В игре вперёд это -Z,
    # поворачиваем на 180° вокруг вертикали.
    turn = Matrix.Rotation(math.pi, 4, "Z")
    for obj in objs.values():
        obj.data.transform(turn)

    # Материалы: в FBX текстуры нет, в Unity её ставит материал.
    paint = material("Car", image=bpy.data.images.load(files[TEXTURE]), roughness=0.75)
    glass = material("Glass", color=GLASS_COLOR, roughness=0.3)
    for name, obj in objs.items():
        obj.data.materials.clear()
        obj.data.materials.append(glass if name.startswith("Glass") else paint)

    body = objs["01"]
    wheels = {WHEELS[n]: objs[n] for n in WHEELS}
    lo, hi = bounds(body)
    w_lo = [bounds(w)[0] for w in wheels.values()]
    w_hi = [bounds(w)[1] for w in wheels.values()]
    centers = {i: (bounds(w)[0] + bounds(w)[1]) / 2 for i, w in wheels.items()}
    radius = max((h.z - l.z) / 2 for l, h in zip(w_lo, w_hi))
    width = max(h.x - l.x for l, h in zip(w_lo, w_hi))
    wheel_top = max(h.z for h in w_hi)
    # Ширина коробки по кузову ниже верха колёс, без зеркал.
    half_x = max(abs(v.co.x) for v in body.data.vertices if v.co.z < wheel_top)

    # Начало координат: середина между осями, середина кузова по высоте.
    origin = Vector((0.0, (centers[0].y + centers[2].y) / 2, (lo.z + hi.z) / 2))
    shift = Matrix.Translation(-origin)
    for obj in objs.values():
        obj.data.transform(shift)
    for i, w in wheels.items():
        c = centers[i] - origin
        w.data.transform(Matrix.Translation(-c))
        w.location = c

    body.name = "Body"
    objs["Glass_01"].name = "Glass"
    # Руль неподвижен (отдельный узел, но игра его не двигает).
    steering = objs["SteeringW"]
    steering.name = "SteeringWheel"
    s_lo, s_hi = bounds(steering)
    steering_center = (s_lo + s_hi) / 2
    for i, w in wheels.items():
        w.name = f"Wheel_{i}"

    bpy.ops.export_scene.gltf(
        filepath=out,
        export_format="GLB",
        export_yup=True,
        export_animations=False,
        export_apply=True,
    )

    # Здесь (Blender) вперёд +Y, влево -X, вверх Z. В игре вверх Y:
    # x тот же, y = z Blender, z = -y Blender.
    def game(v):
        return f"({v.x:.3f}, {v.z:.3f}, {-v.y:.3f})"

    length = hi.y - lo.y
    print("\nРазмеры для shared/src/vehicle.rs:")
    print(f"  BODY_SIZE   = ({2 * half_x:.3f}, {hi.z - lo.z:.3f}, {length:.3f})")
    print(f"  середина кузова по длине от середины осей: {(lo.y + hi.y) / 2 - origin.y:+.3f}")
    print(f"  WHEEL_RADIUS = {radius:.3f}, WHEEL_WIDTH = {width:.3f}")
    print(f"  TRACK = {centers[1].x - centers[0].x:.3f}, WHEELBASE = {centers[0].y - centers[2].y:.3f}")
    print(f"  центр колеса по высоте от центра кузова: {centers[0].z - origin.z:.3f}")
    print(f"  руль (центр): {game(steering_center)}")
    print(f"Готово: {out}")


main()
