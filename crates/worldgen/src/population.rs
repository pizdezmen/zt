//! Постоянные зомби мира: где и сколько их стоит, когда мир только создан.
//!
//! Расстановка считается по зерну мира и плану ([`WorldPlan`]) одинаково при
//! каждой загрузке, поэтому на диск её писать не нужно. У каждого зомби
//! постоянный номер ([`Resident::id`]): по нему сервер помнит, кого уже убили
//! (`server::changes`, `Thing::Zombie`). Номер = порядок в расстановке, так
//! что числа ниже менять можно только вместе с [`POPULATION_VERSION`]: иначе в
//! старых мирах номера убитых укажут на других зомби.
//!
//! Где стоят:
//! - в домах: в комнатах, по [`IN_HOUSE`] на дом;
//! - вокруг домов (дворы и улицы поселений): по [`AROUND_HOUSE`] на дом,
//!   не дальше [`AROUND_HOUSE_REACH`] от стен; поэтому в городах гуще всего;
//! - вне поселений: редкими группами (ордами) по [`HORDE_SIZE`], в среднем
//!   [`WILD_PER_KM2`] зомби на квадратный километр.
//!
//! Нигде не ставятся: в воде, за краем мира, ближе [`SPAWN_CLEAR`] к месту
//! появления игроков.
//!
//! Сколько выходит (зерно 42): мир 4096 м около 13 тыс., 8192 м около 66 тыс.
//! (см. тест `counts_for_report`).

use std::collections::{HashMap, HashSet};

use crate::building::{CELL, generate_house};
use crate::noise::Rng;
use crate::plan::{PlanHouse, WorldPlan};
use crate::terrain::{GRID_STEP, TerrainData};

/// Версия расстановки. Поменялись числа или порядок: поднять (и
/// [`crate::GENERATOR_VERSION`] тоже).
pub const POPULATION_VERSION: u32 = 1;

/// Сколько зомби в одном доме (от и до).
pub const IN_HOUSE: (u32, u32) = (0, 3);
/// Сколько зомби вокруг одного дома, во дворе и на улице (от и до).
pub const AROUND_HOUSE: (u32, u32) = (15, 35);
/// Как далеко от стен дома стоят зомби вокруг него, м (от и до).
pub const AROUND_HOUSE_REACH: (f32, f32) = (1.5, 25.0);
/// Зомби на квадратный километр вне поселений.
pub const WILD_PER_KM2: f32 = 600.0;
/// Сколько зомби в одной орде вне поселений (от и до).
pub const HORDE_SIZE: (u32, u32) = (3, 15);
/// Радиус круга, в котором стоит орда, м.
pub const HORDE_RADIUS: f32 = 12.0;
/// Орды вне поселений не ближе этого к дому, м (там уже стоят свои).
pub const WILD_FROM_HOUSES: f32 = 60.0;
/// Вокруг места появления игроков пусто, м.
pub const SPAWN_CLEAR: f32 = 40.0;
/// Не ближе этого к краю мира, м.
pub const EDGE_MARGIN: f32 = 16.0;
/// Сколько видов зомби (моделей в `zombies.glb`): номер модели берётся по
/// модулю у клиента, здесь просто случайный байт.
const VARIANTS: u32 = 256;

/// Где стоит зомби.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Spot {
    House,
    AroundHouse,
    Wild,
}

/// Один зомби мира, как он стоит, пока его не трогали.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Resident {
    /// Постоянный номер, от 0 по порядку.
    pub id: u32,
    /// Ноги, м.
    pub x: f32,
    pub y: f32,
    pub z: f32,
    /// Поворот модели, рад.
    pub yaw: f32,
    pub variant: u8,
    pub spot: Spot,
}

