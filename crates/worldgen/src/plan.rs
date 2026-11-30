//! План мира для игры: рельеф по областям, вода и дороги одним вызовом.
//!
//! [`build_world`] собирает то, что раньше рисовалось только на картинках
//! предпросмотра: рельеф по областям ([`crate::relief`]), реки и озёра
//! ([`crate::hydro`]), поселения ([`crate::settlements`]) и дороги между ними
//! ([`crate::roads`]) с улицами внутри поселений ([`crate::town`]). Рельеф
//! уходит в обычный [`TerrainData`], а вода и дороги в [`WorldPlan`]: его
//! сервер хранит в `saves/<мир>/plan.bin` и отдаёт игроку вместе с рельефом.
//!
//! Обычные дома с участков ([`crate::town`]) тоже в плане: место, поворот и
//! высота пола ([`PlanHouse`]); сам дом строится по зерну
//! ([`crate::building::generate_house`]). Магазины, склады и многоэтажки
//! ([`crate::special`]) тоже здесь, с видом здания (версия 4). С версии 3 в
//! плане ещё покрытие земли ([`crate::cover`]: по нему растут деревья, см.
//! [`crate::trees`]) и мосты, где дороги переходят реки ([`crate::bridge`]).

use crate::bridge::find_bridges;
use crate::cover::{Cover, land_cover};
use crate::hydro::{Hydro, generate_hydro};
use crate::index::PlanIndex;
use crate::relief::{ReliefSettings, generate_varied};
use crate::roads::{RoadClass, build_roads};
use crate::settlements::place_settlements;
use crate::terrain::{GRID_STEP, TerrainData};
use crate::special::{Building, BuildingKind, generate, house_building};
use crate::town::{Lot, plan_town};

/// Озеро: ровная вода на уровне `level` над точками сетки высот `cells`
/// (номер = iz · points + ix).
#[derive(Clone, Debug, PartialEq)]
pub struct LakeWater {
    pub level: f32,
    pub cells: Vec<u32>,
}

/// Точка реки: место, высота воды и ширина русла, м.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RiverPoint {
    pub x: f32,
    pub z: f32,
    pub y: f32,
    pub width: f32,
}

/// Вид дороги в игре.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RoadKind {
    Highway,
    Road,
    Track,
    /// Главная улица поселения.
    MainStreet,
    Street,
}

impl RoadKind {
    /// Ширина полотна, м.
    pub fn width(self) -> f32 {
        match self {
            RoadKind::Highway => 8.0,
            RoadKind::Road => 6.0,
            RoadKind::Track => 3.5,
            RoadKind::MainStreet => 8.0,
            RoadKind::Street => 6.0,
        }
    }

    fn code(self) -> u8 {
        self as u8
    }

    fn from_code(c: u8) -> Option<Self> {
        Some(match c {
            0 => RoadKind::Highway,
            1 => RoadKind::Road,
            2 => RoadKind::Track,
            3 => RoadKind::MainStreet,
            4 => RoadKind::Street,
            _ => return None,
        })
    }
}

/// Дорога: ломаная по земле.
#[derive(Clone, Debug, PartialEq)]
pub struct PlanRoad {
    pub kind: RoadKind,
    pub points: Vec<(f32, f32)>,
}

/// Обычный дом на участке.
///
/// Координаты дома ([`crate::building::pieces`]: x вдоль фасада, z вглубь,
/// y вверх от верха пола) переводятся в мир так: поворот `yaw` вокруг Y
/// (как `Quat::from_rotation_y`), потом сдвиг в (`x`, `floor`, `z`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlanHouse {
    /// Зерно дома для [`crate::building::generate_house`].
    pub seed: u64,
    /// Обычный дом или особое здание.
    pub kind: BuildingKind,
    /// Левый передний угол дома, м.
    pub x: f32,
    pub z: f32,
    pub yaw: f32,
    /// Ширина вдоль фасада и глубина, м.
    pub width: f32,
    pub depth: f32,
    /// Верх пола, м.
    pub floor: f32,
    /// Самая низкая земля под домом, м: до неё идёт фундамент.
    pub low: f32,
}

