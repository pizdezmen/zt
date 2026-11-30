//! Быстрые вопросы к плану мира по месту: есть ли тут вода и на какой
//! высоте, далеко ли дорога, дом, мост.
//!
//! План хранит реки и дороги ломаными, а дома списком. Чтобы не перебирать
//! их все на каждый вопрос, [`PlanIndex`] раскладывает их по квадратам
//! [`BUCKET`] м. Строится один раз на мир (сервер и клиент строят одно и то
//! же из одного плана).

use std::collections::HashMap;

use crate::plan::{PlanBridge, RiverPoint, WorldPlan};
use crate::terrain::GRID_STEP;

/// Сторона квадрата раскладки, м.
pub const BUCKET: f32 = 32.0;
/// Насколько видимая вода реки шире её русла с каждой стороны, м: лента воды
/// уходит краями под берег, а край воды там, где склон русла пересекает её
/// уровень. Так же рисует клиент.
pub const RIVER_MARGIN: f32 = 3.0;
/// Самый большой запас к дороге, о котором можно спросить, м.
const ROAD_MAX_MARGIN: f32 = 3.0;
/// Самый большой запас к дому, о котором можно спросить, м.
const HOUSE_MAX_MARGIN: f32 = 4.0;

#[derive(Default)]
struct Bucket {
    /// (номер дороги, номер точки начала отрезка)
    roads: Vec<(u32, u32)>,
    /// (номер реки, номер точки начала отрезка)
    rivers: Vec<(u32, u32)>,
    houses: Vec<u32>,
    bridges: Vec<u32>,
}

/// Раскладка плана по квадратам.
pub struct PlanIndex {
    buckets: HashMap<(i32, i32), Bucket>,
    /// Клетки сетки высот (номер = iz · points + ix левого нижнего угла),
    /// над которыми стоит вода озера, и её уровень. С запасом в две точки к
    /// берегу, как рисует клиент.
    lake_quads: HashMap<u32, f32>,
    points: i64,
    origin: f32,
}

fn key(x: f32, z: f32) -> (i32, i32) {
    ((x / BUCKET).floor() as i32, (z / BUCKET).floor() as i32)
}

/// Квадраты, которые задевает прямоугольник.
fn keys(min: (f32, f32), max: (f32, f32)) -> impl Iterator<Item = (i32, i32)> {
    let (a, b) = (key(min.0, min.1), key(max.0, max.1));
    (a.1..=b.1).flat_map(move |z| (a.0..=b.0).map(move |x| (x, z)))
}

