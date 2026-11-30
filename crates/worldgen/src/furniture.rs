//! Мебель в доме по правилам комнат (`assets/furniture.ron`).
//!
//! Мебель стоит спиной к стенам комнаты. Перед дверями остаётся проход,
//! высокая мебель не закрывает окна. Комната обходится по списку из файла:
//! каждая вещь (с её вероятностью) ставится в первое подходящее свободное
//! место, места перебираются в порядке по зерну дома. Нет места: вещь
//! пропускается. Всё в целых числах (сетка 0,1 м), поэтому сервер и клиент
//! получают одну и ту же мебель с одними и теми же номерами.

use std::sync::OnceLock;

use serde::Deserialize;

use crate::building::{CELL, Edge, HousePlan, Room, RoomKind, WALL_THICKNESS};
use crate::noise::{Rng, mix};

/// Шаг сетки расстановки, м.
const UNIT: f32 = 0.1;
/// Шагов сетки в клетке дома.
const PER_CELL: i32 = (CELL / UNIT) as i32;
/// Полстены в шагах сетки.
const HALF_WALL: i32 = (WALL_THICKNESS / 2.0 / UNIT) as i32;
/// Проход перед дверью: ширина и глубина, шагов сетки.
const DOOR_CLEAR_WIDTH: i32 = 14;
const DOOR_CLEAR_DEPTH: i32 = 12;
/// Окно по ширине, шагов сетки (с запасом).
const WINDOW_SPAN: i32 = 14;
/// Выше этого мебель закрывала бы окно, м.
const BELOW_WINDOW: f32 = 0.85;
/// Шаг, с которым мебель пробуется вдоль стены, шагов сетки.
const SLIDE_STEP: i32 = 5;
/// Добавка к зерну дома.
const FURNITURE_SALT: u64 = 0x4675_726E;

/// Вид мебели из файла.
#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct FurnitureDef {
    pub key: String,
    pub name: String,
    /// Вдоль стены, от стены, высота, м.
    pub size: (f32, f32, f32),
    pub color: (f32, f32, f32),
    /// Ячеек, если это хранилище.
    #[serde(default)]
    pub cells: u16,
    #[serde(default)]
    pub loot: Option<LootTable>,
}

/// Что лежит в хранилище.
#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct LootTable {
    /// Вероятность, что пусто, %.
    pub empty: u32,
    /// Сколько раз тянуть: от, до.
    pub rolls: (u32, u32),
    /// (ключ предмета, вес, от, до штук).
    pub items: Vec<(String, u32, u32, u32)>,
}

#[derive(Deserialize, Debug)]
struct Rooms {
    living: Vec<(String, u32)>,
    kitchen: Vec<(String, u32)>,
    bedroom: Vec<(String, u32)>,
    bathroom: Vec<(String, u32)>,
    hall: Vec<(String, u32)>,
    // Особые здания (crate::special).
    #[serde(default)]
    grocery: Vec<(String, u32)>,
    #[serde(default)]
    pharmacy: Vec<(String, u32)>,
    #[serde(default)]
    clothing: Vec<(String, u32)>,
    #[serde(default)]
    hardware: Vec<(String, u32)>,
    #[serde(default)]
    backroom: Vec<(String, u32)>,
    #[serde(default)]
    storage: Vec<(String, u32)>,
    #[serde(default)]
    office: Vec<(String, u32)>,
}

#[derive(Deserialize, Debug)]
struct File {
    kinds: Vec<FurnitureDef>,
    rooms: Rooms,
}

/// Все виды мебели и правила комнат.
#[derive(Debug)]
pub struct FurnitureCatalog {
    pub kinds: Vec<FurnitureDef>,
    /// По комнатам: (номер вида, вероятность %).
    rooms: [Vec<(u16, u32)>; 13],
}

const BUILTIN: &str = include_str!("../../../assets/furniture.ron");

impl FurnitureCatalog {
    /// Каталог из встроенного `assets/furniture.ron`.
    pub fn builtin() -> &'static FurnitureCatalog {
        static CATALOG: OnceLock<FurnitureCatalog> = OnceLock::new();
        CATALOG.get_or_init(|| Self::parse(BUILTIN).expect("assets/furniture.ron"))
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        let file: File = ron::from_str(text).map_err(|e| e.to_string())?;
        let find = |key: &str| {
            file.kinds
                .iter()
                .position(|k| k.key == key)
                .map(|i| i as u16)
                .ok_or_else(|| format!("в комнате неизвестная мебель «{key}»"))
        };
        let list = |v: &Vec<(String, u32)>| -> Result<Vec<(u16, u32)>, String> {
            v.iter().map(|(k, p)| Ok((find(k)?, *p))).collect()
        };
        let r = &file.rooms;
        let rooms = [
            list(&r.hall)?,
            list(&r.living)?,
            list(&r.kitchen)?,
            list(&r.bedroom)?,
            list(&r.bathroom)?,
            list(&r.grocery)?,
            list(&r.pharmacy)?,
            list(&r.clothing)?,
            list(&r.hardware)?,
            list(&r.backroom)?,
            list(&r.storage)?,
            list(&r.office)?,
            Vec::new(),
        ];
        Ok(Self {
            kinds: file.kinds,
            rooms,
        })
    }

    fn room_list(&self, kind: RoomKind) -> &[(u16, u32)] {
        &self.rooms[match kind {
            RoomKind::Hall => 0,
            RoomKind::Living => 1,
            RoomKind::Kitchen => 2,
            RoomKind::Bedroom => 3,
            RoomKind::Bathroom => 4,
            RoomKind::Grocery => 5,
            RoomKind::Pharmacy => 6,
            RoomKind::Clothing => 7,
            RoomKind::Hardware => 8,
            RoomKind::Backroom => 9,
            RoomKind::Storage => 10,
            RoomKind::Office => 11,
            RoomKind::Stairs => 12,
        }]
    }

    /// Номер вида по ключу.
    pub fn find(&self, key: &str) -> Option<u16> {
        self.kinds.iter().position(|k| k.key == key).map(|i| i as u16)
    }
}