impl PlanHouse {
    /// Здание целиком: этажи, лестницы. Размер особого здания в клетках
    /// берётся из `width` и `depth`.
    pub fn building(&self) -> Building {
        match self.kind {
            BuildingKind::House => house_building(self.seed),
            kind => {
                let cells = |m: f32| (m / crate::building::CELL).round() as u32;
                generate(kind, self.seed, cells(self.width), cells(self.depth))
            }
        }
    }

    /// Верх стен последнего этажа над полом первого, м.
    pub fn wall_top(&self) -> f32 {
        (self.kind.floors() - 1) as f32 * crate::building::STOREY + crate::building::WALL_HEIGHT
    }

    /// Ось x дома в мире (X, Z).
    pub fn axis_x(&self) -> (f32, f32) {
        (self.yaw.cos(), -self.yaw.sin())
    }

    /// Ось z дома (вглубь) в мире (X, Z).
    pub fn axis_z(&self) -> (f32, f32) {
        (self.yaw.sin(), self.yaw.cos())
    }

    /// Точка дома (u вдоль фасада, v вглубь) в мире (X, Z).
    pub fn to_world(&self, u: f32, v: f32) -> (f32, f32) {
        let (ax, az) = (self.axis_x(), self.axis_z());
        (self.x + ax.0 * u + az.0 * v, self.z + ax.1 * u + az.1 * v)
    }

    /// Точка мира в координатах дома (u, v).
    pub fn to_local(&self, x: f32, z: f32) -> (f32, f32) {
        let (dx, dz) = (x - self.x, z - self.z);
        let (ax, az) = (self.axis_x(), self.axis_z());
        (dx * ax.0 + dz * ax.1, dx * az.0 + dz * az.1)
    }

    /// Центр дома в мире (X, Z).
    pub fn center(&self) -> (f32, f32) {
        self.to_world(self.width / 2.0, self.depth / 2.0)
    }

    /// Радиус круга вокруг дома, м.
    pub fn radius(&self) -> f32 {
        (self.width * self.width + self.depth * self.depth).sqrt() / 2.0
    }

    /// Расстояние по горизонтали от точки до прямоугольника дома, м.
    pub fn distance(&self, x: f32, z: f32) -> f32 {
        let (u, v) = self.to_local(x, z);
        let du = (-u).max(u - self.width).max(0.0);
        let dv = (-v).max(v - self.depth).max(0.0);
        (du * du + dv * dv).sqrt()
    }
}

/// Мост: прямой настил от берега до берега по дороге.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlanBridge {
    /// Концы настила (x, y верха настила, z), м. Концы лежат на земле.
    pub a: (f32, f32, f32),
    pub b: (f32, f32, f32),
    /// Ширина настила, м.
    pub width: f32,
    /// Уровень воды под мостом, м.
    pub water: f32,
}

/// Вода, дороги и дома мира. У старых миров (без файла плана) пустой.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WorldPlan {
    pub lakes: Vec<LakeWater>,
    pub rivers: Vec<Vec<RiverPoint>>,
    pub roads: Vec<PlanRoad>,
    pub houses: Vec<PlanHouse>,
    pub bridges: Vec<PlanBridge>,
    /// Покрытие земли ([`Cover`] как число) в каждой точке сетки высот (как
    /// `TerrainData::heights`). Пусто у миров до версии 3: там нет деревьев.
    pub cover: Vec<u8>,
    /// Где появляются игроки, м (X, Z).
    pub spawn: (f32, f32),
}