/// Расставить всех зомби мира.
pub fn populate(seed: u64, terrain: &TerrainData, plan: &WorldPlan) -> Vec<Resident> {
    let water = Water::new(terrain, plan);
    let houses = HouseGrid::new(&plan.houses);
    let spawn = plan.spawn;
    let half = terrain.half_size() - EDGE_MARGIN;
    let mut out = Vec::new();
    let mut rng = Rng::new(seed ^ 0x2E5D_E475 ^ (POPULATION_VERSION as u64) << 40);

    let ok = |x: f32, z: f32| {
        x.abs() <= half
            && z.abs() <= half
            && dist2((x, z), spawn) > SPAWN_CLEAR * SPAWN_CLEAR
            && !water.at(x, z)
    };
    let push = |out: &mut Vec<Resident>, rng: &mut Rng, x: f32, y: f32, z: f32, spot: Spot| {
        out.push(Resident {
            id: out.len() as u32,
            x,
            y,
            z,
            yaw: unit(rng) * core::f32::consts::TAU,
            variant: rng.range(0, VARIANTS - 1) as u8,
            spot,
        });
    };

    for house in &plan.houses {
        // В комнатах: в середине разных клеток.
        let inside = rng.range(IN_HOUSE.0, IN_HOUSE.1) as usize;
        if inside > 0 {
            let layout = generate_house(house.seed);
            let mut cells: Vec<(u32, u32)> = (0..layout.depth)
                .flat_map(|z| (0..layout.width).map(move |x| (x, z)))
                .filter(|&(x, z)| layout.room_at(x as i64, z as i64).is_some())
                .collect();
            for _ in 0..inside.min(cells.len()) {
                let (cx, cz) = cells.swap_remove(rng.range(0, cells.len() as u32 - 1) as usize);
                let (x, z) = house.to_world((cx as f32 + 0.5) * CELL, (cz as f32 + 0.5) * CELL);
                if ok(x, z) {
                    push(&mut out, &mut rng, x, house.floor, z, Spot::House);
                }
            }
        }
        // Вокруг: во дворе и на улице, не в других домах.
        let around = rng.range(AROUND_HOUSE.0, AROUND_HOUSE.1);
        for _ in 0..around {
            let (u, v) = around_house(&mut rng, house);
            let (x, z) = house.to_world(u, v);
            if ok(x, z) && !houses.inside(&plan.houses, x, z) {
                push(&mut out, &mut rng, x, terrain.height(x, z), z, Spot::AroundHouse);
            }
        }
    }

    // Вне поселений: орды.
    let size = terrain.settings.size as f32;
    let area_km2 = size * size / 1.0e6;
    let average = (HORDE_SIZE.0 + HORDE_SIZE.1) as f32 / 2.0;
    let hordes = (area_km2 * WILD_PER_KM2 / average).round() as u32;
    for _ in 0..hordes {
        let center = ((unit(&mut rng) * 2.0 - 1.0) * half, (unit(&mut rng) * 2.0 - 1.0) * half);
        let count = rng.range(HORDE_SIZE.0, HORDE_SIZE.1);
        if houses.near(&plan.houses, center.0, center.1, WILD_FROM_HOUSES) {
            // Место занято поселением: орду не ставим (но числа тянем всё
            // равно, чтобы остальные орды стояли на тех же местах).
            for _ in 0..count {
                let _ = (unit(&mut rng), unit(&mut rng), unit(&mut rng), rng.next_u64());
            }
            continue;
        }
        for _ in 0..count {
            let r = HORDE_RADIUS * unit(&mut rng).sqrt();
            let a = unit(&mut rng) * core::f32::consts::TAU;
            let (x, z) = (center.0 + r * a.cos(), center.1 + r * a.sin());
            if ok(x, z) {
                push(&mut out, &mut rng, x, terrain.height(x, z), z, Spot::Wild);
            } else {
                let _ = (unit(&mut rng), rng.next_u64());
            }
        }
    }
    out
}

/// Точка вокруг дома (u вдоль фасада, v вглубь) на расстоянии
/// [`AROUND_HOUSE_REACH`] от стен.
fn around_house(rng: &mut Rng, house: &PlanHouse) -> (f32, f32) {
    let reach = AROUND_HOUSE_REACH.0 + unit(rng) * (AROUND_HOUSE_REACH.1 - AROUND_HOUSE_REACH.0);
    // Точка на периметре дома, отодвинутая наружу.
    let (w, d) = (house.width, house.depth);
    let along = unit(rng) * 2.0 * (w + d);
    let side = unit(rng) - 0.5;
    if along < w {
        (along + side * reach, -reach)
    } else if along < w + d {
        (w + reach, along - w + side * reach)
    } else if along < 2.0 * w + d {
        (along - w - d + side * reach, d + reach)
    } else {
        (-reach, along - 2.0 * w - d + side * reach)
    }
}

fn unit(rng: &mut Rng) -> f32 {
    (rng.next_u64() >> 40) as f32 / (1u64 << 24) as f32
}

fn dist2(a: (f32, f32), b: (f32, f32)) -> f32 {
    (a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)
}

/// Дома по клеткам, чтобы быстро найти ближние.
struct HouseGrid(HashMap<(i32, i32), Vec<usize>>);

const HOUSE_CELL: f32 = 64.0;

impl HouseGrid {
    fn new(houses: &[PlanHouse]) -> Self {
        let mut grid: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
        for (i, h) in houses.iter().enumerate() {
            let (cx, cz) = h.center();
            let r = h.radius();
            for gz in cell(cz - r)..=cell(cz + r) {
                for gx in cell(cx - r)..=cell(cx + r) {
                    grid.entry((gx, gz)).or_default().push(i);
                }
            }
        }
        Self(grid)
    }

    fn around(&self, x: f32, z: f32, reach: f32) -> impl Iterator<Item = usize> + '_ {
        let (x0, x1, z0, z1) = (cell(x - reach), cell(x + reach), cell(z - reach), cell(z + reach));
        (z0..=z1)
            .flat_map(move |gz| (x0..=x1).map(move |gx| (gx, gz)))
            .filter_map(|k| self.0.get(&k))
            .flatten()
            .copied()
    }

    /// Точка в каком-нибудь доме (с запасом 0.5 м от стен).
    fn inside(&self, houses: &[PlanHouse], x: f32, z: f32) -> bool {
        self.around(x, z, 0.0).any(|i| houses[i].distance(x, z) < 0.5)
    }

    /// Есть дом ближе `reach`.
    fn near(&self, houses: &[PlanHouse], x: f32, z: f32, reach: f32) -> bool {
        self.around(x, z, reach).any(|i| houses[i].distance(x, z) < reach)
    }
}