/// Вещь в доме. Координаты дома: x вдоль фасада, z вглубь, м.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Furniture {
    /// Номер вида в [`FurnitureCatalog::kinds`].
    pub kind: u16,
    /// Центр на полу.
    pub x: f32,
    pub z: f32,
    /// Высота пола под вещью от пола первого этажа, м (у одноэтажных 0).
    pub y: f32,
    /// Размер по x и z дома (уже с учётом поворота) и высота, м.
    pub size_x: f32,
    pub size_z: f32,
    pub height: f32,
    /// Куда смотрит перед (от стены), (x, z) дома.
    pub front: (i32, i32),
}

/// Сторона комнаты: к какой стене мебель спиной.
#[derive(Clone, Copy)]
enum Side {
    /// z = z0 (ближе к фасаду), перед смотрит в +z.
    Front,
    Back,
    Left,
    Right,
}

/// Прямоугольник в шагах сетки дома: [x0, x1) × [z0, z1).
#[derive(Clone, Copy, Debug)]
struct Area {
    x0: i32,
    z0: i32,
    x1: i32,
    z1: i32,
}

impl Area {
    fn overlaps(&self, o: &Area) -> bool {
        self.x0 < o.x1 && o.x0 < self.x1 && self.z0 < o.z1 && o.z0 < self.z1
    }
    fn inside(&self, o: &Area) -> bool {
        self.x0 >= o.x0 && self.x1 <= o.x1 && self.z0 >= o.z0 && self.z1 <= o.z1
    }
}

/// Шаги сетки из метров (округление до ближайшего).
fn units(m: f32) -> i32 {
    (m / UNIT).round() as i32
}

/// Что на ребре стены комнаты в клетке `i` вдоль стороны.
fn side_edge(plan: &HousePlan, room: &Room, side: Side, i: u32) -> Edge {
    let r = room.rect;
    match side {
        Side::Front => plan.edge_z(r.x0 + i, r.z0),
        Side::Back => plan.edge_z(r.x0 + i, r.z1),
        Side::Left => plan.edge_x(r.x0, r.z0 + i),
        Side::Right => plan.edge_x(r.x1, r.z0 + i),
    }
}

/// Мебель дома по его плану.
pub fn furnish(plan: &HousePlan) -> Vec<Furniture> {
    furnish_with(plan, FurnitureCatalog::builtin())
}

