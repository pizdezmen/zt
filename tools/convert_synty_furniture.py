"""Собирает мебель для домов из набора Synty POLYGON Apocalypse в furniture.glb.

Запуск (нужен Blender 4.4+ или `pip install bpy`):
    python tools/convert_synty_furniture.py <набор> assets/furniture/furniture.glb
    blender --background --python tools/convert_synty_furniture.py -- <набор> <выход.glb>

<набор> — файл `POLYGON - Apocalypse Pack v1.09.unitypackage` или папка, где он
лежит. Распаковывать не нужно.

В glb по сцене на вид мебели, имя сцены = поле `model` вида в
assets/furniture.ron. В сцене одна сетка, вписанная в единичный куб:
x от -0.5 до 0.5 (вдоль стены), y от 0 до 1 (высота), z от -0.5 до 0.5, перед
смотрит в +Z. Игра растягивает её по размеру вида (size в furniture.ron), так
модель ровно совпадает с коробкой, о которую толкаются. Что стоит сверху
(телевизор на тумбе), может выходить за куб вверх.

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
TEXTURE = ROOT + "Textures/PolygonApocalypse_Texture_01_A.png"


def model(name):
    return ROOT + f"Models/SM_Prop_{name}.fbx"


# Высота сетки кровати SM_Prop_Bedframe_01, м: на неё кладём матрас.
MATTRESS_AT = 0.35

# Вид мебели -> части. Часть: модель набора и что с ней сделать:
#   fit    по этой части вписывать в куб (по умолчанию да);
#   drop   какие объекты модели выбросить (по концу имени);
#   close  какие двери закрыть (в наборе они открыты);
#   turn   поворот вокруг вертикали, градусы;
#   scale  масштаб части;
#   on     поставить сверху на предыдущую часть;
#   at     поставить по центру предыдущей части на такую высоту, м.
FURNITURE = {
    "sofa": [dict(m="Couch_01")],
    "table": [dict(m="Table_01")],
    "bookshelf": [dict(m="WorkShelf_01")],
    "tv_stand": [
        dict(m="CoffeeTable_02"),
        dict(m="Television_Flat_01", fit=False, on=True, scale=0.7),
    ],
    "fridge": [dict(m="Kitchen_Fridge_01", drop=["Tray_01"], close=["Door_01", "Door_02"])],
    "stove": [dict(m="Oven_Broken_01")],
    "kitchen_cabinet": [dict(m="Sink_01")],
    "bed": [dict(m="Bedframe_01"), dict(m="BedMatress_01", fit=False, at=MATTRESS_AT)],
    "wardrobe": [dict(m="Cupboard_Broken_01")],
    "nightstand": [dict(m="KitchenCabinet_01", close=["Door_01", "Door_02"])],
    "dresser": [dict(m="Dresser_03")],
    "toilet": [dict(m="Toilet_01")],
    "bathtub": [dict(m="Bathtub_01", turn=90)],
    "bath_cabinet": [dict(m="BathroomSink_02")],
    "shoe_cabinet": [dict(m="KitchenCabinet_01", close=["Door_01", "Door_02"])],
    # Магазины и склады (crates/worldgen/src/special.rs). Ящики с товаром и
    # шкаф для бумаг пока коробками.
    "grocery_shelf": [dict(m="ShopShelf_02")],
    "pharmacy_shelf": [dict(m="Medical_Shelf_01")],
    "clothes_rack": [dict(m="ShopShelf_Wall_01")],
    "hardware_shelf": [dict(m="Shop_Shelf_01")],
    "pallet_rack": [dict(m="WorkShelf_01")],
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


def extract(package: str, wanted: set[str], dest: str) -> dict[str, str]:
    """Достаёт файлы из .unitypackage (tar.gz: папка-guid с `pathname` и `asset`)."""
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
    missing = wanted - set(out)
    if missing:
        sys.exit(f"В наборе нет {sorted(missing)}")
    return out


def to_world(obj):
    m = obj.matrix_basis
    if obj.parent:
        m = to_world(obj.parent) @ obj.matrix_parent_inverse @ m
    return m


def bounds(objs):
    vs = [v.co for o in objs for v in o.data.vertices]
    return (Vector([min(v[i] for v in vs) for i in range(3)]),
            Vector([max(v[i] for v in vs) for i in range(3)]))


def close_door(door, body):
    """Дверь в наборе открыта: поворачиваем её вокруг петли в плоскость перёда.

    Петля = точка двери ближе всего к корпусу (по Y, перед корпуса в -Y).
    Дверь плоская: её длинная ось по горизонтали находится по разбросу точек.
    """
    vs = [v.co for v in door.data.vertices]
    hinge = max(vs, key=lambda v: v.y)
    mx = sum(v.x for v in vs) / len(vs)
    my = sum(v.y for v in vs) / len(vs)
    sxx = sum((v.x - mx) ** 2 for v in vs)
    syy = sum((v.y - my) ** 2 for v in vs)
    sxy = sum((v.x - mx) * (v.y - my) for v in vs)
    angle = 0.5 * math.atan2(2 * sxy, sxx - syy)
    d = Vector((math.cos(angle), math.sin(angle)))
    if (Vector((mx, my)) - hinge.xy).dot(d) < 0:
        d = -d
    lo, hi = bounds([body])
    center_x = (lo.x + hi.x) / 2
    want = Vector((1.0 if center_x > hinge.x else -1.0, 0.0))
    turn = math.atan2(want.y, want.x) - math.atan2(d.y, d.x)
    pivot = Vector((hinge.x, hinge.y, 0.0))
    door.data.transform(
        Matrix.Translation(pivot) @ Matrix.Rotation(turn, 4, "Z") @ Matrix.Translation(-pivot)
    )
    # Вплотную к перёду корпуса.
    front = min(v.co.y for v in body.data.vertices)
    back = max(v.co.y for v in door.data.vertices)
    door.data.transform(Matrix.Translation((0.0, front - back, 0.0)))


def load_part(part, files):
    """Импортирует модель, всё в вершины без родителей; возвращает объекты."""
    before = set(bpy.data.objects)
    bpy.ops.import_scene.fbx(filepath=files[model(part["m"])])
    objs = [o for o in bpy.data.objects if o not in before]
    worlds = {o: to_world(o) for o in objs}
    for o in objs:
        if o.type == "MESH":
            o.data.transform(worlds[o])
    for o in objs:
        o.parent = None
        o.matrix_basis = Matrix.Identity(4)
    for o in [o for o in objs if o.type != "MESH"]:
        bpy.data.objects.remove(o)
        objs.remove(o)
    # Одна модель в двух видах: при втором импорте Blender дописывает .001.
    base = {o: o.name.split(".")[0] for o in objs}
    for end in part.get("drop", []):
        for o in [o for o in objs if base[o].endswith(end)]:
            bpy.data.objects.remove(o)
            objs.remove(o)
    body = next(o for o in objs if base[o] == "SM_Prop_" + part["m"])
    for end in part.get("close", []):
        close_door(next(o for o in objs if base[o].endswith(end)), body)
    m = Matrix.Rotation(math.radians(part.get("turn", 0)), 4, "Z") @ Matrix.Scale(part.get("scale", 1.0), 4)
    for o in objs:
        o.data.transform(m)
    return objs


def build(key, parts, files, mat):
    scene = bpy.data.scenes.new(key)
    fit, everything = [], []
    for part in parts:
        objs = load_part(part, files)
        lo, hi = bounds(objs)
        if (part.get("on") or "at" in part) and everything:
            plo, phi = bounds(everything)
            z = phi.z if part.get("on") else part["at"]
            shift = Vector(((plo.x + phi.x) / 2 - (lo.x + hi.x) / 2,
                            (plo.y + phi.y) / 2 - (lo.y + hi.y) / 2,
                            z - lo.z))
            for o in objs:
                o.data.transform(Matrix.Translation(shift))
        everything += objs
        if part.get("fit", True):
            fit += objs
    for o in everything:
        o.data.materials.clear()
        o.data.materials.append(mat)
        for c in o.users_collection:
            c.objects.unlink(o)
        scene.collection.objects.link(o)
    lo, hi = bounds(fit)
    # Одна сетка на вид.
    if len(everything) > 1:
        with bpy.context.temp_override(
            scene=scene,
            active_object=everything[0],
            selected_editable_objects=everything,
        ):
            bpy.ops.object.join()
    obj = everything[0]
    obj.name = key
    obj.data.name = key
    # В единичный куб по частям fit. Здесь перед в -Y, вверх Z; в glTF
    # (export_yup) x тот же, y = z, z = -y, перед там в +Z.
    size = hi - lo
    obj.data.transform(
        Matrix.Diagonal((1 / size.x, 1 / size.y, 1 / size.z, 1.0))
        @ Matrix.Translation((-(lo.x + hi.x) / 2, -(lo.y + hi.y) / 2, -lo.z))
    )
    print(f"  {key:16} {size.x:.2f} x {size.y:.2f} x {size.z:.2f} м в наборе")


def main():
    src, out = args()
    bpy.ops.wm.read_factory_settings(use_empty=True)
    tmp = tempfile.mkdtemp()
    wanted = {model(p["m"]) for parts in FURNITURE.values() for p in parts} | {TEXTURE}
    files = extract(find_package(src), wanted, tmp)

    mat = bpy.data.materials.new("Furniture")
    mat.use_nodes = True
    bsdf = mat.node_tree.nodes["Principled BSDF"]
    bsdf.inputs["Roughness"].default_value = 0.85
    tex = mat.node_tree.nodes.new("ShaderNodeTexImage")
    tex.image = bpy.data.images.load(files[TEXTURE])
    mat.node_tree.links.new(tex.outputs["Color"], bsdf.inputs["Base Color"])

    empty = bpy.context.scene
    print("Мебель:")
    for key, parts in FURNITURE.items():
        build(key, parts, files, mat)
    bpy.data.scenes.remove(empty)

    os.makedirs(os.path.dirname(os.path.abspath(out)), exist_ok=True)
    bpy.ops.export_scene.gltf(
        filepath=out,
        export_format="GLB",
        export_yup=True,
        export_animations=False,
        export_apply=True,
        use_active_scene=False,
    )
    print(f"Готово: {out}")


if __name__ == "__main__":
    main()
