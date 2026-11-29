"""Убирает из клипов прыжков подъём тела вверх, прямо в готовом player.glb.

Высоту прыжка теперь даёт физика (персонаж по-настоящему отрывается от
земли, см. crates/shared/src/movement.rs). Если оставить подъём и в анимации,
тело поднимется дважды. Поэтому в клипах из JUMPS бёдра не поднимаются выше,
чем стоят в первом кадре клипа. Приседание перед толчком и после приземления
остаётся как было.

Запуск:
    python tools/jumps_in_place.py assets/characters/player.glb

Повторный запуск ничего не портит. tools/convert_mixamo.py вызывает этот
скрипт сам после сборки.
"""
import json
import struct
import sys

JUMPS = {"jumping", "running_jump"}
HIPS = "mixamorig:Hips"
IDLE = "breathing_idle"


def read_glb(path):
    data = open(path, "rb").read()
    magic, _version, _length = struct.unpack_from("<4sII", data, 0)
    if magic != b"glTF":
        raise ValueError(f"{path}: это не GLB")
    json_len, json_type = struct.unpack_from("<I4s", data, 12)
    if json_type != b"JSON":
        raise ValueError(f"{path}: нет JSON-части")
    gltf = json.loads(data[20:20 + json_len])
    bin_start = 20 + json_len
    bin_len, bin_type = struct.unpack_from("<I4s", data, bin_start)
    if bin_type != b"BIN\0":
        raise ValueError(f"{path}: нет BIN-части")
    binary = bytearray(data[bin_start + 8:bin_start + 8 + bin_len])
    return data, gltf, binary, bin_start + 8


def accessor_floats(gltf, binary, index):
    """Смещение в BIN и список значений VEC3 у accessor'а."""
    acc = gltf["accessors"][index]
    if acc["type"] != "VEC3" or acc["componentType"] != 5126:
        raise ValueError("ожидались VEC3 float")
    view = gltf["bufferViews"][acc["bufferView"]]
    stride = view.get("byteStride", 12)
    offset = view.get("byteOffset", 0) + acc.get("byteOffset", 0)
    values = [list(struct.unpack_from("<3f", binary, offset + k * stride)) for k in range(acc["count"])]
    return offset, stride, values


def hips_translation(gltf, anim):
    for ch in anim["channels"]:
        target = ch["target"]
        if target["path"] == "translation" and gltf["nodes"][target["node"]].get("name") == HIPS:
            return anim["samplers"][ch["sampler"]]["output"]
    return None


def main(path):
    data, gltf, binary, bin_offset = read_glb(path)
    anims = {a.get("name"): a for a in gltf.get("animations", [])}

    # Ось «вверх» в пространстве бёдер: у стоящего персонажа это ось с самым
    # большим значением (высота бёдер над ногами), знак значения = куда вверх.
    idle = hips_translation(gltf, anims[IDLE])
    _, _, idle_values = accessor_floats(gltf, binary, idle)
    first = idle_values[0]
    axis = max(range(3), key=lambda i: abs(first[i]))
    up = 1.0 if first[axis] > 0 else -1.0

    changed = 0
    for name in sorted(JUMPS):
        anim = anims.get(name)
        if anim is None:
            print("нет клипа", name)
            continue
        index = hips_translation(gltf, anim)
        offset, stride, values = accessor_floats(gltf, binary, index)
        standing = values[0][axis] * up
        for k, v in enumerate(values):
            if v[axis] * up > standing:
                v[axis] = standing * up
                struct.pack_into("<3f", binary, offset + k * stride, *v)
                changed += 1
        print(f"{name}: бёдра не выше {standing:.1f} (ось {'xyz'[axis]})")

    out = bytearray(data)
    out[bin_offset:bin_offset + len(binary)] = binary
    open(path, "wb").write(out)
    print(f"{path}: изменено ключей: {changed}")


if __name__ == "__main__":
    main(sys.argv[1])
