# ZT

Кооп-выживание против зомби на Rust + Bevy 0.20. Вид из-за спины, low-poly, только PvE.

Сейчас в проекте: персонаж с анимациями Mixamo, управление и камера из-за спины (F5 — вид сверху) на тестовой площадке.

## Структура

- `crates/shared` — логика, которую потом будет считать сервер: ввод игрока (`PlayerInput`), движение, позы, действия (`MotionState`). Без графики.
- `crates/client` — окно, камера, анимации, подсказки. Бинарник `game`.
- `tools/convert_mixamo.py` — собирает FBX с Mixamo в `assets/characters/player.glb`.

## Запуск

1. Проще всего: `powershell -ExecutionPolicy Bypass -File tools\setup.ps1` — поставит MSVC Build Tools и Rust, если их нет, прогонит тесты, соберёт и запустит игру с проверкой лога. Вручную: Rust через [rustup](https://rustup.rs), версию из `rust-toolchain.toml` он подтянет сам.
2. Положи `player.glb` в `assets/characters/` (в репозитории его нет, см. ниже).
3. `cargo run --release` (или `cargo run`, первая сборка долгая).

## Модель и анимации

Файлы Mixamo в открытый репозиторий не кладём. FBX лежат локально в папке `mixamo/` (она в .gitignore). Собрать из них `player.glb`:

```
pip install bpy        # модуль Blender для Python 3.13
python tools/convert_mixamo.py mixamo assets/characters/player.glb
```

или через установленный Blender:

```
blender --background --python tools/convert_mixamo.py -- mixamo assets/characters/player.glb
```

Модель берётся из `Breathing Idle.fbx` (в нём есть меш), анимации из всех FBX в папке.
Имя анимации = имя файла: `Crouched Walking.fbx` → `crouched_walking`.

## Управление

| Клавиша | Что делает |
|---|---|
| WASD | идти (относительно камеры) |
| Мышь | поворот камеры, персонаж смотрит туда же |
| F5 | вид из-за спины / сверху |
| Esc | отпустить мышь (клик — захватить снова) |
| Shift | спринт |
| Alt | шагом |
| C / Ctrl | присесть; на спринте — подкат |
| Z | лечь / ползти |
| Пробел | прыжок (на бегу — прыжок с разбега) |
| V | кувырок |
| ЛКМ / F, G, T | удар рукой, ногой, бросок |
| 1–4 | помахать, палец вверх, показать, попить |
| Колесо | зум |

Скорости и длительности действий — в `crates/shared/src/movement.rs`, выбор клипов — в `crates/client/src/animation.rs`.

Шрифт DejaVu Sans (`assets/fonts`), лицензия в `assets/fonts/LICENSE_DEJAVU`.