/// Глубина русла, м: ручей, река, большая река.
const CHANNEL_DEPTH: [f32; 3] = [0.7, 1.6, 2.6];
/// Уровень воды в русле (доля глубины ниже берега). Подобран так, чтобы
/// вода пересекала склоны русла на ширине [`RIVER_WIDTH`]: точки сетки
/// через 8 м, русло опущено в точке реки (у большой реки и в соседних
/// вполовину), между точками земля идёт прямо.
const WATER_DEPTH_SHARE: [f32; 3] = [0.8, 0.5, 0.45];
/// Насколько ниже берега вода там, где класса нет (устье в озеро и т. п.), м.
const WATER_BELOW_BANK: f32 = 0.3;
/// Ширина воды, м.
const RIVER_WIDTH: [f32; 3] = [2.5, 8.0, 18.0];

/// Строит рельеф и план мира по зерну и размеру.
pub fn build_world(seed: u64, size: u32) -> (TerrainData, WorldPlan) {
    let varied = generate_varied(&ReliefSettings::new(seed, size));
    let (hydro, mut terrain) = generate_hydro(&varied.terrain);
    let towns = place_settlements(seed, &terrain, &hydro, &varied.landforms);
    let net = build_roads(&terrain, &hydro, &varied.landforms, &towns);
    let cover: Vec<u8> = land_cover(seed, &terrain, &hydro, &varied.landforms, &towns)
        .into_iter()
        .map(|c| c as u8)
        .collect();

    let mut roads: Vec<PlanRoad> = net
        .roads
        .iter()
        .map(|r| PlanRoad {
            kind: match r.class {
                RoadClass::Highway => RoadKind::Highway,
                RoadClass::Road => RoadKind::Road,
                RoadClass::Track => RoadKind::Track,
            },
            points: r.points.clone(),
        })
        .collect();
    let mut footprints = Vec::new();
    for t in &towns {
        let town = plan_town(seed, t, &hydro);
        for p in &town.plots {
            match p.lot {
                Lot::House { seed, footprint } => {
                    footprints.push((seed, BuildingKind::House, footprint))
                }
                Lot::Special { kind, seed, footprint } => footprints.push((seed, kind, footprint)),
                Lot::Empty => {}
            }
        }
        for s in town.streets {
            roads.push(PlanRoad {
                kind: if s.main {
                    RoadKind::MainStreet
                } else {
                    RoadKind::Street
                },
                points: vec![s.a, s.b],
            });
        }
    }

    let rivers = trace_rivers(&hydro, &terrain);
    carve_channels(&hydro, &mut terrain);
    let lakes = hydro
        .lakes
        .iter()
        .map(|l| LakeWater {
            level: l.level as f32,
            cells: l.cells.clone(),
        })
        .collect();
    let houses = place_houses(&terrain, &footprints, &roads);

    // Игроки появляются в самом крупном поселении, иначе на сухом месте у центра.
    let spawn = towns
        .iter()
        .min_by_key(|t| t.kind)
        .map(|t| (t.x, t.z))
        .unwrap_or_else(|| dry_near_center(&hydro));
    let mut plan = WorldPlan {
        lakes,
        rivers,
        roads,
        houses,
        bridges: Vec::new(),
        cover,
        spawn,
    };
    let index = PlanIndex::new(&plan, terrain.points);
    plan.bridges = find_bridges(&terrain, &plan, &index);
    (terrain, plan)
}

/// Мир, созданный до версии 3 плана: без покрытия земли и мостов. Генератор
/// с тех пор мог поменяться, поэтому строим мир по тому же зерну заново и
/// берём покрытие и мосты, только если рельеф, дороги и вода вышли те же.
pub fn upgrade(terrain: &TerrainData, plan: &mut WorldPlan) -> bool {
    if !plan.cover.is_empty() {
        return false;
    }
    let (t2, p2) = build_world(terrain.settings.seed, terrain.settings.size);
    if t2 != *terrain || p2.roads != plan.roads || p2.rivers != plan.rivers || p2.lakes != plan.lakes {
        return false;
    }
    plan.cover = p2.cover;
    plan.bridges = p2.bridges;
    true
}

impl WorldPlan {
    /// Покрытие земли в точке сетки высот (`None` у старых миров).
    pub fn cover_at(&self, i: usize) -> Option<Cover> {
        self.cover.get(i).and_then(|&c| Cover::from_u8(c))
    }
}

