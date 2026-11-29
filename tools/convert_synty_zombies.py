"""Собирает зомби из набора Synty POLYGON City Zombies в один zombies.glb для Bevy.

Запуск (нужен Blender 4.4+ или `pip install bpy`):
    python tools/convert_synty_zombies.py <папка PolygonZombies> <выход.glb>
    blender --background --python tools/convert_synty_zombies.py -- <папка PolygonZombies> <выход.glb>

<папка PolygonZombies> — распакованная из .unitypackage папка, где лежат
Models/Zombies.fbx и Textures/PolygonZombie_Texture_01_A.png.
В Zombies.fbx около 50 зомби на одном скелете. В glb идут все, каждый отдельным
мешем со своим именем (Zombie_Police_Male_01 и т.д.), игра показывает нужного.
Ассеты Synty в открытый репозиторий не кладём: glb собирается только локально.
"""
import os
import sys

import bpy

TEXTURE = "Textures/PolygonZombie_Texture_01_A.png"


def args():
    a = sys.argv
    a = a[a.index("--") + 1:] if "--" in a else a[1:]
    if len(a) != 2:
        sys.exit(__doc__)
    return a


def main():
    src, out = args()
    bpy.ops.wm.read_factory_settings(use_empty=True)
    bpy.ops.import_scene.fbx(filepath=os.path.join(src, "Models", "Zombies.fbx"))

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
    bpy.context.view_layer.objects.active = next(
        o for o in bpy.data.objects if o.type == "ARMATURE"
    )
    bpy.ops.object.transform_apply(location=False, rotation=True, scale=True)

    os.makedirs(os.path.dirname(os.path.abspath(out)), exist_ok=True)
    bpy.ops.export_scene.gltf(
        filepath=out,
        export_format="GLB",
        export_animations=False,
        export_skins=True,
        export_yup=True,
    )
    print("Готово:", out)


main()
