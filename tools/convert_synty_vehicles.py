"""Собирает машины из набора Synty POLYGON Apocalypse в glb для Bevy.

Запуск (нужен Blender 4.4+ или `pip install bpy`):
    python tools/convert_synty_vehicles.py <набор> <папка для glb> [вид ...]
    blender --background --python tools/convert_synty_vehicles.py -- <набор> <папка> [вид ...]

<набор> — файл `POLYGON - Apocalypse Pack v1.09.unitypackage` или папка, где он
лежит. Распаковывать не нужно: скрипт сам берёт из него модели и текстуру.
<папка> — обычно assets/vehicles. Каждый вид машины ложится в свой файл
`<вид>.glb` (виды перечислены ниже в KINDS, те же, что в
shared/src/vehicle/kinds.rs). Без списка видов собираются все.

Навесная броня из набора (части `*Armour*`) отбрасывается, машины чистые.
В glb узлы:
  Body           кузов (и остальные части модели отдельными узлами),
  SteeringWheel  руль (неподвижный),
  Glass*         стёкла, полупрозрачные,
  Wheel_0..N     колёса: по осям спереди назад, на каждой оси сначала левое,
                 (у мопеда и мотоциклов два: 0 переднее, 1 заднее),
                 потом правое (0 переднее левое, 1 переднее правое, 2 левое
                 второй оси ...), как в shared/src/vehicle. Начало координат
                 каждого колеса в его центре, ось вращения X.
Координаты как у машины в игре: вперёд -Z, влево -X, вверх +Y, метры.
Начало координат машины в центре коробки кузова, которой машина сталкивается.

В конце скрипт печатает размеры каждого вида (кусок кода для
shared/src/vehicle/kinds.rs: коробка кузова, колёса, руль). Поменял модель
или вид: перенеси эти числа, иначе колёса и люди окажутся не на своих местах.

Ассеты Synty в открытый репозиторий не кладём: glb собираются только локально.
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
# Та же текстура, что у машин в наборе по умолчанию (материал
# Vehicle_Standard_01). Чистая без грязи: PolygonApocalypse_Veh_Texture_01.png.
TEXTURE = ROOT + "Textures/Veh/PolygonApocalypse_Veh_Texture_01_Mud.png"
# Стекло как в материале набора PolygonApocalypse_Veh_Glass.
GLASS_COLOR = (0.58, 0.675, 0.83, 0.55)

# Виды машин: имя в игре, модель в наборе, какие части выкинуть (кроме
# брони, она выкидывается всегда), какие части кроме кузова входят в коробку,
# которой машина сталкивается. Выкинутые части в наборе тоже выключены (у
# армейского грузовика кузов с бортами вместо тента и цистерны).
KINDS = {
    "car_medium": ("SM_Veh_Car_Medium_01", [], []),
    "ambulance": ("SM_Veh_Ambulance_01", [], ["Interior_01"]),
    "army_truck": ("SM_Veh_Army_Truck_01", ["Canopy_01", "Tank_01"], ["Trailer_01"]),
    "big_rig": ("SM_Veh_BigRig_01", [], []),
    "buggy": ("SM_Veh_Buggy_01", [], []),
    "camper": ("SM_Veh_Camper_01", [], ["Interior_01"]),
    "golf_cart": ("SM_Veh_GolfCart_01", [], []),
    "hot_rod": ("SM_Veh_HotRod_01", [], []),
    "ice_cream": ("SM_Veh_IceCream_01", [], []),
    "muscle": ("SM_Veh_Muscle_01", [], []),
    "news_van": ("SM_Veh_NewsVan_01", [], ["NewsVan_Top_01"]),
    "prison_bus": ("SM_Veh_Prison_Bus_01", [], []),
    "ute": ("SM_Veh_Ute_01", [], []),
    # Двухколёсные: руль это руль мотоцикла (ручки).
    "moped": ("SM_Veh_Moped_01", [], []),
    "motorbike": ("SM_Veh_Motorbike_01", [], []),
    "motorbike_apoco": ("SM_Veh_Motorbike_Apoco_01", [], []),
}


def args():
    a = sys.argv
    a = a[a.index("--") + 1:] if "--" in a else a[1:]
    if len(a) < 2:
        sys.exit(__doc__)
    kinds = a[2:] or list(KINDS)
    unknown = [k for k in kinds if k not in KINDS]
    if unknown:
        sys.exit(f"Нет таких видов: {unknown}. Есть: {list(KINDS)}")
    return a[0], a[1], kinds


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


def bounds(objs):
    vs = [v.co for o in objs for v in o.data.vertices]
    return (Vector([min(v[i] for v in vs) for i in range(3)]),
            Vector([max(v[i] for v in vs) for i in range(3)]))


def build(kind: str, model_file: str, texture_file: str, out_dir: str) -> str:
    model, drop, box_parts = KINDS[kind]
    bpy.ops.wm.read_factory_settings(use_empty=True)
    bpy.ops.import_scene.fbx(filepath=model_file)

    # Броню и выключенные в наборе части не берём. "Amour" это опечатка
    # в наборе (у кемпера).
    for obj in list(bpy.data.objects):
        n = obj.name
        if obj.type != "MESH" or "Armour" in n or "Amour" in n or any(n.endswith(d) for d in drop):
            bpy.data.objects.remove(obj)
    objs = {o.name: o for o in bpy.data.objects}

    # Всё без родителей, повороты и масштаб FBX (см, Y вверх) в сами вершины.
    # Матрицы считаем сами: matrix_world у детей после импорта не обновлена.
    def to_world(obj):
        m = obj.matrix_basis
        if obj.parent:
            m = to_world(obj.parent) @ obj.matrix_parent_inverse @ m
        return m

    worlds = {name: to_world(obj) for name, obj in objs.items()}
    for name, obj in objs.items():
        obj.parent = None
    for name, obj in objs.items():
        obj.data.transform(worlds[name])
        obj.matrix_basis = Matrix.Identity(4)

    # В FBX машина смотрит в -Y Blender (= +Z glTF). В игре вперёд это -Z,
    # поворачиваем на 180° вокруг вертикали. После этого вперёд +Y Blender,
    # влево -X.
    turn = Matrix.Rotation(math.pi, 4, "Z")
    for obj in objs.values():
        obj.data.transform(turn)

    # Материалы: в FBX текстуры нет, в Unity её ставит материал.
    paint = material("Car", image=bpy.data.images.load(texture_file), roughness=0.75)
    glass = material("Glass", color=GLASS_COLOR, roughness=0.3)
    for name, obj in objs.items():
        obj.data.materials.clear()
        obj.data.materials.append(glass if "Glass" in name else paint)
        for p in obj.data.polygons:
            p.material_index = 0

    body = objs[model]
    wheels = [o for n, o in objs.items() if "Wheel" in n and "Spikes" not in n and "Cover" not in n]
    steering = next(o for n, o in objs.items() if "SteeringW" in n or "Handle" in n)
    box = [body] + [o for n, o in objs.items() if any(n.endswith(p) for p in box_parts)]

    # Колёса по осям: спереди (больший Y) назад, на оси слева (меньший X) направо.
    centers = {w.name: (bounds([w])[0] + bounds([w])[1]) / 2 for w in wheels}
    wheels.sort(key=lambda w: (-round(centers[w.name].y, 1), centers[w.name].x))
    if len(wheels) not in (2, 4, 6):
        sys.exit(f"{kind}: колёс {len(wheels)}, а умеем 2, 4 или 6")
    w_lo = [bounds([w])[0] for w in wheels]
    w_hi = [bounds([w])[1] for w in wheels]
    radius = max((h.z - l.z) / 2 for l, h in zip(w_lo, w_hi))
    width = max(h.x - l.x for l, h in zip(w_lo, w_hi))
    wheel_top = max(h.z for h in w_hi)

    # Коробка: по длине и высоте весь кузов, по ширине только ниже верха
    # колёс (без зеркал).
    lo, hi = bounds(box)
    half_x = max(abs(v.co.x) for o in box for v in o.data.vertices if v.co.z < wheel_top)
    origin = Vector((0.0, (lo.y + hi.y) / 2, (lo.z + hi.z) / 2))
    shift = Matrix.Translation(-origin)
    for obj in objs.values():
        obj.data.transform(shift)
    for i, w in enumerate(wheels):
        c = centers[w.name] - origin
        w.data.transform(Matrix.Translation(-c))
        w.location = c
        w.name = f"Wheel_{i}"
    body.name = "Body"
    steering.name = "SteeringWheel"
    s_lo, s_hi = bounds([steering])
    steering_center = (s_lo + s_hi) / 2

    out = os.path.join(out_dir, f"{kind}.glb")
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
        return f"Vec3::new({v.x:.3f}, {v.z:.3f}, {-v.y:.3f})"

    wheel_list = ", ".join(game(w.location) for w in wheels)
    return (
        f"    // {kind}: {model}\n"
        f"    body: Vec3::new({2 * half_x:.3f}, {hi.z - lo.z:.3f}, {hi.y - lo.y:.3f}),\n"
        f"    wheel_radius: {radius:.3f},\n"
        f"    wheel_width: {width:.3f},\n"
        f"    wheels: &[{wheel_list}],\n"
        f"    steering: {game(steering_center)},\n"
    )


def main():
    src, out_dir, kinds = args()
    os.makedirs(out_dir, exist_ok=True)
    tmp = tempfile.mkdtemp()
    models = {k: ROOT + f"Models/{KINDS[k][0]}.fbx" for k in kinds}
    files = extract(find_package(src), list(models.values()) + [TEXTURE], tmp)
    report = [build(k, files[models[k]], files[TEXTURE], out_dir) for k in kinds]
    print("\nРазмеры для shared/src/vehicle/kinds.rs:")
    print("\n".join(report))
    print(f"Готово: {len(kinds)} машин в {out_dir}")


main()