/// Пол выше самой высокой земли под домом, м.
const FLOOR_ABOVE_GROUND: f32 = 0.1;
/// Земля под домом проверяется через столько метров.
const FLOOR_PROBE_STEP: f32 = 1.0;
/// Дом не ближе этого к краю дороги, м.
const ROAD_CLEARANCE: f32 = 0.5;

/// Дома с участков: поворот, высота пола и фундамента. Дом, который задевает
/// дорогу между поселениями или другой дом (участки соседних поселений
/// могут лечь друг на друга), не ставится.
fn place_houses(
    terrain: &TerrainData,
    footprints: &[(u64, BuildingKind, [(f32, f32); 4])],
    roads: &[PlanRoad],
) -> Vec<PlanHouse> {
    // Отрезки дорог по клеткам 64 м, чтобы не проверять каждый дом с каждой дорогой.
    const BUCKET: f32 = 64.0;
    let key = |x: f32, z: f32| ((x / BUCKET).floor() as i32, (z / BUCKET).floor() as i32);
    let mut segments: std::collections::HashMap<(i32, i32), Vec<((f32, f32), (f32, f32), f32)>> =
        Default::default();
    for r in roads {
        for w in r.points.windows(2) {
            let (a, b) = (w[0], w[1]);
            let half = r.kind.width() / 2.0;
            let (k0, k1) = (key(a.0.min(b.0) - half, a.1.min(b.1) - half), key(a.0.max(b.0) + half, a.1.max(b.1) + half));
            for kz in k0.1..=k1.1 {
                for kx in k0.0..=k1.0 {
                    segments.entry((kx, kz)).or_default().push((a, b, half));
                }
            }
        }
    }
    let mut placed: std::collections::HashMap<(i32, i32), Vec<usize>> = Default::default();
    let mut out: Vec<PlanHouse> = Vec::new();
    let len = |a: (f32, f32), b: (f32, f32)| ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt();
    for &(seed, kind, f) in footprints {
        let width = len(f[0], f[1]);
        let depth = len(f[0], f[3]);
        let ax = ((f[1].0 - f[0].0) / width, (f[1].1 - f[0].1) / width);
        let inward = (f[3].0 - f[0].0, f[3].1 - f[0].1);
        // Ось z дома при повороте на yaw = (-ax.z, ax.x). Если участок
        // смотрит в другую сторону, начало дома в правом переднем углу.
        let (x, z, yaw) = if -ax.1 * inward.0 + ax.0 * inward.1 >= 0.0 {
            (f[0].0, f[0].1, (-ax.1).atan2(ax.0))
        } else {
            (f[1].0, f[1].1, ax.1.atan2(-ax.0))
        };
        let mut house = PlanHouse { seed, kind, x, z, yaw, width, depth, floor: 0.0, low: 0.0 };
        let (cx, cz) = house.center();
        let r = house.radius();

        let near_road = {
            let (k0, k1) = (key(cx - r, cz - r), key(cx + r, cz + r));
            (k0.1..=k1.1).any(|kz| {
                (k0.0..=k1.0).any(|kx| {
                    segments.get(&(kx, kz)).is_some_and(|list| {
                        list.iter().any(|&(a, b, half)| {
                            segment_to_house(&house, a, b) < half + ROAD_CLEARANCE
                        })
                    })
                })
            })
        };
        if near_road {
            continue;
        }
        let k = key(cx, cz);
        let overlaps = (-1..=1).any(|dz| {
            (-1..=1).any(|dx| {
                placed.get(&(k.0 + dx, k.1 + dz)).is_some_and(|list| {
                    list.iter().any(|&j| houses_overlap(&out[j], &house))
                })
            })
        });
        if overlaps {
            continue;
        }

        // Пол над самой высокой землёй под домом (вместе со стенами).
        let (mut hi, mut lo) = (f32::MIN, f32::MAX);
        let m = crate::building::WALL_THICKNESS;
        let (nu, nv) = (
            ((width + 2.0 * m) / FLOOR_PROBE_STEP).ceil() as i32,
            ((depth + 2.0 * m) / FLOOR_PROBE_STEP).ceil() as i32,
        );
        for j in 0..=nv {
            for i in 0..=nu {
                let u = -m + (width + 2.0 * m) * i as f32 / nu as f32;
                let v = -m + (depth + 2.0 * m) * j as f32 / nv as f32;
                let (wx, wz) = house.to_world(u, v);
                let h = terrain.height(wx, wz);
                hi = hi.max(h);
                lo = lo.min(h);
            }
        }
        house.floor = hi + FLOOR_ABOVE_GROUND;
        house.low = lo;
        placed.entry(k).or_default().push(out.len());
        out.push(house);
    }
    out
}