/// Ближайшая точка отрезка a–b к p: доля пути и расстояние.
pub fn project(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> (f32, f32) {
    let (dx, dz) = (b.0 - a.0, b.1 - a.1);
    let len2 = dx * dx + dz * dz;
    let t = if len2 > 1e-9 {
        (((p.0 - a.0) * dx + (p.1 - a.1) * dz) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let (qx, qz) = (a.0 + dx * t, a.1 + dz * t);
    (t, ((p.0 - qx).powi(2) + (p.1 - qz).powi(2)).sqrt())
}

impl PlanIndex {
    /// `points`: точек сетки высот по стороне (как у рельефа этого мира).
    pub fn new(plan: &WorldPlan, points: u32) -> Self {
        let n = points as i64;
        let origin = -((n - 1) as f32) * GRID_STEP / 2.0;
        let mut buckets: HashMap<(i32, i32), Bucket> = HashMap::new();

        for (r, road) in plan.roads.iter().enumerate() {
            let reach = road.kind.width() / 2.0 + ROAD_MAX_MARGIN;
            for (k, w) in road.points.windows(2).enumerate() {
                let (a, b) = (w[0], w[1]);
                for kk in keys(
                    (a.0.min(b.0) - reach, a.1.min(b.1) - reach),
                    (a.0.max(b.0) + reach, a.1.max(b.1) + reach),
                ) {
                    buckets.entry(kk).or_default().roads.push((r as u32, k as u32));
                }
            }
        }
        for (r, river) in plan.rivers.iter().enumerate() {
            for (k, w) in river.windows(2).enumerate() {
                let (a, b) = (&w[0], &w[1]);
                let reach = a.width.max(b.width) / 2.0 + RIVER_MARGIN;
                for kk in keys(
                    (a.x.min(b.x) - reach, a.z.min(b.z) - reach),
                    (a.x.max(b.x) + reach, a.z.max(b.z) + reach),
                ) {
                    buckets.entry(kk).or_default().rivers.push((r as u32, k as u32));
                }
            }
        }
        for (i, h) in plan.houses.iter().enumerate() {
            let (cx, cz) = h.center();
            let reach = h.radius() + HOUSE_MAX_MARGIN;
            for kk in keys((cx - reach, cz - reach), (cx + reach, cz + reach)) {
                buckets.entry(kk).or_default().houses.push(i as u32);
            }
        }
        for (i, b) in plan.bridges.iter().enumerate() {
            let reach = b.width / 2.0 + 1.0;
            for kk in keys(
                (b.a.0.min(b.b.0) - reach, b.a.2.min(b.b.2) - reach),
                (b.a.0.max(b.b.0) + reach, b.a.2.max(b.b.2) + reach),
            ) {
                buckets.entry(kk).or_default().bridges.push(i as u32);
            }
        }

        let mut lake_quads: HashMap<u32, f32> = HashMap::new();
        for lake in &plan.lakes {
            for &c in &lake.cells {
                let (x, z) = ((c as i64) % n, (c as i64) / n);
                for dz in -2..=1 {
                    for dx in -2..=1 {
                        let (xx, zz) = (x + dx, z + dz);
                        if xx >= 0 && zz >= 0 && xx < n - 1 && zz < n - 1 {
                            let q = lake_quads.entry((zz * n + xx) as u32).or_insert(lake.level);
                            *q = q.max(lake.level);
                        }
                    }
                }
            }
        }
        Self {
            buckets,
            lake_quads,
            points: n,
            origin,
        }
    }

    /// Клетки озёр: (x0, z0) угла клетки [`GRID_STEP`] м и уровень воды.
    /// По порядку номеров.
    pub fn lake_quads(&self) -> Vec<(f32, f32, f32)> {
        let mut q: Vec<_> = self.lake_quads.iter().map(|(&c, &l)| (c, l)).collect();
        q.sort_unstable_by_key(|x| x.0);
        q.into_iter()
            .map(|(c, level)| {
                let (x, z) = ((c as i64) % self.points, (c as i64) / self.points);
                (
                    self.origin + x as f32 * GRID_STEP,
                    self.origin + z as f32 * GRID_STEP,
                    level,
                )
            })
            .collect()
    }

    /// Уровень воды озера над точкой, если она в озере.
    pub fn lake_level(&self, x: f32, z: f32) -> Option<f32> {
        let gx = ((x - self.origin) / GRID_STEP).floor() as i64;
        let gz = ((z - self.origin) / GRID_STEP).floor() as i64;
        if gx < 0 || gz < 0 || gx >= self.points - 1 || gz >= self.points - 1 {
            return None;
        }
        self.lake_quads.get(&((gz * self.points + gx) as u32)).copied()
    }

    /// Уровень воды реки над точкой (самый высокий из рек, чья лента воды
    /// накрывает точку).
    pub fn river_level(&self, plan: &WorldPlan, x: f32, z: f32) -> Option<f32> {
        let bucket = self.buckets.get(&key(x, z))?;
        let mut best: Option<f32> = None;
        for &(r, k) in &bucket.rivers {
            let chain = &plan.rivers[r as usize];
            let (a, b): (&RiverPoint, &RiverPoint) = (&chain[k as usize], &chain[k as usize + 1]);
            let (t, d) = project((x, z), (a.x, a.z), (b.x, b.z));
            let half = (a.width + (b.width - a.width) * t) / 2.0 + RIVER_MARGIN;
            if d <= half {
                let y = a.y + (b.y - a.y) * t;
                best = Some(best.map_or(y, |v: f32| v.max(y)));
            }
        }
        best
    }

    /// Уровень воды над точкой: озеро или река. Вода есть там, где земля
    /// (или ноги) ниже этого уровня.
    pub fn water_level(&self, plan: &WorldPlan, x: f32, z: f32) -> Option<f32> {
        match (self.lake_level(x, z), self.river_level(plan, x, z)) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        }
    }

    /// Ближе ли точка к краю какой-нибудь дороги, чем `margin` м (не больше 3 м).
    pub fn near_road(&self, plan: &WorldPlan, x: f32, z: f32, margin: f32) -> bool {
        let Some(bucket) = self.buckets.get(&key(x, z)) else {
            return false;
        };
        bucket.roads.iter().any(|&(r, k)| {
            let road = &plan.roads[r as usize];
            let (a, b) = (road.points[k as usize], road.points[k as usize + 1]);
            project((x, z), a, b).1 < road.kind.width() / 2.0 + margin
        })
    }

    /// Ближе ли точка к стене дома, чем `margin` м (не больше 4 м).
    pub fn near_house(&self, plan: &WorldPlan, x: f32, z: f32, margin: f32) -> bool {
        let Some(bucket) = self.buckets.get(&key(x, z)) else {
            return false;
        };
        bucket
            .houses
            .iter()
            .any(|&i| plan.houses[i as usize].distance(x, z) < margin)
    }

    /// Мосты, рядом с которыми может быть точка.
    pub fn bridges_near<'a>(
        &'a self,
        plan: &'a WorldPlan,
        x: f32,
        z: f32,
    ) -> impl Iterator<Item = &'a PlanBridge> + 'a {
        self.buckets
            .get(&key(x, z))
            .into_iter()
            .flat_map(|b| b.bridges.iter())
            .map(|&i| &plan.bridges[i as usize])
    }
}