fn cell(v: f32) -> i32 {
    (v / HOUSE_CELL).floor() as i32
}

/// Где вода: озёра по точкам сетки высот, реки по точкам русла.
struct Water {
    origin: f32,
    points: i64,
    lakes: HashSet<u32>,
    rivers: HashMap<(i32, i32), Vec<(f32, f32, f32)>>,
}

const RIVER_CELL: f32 = 64.0;
/// Запас от края воды реки, м.
const RIVER_MARGIN: f32 = 1.5;

impl Water {
    fn new(terrain: &TerrainData, plan: &WorldPlan) -> Self {
        let lakes = plan.lakes.iter().flat_map(|l| l.cells.iter().copied()).collect();
        let mut rivers: HashMap<(i32, i32), Vec<(f32, f32, f32)>> = HashMap::new();
        for river in &plan.rivers {
            for p in river {
                let reach = p.width / 2.0 + RIVER_MARGIN;
                let key = |v: f32| (v / RIVER_CELL).floor() as i32;
                for gz in key(p.z - reach)..=key(p.z + reach) {
                    for gx in key(p.x - reach)..=key(p.x + reach) {
                        rivers.entry((gx, gz)).or_default().push((p.x, p.z, reach));
                    }
                }
            }
        }
        Self {
            origin: -((terrain.points - 1) as f32) * GRID_STEP / 2.0,
            points: terrain.points as i64,
            lakes,
            rivers,
        }
    }

    fn at(&self, x: f32, z: f32) -> bool {
        let ix = ((x - self.origin) / GRID_STEP).round() as i64;
        let iz = ((z - self.origin) / GRID_STEP).round() as i64;
        if (0..self.points).contains(&ix)
            && (0..self.points).contains(&iz)
            && self.lakes.contains(&((iz * self.points + ix) as u32))
        {
            return true;
        }
        let key = ((x / RIVER_CELL).floor() as i32, (z / RIVER_CELL).floor() as i32);
        self.rivers
            .get(&key)
            .is_some_and(|ps| ps.iter().any(|&(px, pz, r)| dist2((x, z), (px, pz)) < r * r))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::build_world;

    #[test]
    fn same_world_same_zombies() {
        let (terrain, plan) = build_world(42, 1024);
        let a = populate(42, &terrain, &plan);
        let b = populate(42, &terrain, &plan);
        assert!(!a.is_empty());
        assert_eq!(a, b);
        assert!(a.iter().enumerate().all(|(i, r)| r.id == i as u32));
    }

    #[test]
    fn nobody_in_water_at_spawn_or_off_map() {
        let (terrain, plan) = build_world(7, 2048);
        let all = populate(7, &terrain, &plan);
        let water = Water::new(&terrain, &plan);
        let half = terrain.half_size();
        for r in &all {
            assert!(!water.at(r.x, r.z), "в воде: {r:?}");
            assert!(r.x.abs() < half && r.z.abs() < half);
            assert!(dist2((r.x, r.z), plan.spawn) > SPAWN_CLEAR * SPAWN_CLEAR);
        }
    }

    #[test]
    fn house_zombies_stand_on_floor_inside() {
        let (terrain, plan) = build_world(42, 2048);
        let all = populate(42, &terrain, &plan);
        let inside: Vec<_> = all.iter().filter(|r| r.spot == Spot::House).collect();
        assert!(!inside.is_empty());
        for r in inside {
            let house = plan
                .houses
                .iter()
                .find(|h| h.distance(r.x, r.z) == 0.0)
                .expect("зомби дома не в доме");
            assert_eq!(r.y, house.floor);
        }
        for r in all.iter().filter(|r| r.spot != Spot::House) {
            assert!(plan.houses.iter().all(|h| h.distance(r.x, r.z) >= 0.5), "в стене: {r:?}");
        }
    }

    /// Сколько зомби в мирах разного размера (для отчёта):
    /// `cargo test -p worldgen --release counts_for_report -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn counts_for_report() {
        for size in [4096, 8192] {
            let t = std::time::Instant::now();
            let (terrain, plan) = build_world(42, size);
            let built = t.elapsed();
            let t = std::time::Instant::now();
            let all = populate(42, &terrain, &plan);
            let count = |s| all.iter().filter(|r| r.spot == s).count();
            println!(
                "мир {size} м: домов {}, зомби {} (в домах {}, вокруг домов {}, вне поселений {}), расстановка {:?} (мир {:?})",
                plan.houses.len(),
                all.len(),
                count(Spot::House),
                count(Spot::AroundHouse),
                count(Spot::Wild),
                t.elapsed(),
                built
            );
        }
    }
}