/// Расстояние от отрезка до прямоугольника дома, м (0, если пересекает).
fn segment_to_house(h: &PlanHouse, a: (f32, f32), b: (f32, f32)) -> f32 {
    let (a, b) = (h.to_local(a.0, a.1), h.to_local(b.0, b.1));
    // Отрезок пересекает прямоугольник: проверяем по точкам отрезка через
    // 0,5 м, этого хватает (дома больше 8 м, дороги шире 3 м).
    let len = ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt();
    let n = (len / 0.5).ceil().max(1.0) as i32;
    (0..=n)
        .map(|i| {
            let t = i as f32 / n as f32;
            let (u, v) = (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
            let du = (-u).max(u - h.width).max(0.0);
            let dv = (-v).max(v - h.depth).max(0.0);
            (du * du + dv * dv).sqrt()
        })
        .fold(f32::MAX, f32::min)
}

/// Пересекаются ли два дома (с зазором 1 м): по разделяющим осям.
fn houses_overlap(a: &PlanHouse, b: &PlanHouse) -> bool {
    let corners = |h: &PlanHouse| {
        [
            h.to_world(-0.5, -0.5),
            h.to_world(h.width + 0.5, -0.5),
            h.to_world(h.width + 0.5, h.depth + 0.5),
            h.to_world(-0.5, h.depth + 0.5),
        ]
    };
    let (ca, cb) = (corners(a), corners(b));
    for axis in [a.axis_x(), a.axis_z(), b.axis_x(), b.axis_z()] {
        let proj = |c: &[(f32, f32); 4]| {
            c.iter().fold((f32::MAX, f32::MIN), |(lo, hi), p| {
                let d = p.0 * axis.0 + p.1 * axis.1;
                (lo.min(d), hi.max(d))
            })
        };
        let (pa, pb) = (proj(&ca), proj(&cb));
        if pa.1 < pb.0 || pb.1 < pa.0 {
            return false;
        }
    }
    true
}

fn dry_near_center(hydro: &Hydro) -> (f32, f32) {
    (0..hydro.accum.len())
        .filter(|&i| !hydro.is_water(i))
        .map(|i| hydro.point_xz(i as u32))
        .min_by(|a, b| (a.0 * a.0 + a.1 * a.1).total_cmp(&(b.0 * b.0 + b.1 * b.1)))
        .unwrap_or((0.0, 0.0))
}

/// Реки ломаными: от каждого истока вниз по течению, пока не встретится уже
/// пройденная точка (слияние), озеро или край мира.
fn trace_rivers(hydro: &Hydro, terrain: &TerrainData) -> Vec<Vec<RiverPoint>> {
    let n = hydro.accum.len();
    let mut upstream = vec![0u8; n];
    for i in 0..n {
        let to = hydro.flow_to[i];
        if hydro.stream(i).is_some() && to != u32::MAX {
            upstream[to as usize] = upstream[to as usize].saturating_add(1);
        }
    }
    let point = |i: usize| -> RiverPoint {
        let (x, z) = hydro.point_xz(i as u32);
        let h = terrain.heights[i] as f32 / 100.0;
        match hydro.stream(i) {
            Some(s) => RiverPoint {
                x,
                z,
                y: h - CHANNEL_DEPTH[s as usize] * WATER_DEPTH_SHARE[s as usize],
                width: RIVER_WIDTH[s as usize],
            },
            // Устье в озере: вода на уровне озера.
            None => {
                let lake = hydro.lake_of[i];
                let y = if lake != 0 {
                    hydro.lakes[lake as usize - 1].level as f32
                } else {
                    h - WATER_BELOW_BANK
                };
                RiverPoint {
                    x,
                    z,
                    y,
                    width: 2.5,
                }
            }
        }
    };
    let mut seen = vec![false; n];
    let mut out = Vec::new();
    // Истоки по порядку номеров: результат не зависит ни от чего, кроме мира.
    for start in 0..n {
        if hydro.stream(start).is_none() || upstream[start] != 0 {
            continue;
        }
        let mut chain = Vec::new();
        let mut i = start;
        loop {
            chain.push(point(i));
            if seen[i] || hydro.stream(i).is_none() {
                break;
            }
            seen[i] = true;
            let to = hydro.flow_to[i];
            if to == u32::MAX {
                break;
            }
            i = to as usize;
        }
        // Вода не течёт в гору: уровень вниз по течению не выше, чем выше.
        for k in 1..chain.len() {
            chain[k].y = chain[k].y.min(chain[k - 1].y);
        }
        if chain.len() >= 2 {
            out.push(chain);
        }
    }
    out
}

/// Опускает землю под реками, чтобы вода текла в русле, а не поверх травы.
fn carve_channels(hydro: &Hydro, terrain: &mut TerrainData) {
    let n = terrain.points as i64;
    let mut lower = vec![0.0f32; terrain.heights.len()];
    for i in 0..hydro.accum.len() {
        let Some(s) = hydro.stream(i) else { continue };
        let depth = CHANNEL_DEPTH[s as usize];
        let (x, z) = ((i as i64) % n, (i as i64) / n);
        // Большая река шире шага сетки: опускает и соседние точки (вполовину).
        let reach = if RIVER_WIDTH[s as usize] > 2.0 * GRID_STEP {
            1
        } else {
            0
        };
        for dz in -reach..=reach {
            for dx in -reach..=reach {
                let (xx, zz) = (x + dx, z + dz);
                if xx < 0 || zz < 0 || xx >= n || zz >= n {
                    continue;
                }
                let d = if dx == 0 && dz == 0 {
                    depth
                } else {
                    depth * 0.5
                };
                let j = (zz * n + xx) as usize;
                lower[j] = lower[j].max(d);
            }
        }
        // Шаг по диагонали: опускаем и два угла между точками, иначе
        // посередине шага земля выше воды и река рвётся на лужи.
        let to = hydro.flow_to[i];
        if to != u32::MAX {
            let (tx, tz) = ((to as i64) % n, (to as i64) / n);
            if tx != x && tz != z {
                for (cx, cz) in [(tx, z), (x, tz)] {
                    let j = (cz * n + cx) as usize;
                    lower[j] = lower[j].max(depth * 0.6);
                }
            }
        }
    }
    for (h, d) in terrain.heights.iter_mut().zip(lower) {
        *h = h.saturating_sub((d * 100.0).round() as u16);
    }
}

// --- Файл плана ---
//
// `saves/<мир>/plan.bin` и то же по сети: метка "ZTPL", версия, затем
// сжатое тело (озёра, реки, дороги, точка появления; с версии 2 ещё дома,
// с версии 3 мосты и покрытие земли, с версии 4 у дома вид здания). Старые
// версии читаются, чего в них нет, то пусто; до версии 4 все дома обычные.

const MAGIC: &[u8; 4] = b"ZTPL";
const FORMAT_VERSION: u32 = 4;

#[derive(Debug)]
pub struct PlanFormatError(pub String);

impl std::fmt::Display for PlanFormatError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "файл плана мира повреждён: {}", self.0)
    }
}