pub fn furnish_with(plan: &HousePlan, catalog: &FurnitureCatalog) -> Vec<Furniture> {
    let mut rng = Rng::new(mix(plan.seed ^ FURNITURE_SALT));
    let mut out = Vec::new();
    for room in &plan.rooms {
        let r = room.rect;
        // Внутренность комнаты (от стены до стены) в шагах сетки.
        let inner = Area {
            x0: r.x0 as i32 * PER_CELL + HALF_WALL,
            z0: r.z0 as i32 * PER_CELL + HALF_WALL,
            x1: r.x1 as i32 * PER_CELL - HALF_WALL,
            z1: r.z1 as i32 * PER_CELL - HALF_WALL,
        };
        let mut taken: Vec<Area> = Vec::new();
        let mut windows: Vec<Area> = Vec::new();
        for side in [Side::Front, Side::Back, Side::Left, Side::Right] {
            let n = match side {
                Side::Front | Side::Back => r.width(),
                Side::Left | Side::Right => r.depth(),
            };
            for i in 0..n {
                let edge = side_edge(plan, room, side, i);
                // Середина ребра вдоль стороны, шагов сетки.
                let mid = match side {
                    Side::Front | Side::Back => (r.x0 + i) as i32 * PER_CELL + PER_CELL / 2,
                    Side::Left | Side::Right => (r.z0 + i) as i32 * PER_CELL + PER_CELL / 2,
                };
                let (span, depth) = match edge {
                    Edge::Door | Edge::FrontDoor => (DOOR_CLEAR_WIDTH, DOOR_CLEAR_DEPTH),
                    Edge::Gate => (PER_CELL + 4, 2 * DOOR_CLEAR_DEPTH),
                    Edge::Window => (WINDOW_SPAN, 0),
                    _ => continue,
                };
                let (a, _) = strip(&inner, side, mid - span / 2, mid + span / 2, depth.max(1));
                if edge == Edge::Window {
                    windows.push(a);
                } else {
                    taken.push(a);
                }
            }
        }

        for &(kind, chance) in catalog.room_list(room.kind) {
            if !rng.chance(chance) {
                continue;
            }
            let def = &catalog.kinds[kind as usize];
            let (along, out_of, height) = (units(def.size.0), units(def.size.1), def.size.2);
            // Все места вдоль всех сторон, начало перебора по зерну.
            let mut spots = Vec::new();
            for side in [Side::Front, Side::Back, Side::Left, Side::Right] {
                let (lo, hi) = match side {
                    Side::Front | Side::Back => (inner.x0, inner.x1),
                    Side::Left | Side::Right => (inner.z0, inner.z1),
                };
                let mut s = lo;
                while s + along <= hi {
                    spots.push(strip(&inner, side, s, s + along, out_of));
                    s += SLIDE_STEP;
                }
                // И вплотную к дальнему углу.
                if hi - along > lo {
                    spots.push(strip(&inner, side, hi - along, hi, out_of));
                }
            }
            if spots.is_empty() {
                continue;
            }
            let start = rng.range(0, spots.len() as u32 - 1) as usize;
            let tall = height > BELOW_WINDOW;
            let found = (0..spots.len())
                .map(|k| spots[(start + k) % spots.len()])
                .find(|(a, _)| {
                    a.inside(&inner)
                        && !taken.iter().any(|t| t.overlaps(a))
                        && !(tall && windows.iter().any(|w| w.overlaps(a)))
                });
            let Some((a, front)) = found else { continue };
            taken.push(a);
            out.push(Furniture {
                kind,
                x: (a.x0 + a.x1) as f32 * UNIT / 2.0,
                z: (a.z0 + a.z1) as f32 * UNIT / 2.0,
                y: 0.0,
                size_x: (a.x1 - a.x0) as f32 * UNIT,
                size_z: (a.z1 - a.z0) as f32 * UNIT,
                height,
                front,
            });
        }
    }
    out
}

/// Полоса у стены `side` от `from` до `to` вдоль стены и `depth` от стены,
/// и куда смотрит её перед.
fn strip(inner: &Area, side: Side, from: i32, to: i32, depth: i32) -> (Area, (i32, i32)) {
    match side {
        Side::Front => (
            Area {
                x0: from,
                x1: to,
                z0: inner.z0,
                z1: inner.z0 + depth,
            },
            (0, 1),
        ),
        Side::Back => (
            Area {
                x0: from,
                x1: to,
                z0: inner.z1 - depth,
                z1: inner.z1,
            },
            (0, -1),
        ),
        Side::Left => (
            Area {
                x0: inner.x0,
                x1: inner.x0 + depth,
                z0: from,
                z1: to,
            },
            (1, 0),
        ),
        Side::Right => (
            Area {
                x0: inner.x1 - depth,
                x1: inner.x1,
                z0: from,
                z1: to,
            },
            (-1, 0),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::building::generate_house;

    #[test]
    fn catalog_parses() {
        let c = FurnitureCatalog::builtin();
        assert!(c.kinds.iter().any(|k| k.cells > 0));
        for k in &c.kinds {
            assert_eq!(
                k.cells > 0,
                k.loot.is_some(),
                "{}: ячейки и лут вместе",
                k.key
            );
        }
    }

    /// Мебель в своих комнатах, не пересекается, не стоит в проходе у дверей
    /// и одинакова при каждом вызове.
    #[test]
    fn furniture_fits() {
        let c = FurnitureCatalog::builtin();
        let mut total = 0;
        for seed in 0..500 {
            let plan = generate_house(seed);
            let f = furnish(&plan);
            assert_eq!(f, furnish(&plan));
            total += f.len();
            for (i, a) in f.iter().enumerate() {
                // В одной комнате целиком.
                let cell = |x: f32, z: f32| {
                    plan.room_at((x / CELL).floor() as i64, (z / CELL).floor() as i64)
                };
                let (hx, hz) = (a.size_x / 2.0 - 0.01, a.size_z / 2.0 - 0.01);
                let room = cell(a.x, a.z);
                assert!(room.is_some());
                for (dx, dz) in [(-hx, -hz), (hx, -hz), (hx, hz), (-hx, hz)] {
                    assert_eq!(
                        cell(a.x + dx, a.z + dz),
                        room,
                        "дом {seed}: {} вылезла из комнаты",
                        c.kinds[a.kind as usize].key
                    );
                }
                for b in &f[i + 1..] {
                    let apart = (a.x - b.x).abs() * 2.0 >= a.size_x + b.size_x - 1e-3
                        || (a.z - b.z).abs() * 2.0 >= a.size_z + b.size_z - 1e-3;
                    assert!(apart, "дом {seed}: мебель пересекается");
                }
            }
        }
        assert!(total > 500 * 5, "мало мебели: {total}");
    }
}