impl std::error::Error for PlanFormatError {}

struct Writer(Vec<u8>);

impl Writer {
    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn f32(&mut self, v: f32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn u64(&mut self, v: u64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8], PlanFormatError> {
        if self.0.len() < n {
            return Err(PlanFormatError("файл обрезан".into()));
        }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Ok(a)
    }
    fn u32(&mut self) -> Result<u32, PlanFormatError> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn f32(&mut self) -> Result<f32, PlanFormatError> {
        Ok(f32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn u64(&mut self) -> Result<u64, PlanFormatError> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn u8(&mut self) -> Result<u8, PlanFormatError> {
        Ok(self.take(1)?[0])
    }
    /// Длина списка, не больше того, что вообще может уместиться в остатке.
    fn len(&mut self, item: usize) -> Result<usize, PlanFormatError> {
        let n = self.u32()? as usize;
        if n.saturating_mul(item) > self.0.len() {
            return Err(PlanFormatError("неверная длина списка".into()));
        }
        Ok(n)
    }
}

impl WorldPlan {
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut w = Writer(Vec::new());
        w.f32(self.spawn.0);
        w.f32(self.spawn.1);
        w.u32(self.lakes.len() as u32);
        for l in &self.lakes {
            w.f32(l.level);
            w.u32(l.cells.len() as u32);
            for &c in &l.cells {
                w.u32(c);
            }
        }
        w.u32(self.rivers.len() as u32);
        for r in &self.rivers {
            w.u32(r.len() as u32);
            for p in r {
                for v in [p.x, p.z, p.y, p.width] {
                    w.f32(v);
                }
            }
        }
        w.u32(self.roads.len() as u32);
        for r in &self.roads {
            w.0.push(r.kind.code());
            w.u32(r.points.len() as u32);
            for &(x, z) in &r.points {
                w.f32(x);
                w.f32(z);
            }
        }
        w.u32(self.houses.len() as u32);
        for h in &self.houses {
            w.u64(h.seed);
            w.0.push(h.kind.code());
            for v in [h.x, h.z, h.yaw, h.width, h.depth, h.floor, h.low] {
                w.f32(v);
            }
        }
        w.u32(self.bridges.len() as u32);
        for b in &self.bridges {
            for v in [b.a.0, b.a.1, b.a.2, b.b.0, b.b.1, b.b.2, b.width, b.water] {
                w.f32(v);
            }
        }
        w.u32(self.cover.len() as u32);
        w.0.extend_from_slice(&self.cover);
        let mut out = Vec::new();
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&FORMAT_VERSION.to_le_bytes());
        out.extend_from_slice(&(w.0.len() as u32).to_le_bytes());
        out.extend_from_slice(&miniz_oxide::deflate::compress_to_vec(&w.0, 6));
        out
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, PlanFormatError> {
        let err = |m: &str| PlanFormatError(m.into());
        let mut head = Reader(bytes);
        if head.take(4)? != MAGIC {
            return Err(err("это не файл плана мира"));
        }
        let version = head.u32()?;
        if !(1..=FORMAT_VERSION).contains(&version) {
            return Err(err(&format!("неизвестная версия формата {version}")));
        }
        let size = head.u32()? as usize;
        if size > 512 << 20 {
            return Err(err("слишком большой"));
        }
        let body = miniz_oxide::inflate::decompress_to_vec_with_limit(head.0, size)
            .map_err(|_| err("не удалось распаковать"))?;
        let mut r = Reader(&body);
        let spawn = (r.f32()?, r.f32()?);
        let mut lakes = Vec::new();
        for _ in 0..r.len(8)? {
            let level = r.f32()?;
            let cells = (0..r.len(4)?).map(|_| r.u32()).collect::<Result<_, _>>()?;
            lakes.push(LakeWater { level, cells });
        }
        let mut rivers = Vec::new();
        for _ in 0..r.len(4)? {
            let mut chain = Vec::new();
            for _ in 0..r.len(16)? {
                let (x, z, y, width) = (r.f32()?, r.f32()?, r.f32()?, r.f32()?);
                chain.push(RiverPoint { x, z, y, width });
            }
            rivers.push(chain);
        }
        let mut roads = Vec::new();
        for _ in 0..r.len(5)? {
            let kind = RoadKind::from_code(r.u8()?).ok_or_else(|| err("неизвестный вид дороги"))?;
            let points = (0..r.len(8)?)
                .map(|_| Ok((r.f32()?, r.f32()?)))
                .collect::<Result<_, PlanFormatError>>()?;
            roads.push(PlanRoad { kind, points });
        }
        let mut houses = Vec::new();
        if version >= 2 {
            for _ in 0..r.len(36)? {
                let seed = r.u64()?;
                let kind = if version >= 4 {
                    BuildingKind::from_code(r.u8()?).ok_or_else(|| err("неизвестный вид здания"))?
                } else {
                    BuildingKind::House
                };
                let (x, z, yaw) = (r.f32()?, r.f32()?, r.f32()?);
                let (width, depth, floor, low) = (r.f32()?, r.f32()?, r.f32()?, r.f32()?);
                houses.push(PlanHouse { seed, kind, x, z, yaw, width, depth, floor, low });
            }
        }
        let (mut bridges, mut cover) = (Vec::new(), Vec::new());
        if version >= 3 {
            for _ in 0..r.len(32)? {
                let mut v = [0.0f32; 8];
                for x in &mut v {
                    *x = r.f32()?;
                }
                bridges.push(PlanBridge {
                    a: (v[0], v[1], v[2]),
                    b: (v[3], v[4], v[5]),
                    width: v[6],
                    water: v[7],
                });
            }
            let n = r.len(1)?;
            cover = r.take(n)?.to_vec();
        }
        Ok(WorldPlan {
            lakes,
            rivers,
            roads,
            houses,
            bridges,
            cover,
            spawn,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn world_has_water_roads_and_saves() {
        let (t, plan) = build_world(42, 4096);
        assert!(!plan.rivers.is_empty(), "нет рек");
        assert!(!plan.roads.is_empty(), "нет дорог");
        assert!(!plan.houses.is_empty(), "нет домов");
        // Дом по зерну того же размера, что место под него, и пол над землёй.
        let specials = plan.houses.iter().filter(|h| h.kind != BuildingKind::House).count();
        assert!(specials > 0, "нет магазинов, складов и многоэтажек");
        for h in plan.houses.iter().filter(|h| h.kind != BuildingKind::House).take(100).chain(plan.houses.iter().take(200)) {
            let (w, d) = h.building().size_m();
            assert!((w - h.width).abs() < 0.01 && (d - h.depth).abs() < 0.01, "{h:?}");
            let (cx, cz) = h.center();
            assert!(h.floor > t.height(cx, cz) && h.low <= h.floor, "{h:?}");
            let (u, v) = h.to_local(cx, cz);
            assert!((u - h.width / 2.0).abs() < 0.01 && (v - h.depth / 2.0).abs() < 0.01);
        }
        let back = WorldPlan::from_bytes(&plan.to_bytes()).unwrap();
        assert_eq!(plan, back);
        // Тот же мир по тому же зерну.
        let (t2, plan2) = build_world(42, 4096);
        assert_eq!(t, t2);
        assert_eq!(plan, plan2);
        // Точка появления на суше.
        let (x, z) = plan.spawn;
        assert!(x.abs() < t.half_size() && z.abs() < t.half_size());
        // Вода в реке не выше берега.
        for r in &plan.rivers {
            for p in r {
                assert!(
                    p.y <= t.plan_height(p.x, p.z) + 3.0,
                    "вода над землёй в {p:?}"
                );
            }
        }
        assert!(WorldPlan::from_bytes(b"ZTPL").is_err());
        assert_eq!(
            WorldPlan::from_bytes(&WorldPlan::default().to_bytes()).unwrap(),
            WorldPlan::default()
        );
    }
}
