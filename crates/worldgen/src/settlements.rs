//! Поселения на плане мира (ПРЕДЛОЖЕНИЕ, в игру пока не подключено).
//!
//! Четыре ступени: город, городок, село, хутор. Как в настоящей местности,
//! люди селятся на ровной земле у воды и не в горах: города у больших рек и
//! озёр, сёла у любой воды, хутора где придётся. Крупные ставятся первыми,
//! мелкие заполняют промежутки, между соседями держится расстояние.
//!
//! Здесь только место и размер поселения. Улицы и дома внутри строятся
//! отдельно (шаг «город изнутри»).

use crate::hydro::{Hydro, Stream};
use crate::noise::hash_unit;
use crate::relief::Landform;
use crate::terrain::{GRID_STEP, TerrainData};

/// Ступень поселения.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SettlementKind {
    City,
    Town,
    Village,
    Hamlet,
}

impl SettlementKind {
    pub const ALL: [SettlementKind; 4] = [Self::City, Self::Town, Self::Village, Self::Hamlet];

    /// Радиус застройки, м.
    pub fn radius(self) -> f32 {
        match self {
            Self::City => 700.0,
            Self::Town => 350.0,
            Self::Village => 160.0,
            Self::Hamlet => 70.0,
        }
    }

    /// Сколько квадратных километров мира приходится на одно такое поселение.
    fn km2_per_one(self) -> f32 {
        match self {
            Self::City => 60.0,
            Self::Town => 16.0,
            Self::Village => 3.5,
            Self::Hamlet => 2.5,
        }
    }

    /// Не ближе, м, к поселению той же ступени.
    fn same_gap(self) -> f32 {
        match self {
            Self::City => 4000.0,
            Self::Town => 2200.0,
            Self::Village => 1100.0,
            Self::Hamlet => 600.0,
        }
    }

    /// Насколько важна вода рядом (0..1) и как далеко она может быть, м.
    fn water_need(self) -> (f32, f32) {
        match self {
            Self::City => (1.0, 500.0),
            Self::Town => (0.8, 400.0),
            Self::Village => (0.6, 300.0),
            Self::Hamlet => (0.3, 250.0),
        }
    }
}

/// Одно поселение.
#[derive(Clone, Debug, PartialEq)]
pub struct Settlement {
    pub kind: SettlementKind,
    /// Центр, м.
    pub x: f32,
    pub z: f32,
    pub radius: f32,
}

/// Расстояние (в шагах сетки) от каждой точки до ближайшей точки, где
/// `src` = истина. Два прохода с шагами 1 и √2.
pub(crate) fn distance_field(n: usize, src: impl Fn(usize) -> bool) -> Vec<f32> {
    let mut d: Vec<f32> = (0..n * n)
        .map(|i| if src(i) { 0.0 } else { f32::MAX / 4.0 })
        .collect();
    let s2 = std::f32::consts::SQRT_2;
    for z in 0..n {
        for x in 0..n {
            let i = z * n + x;
            let mut v = d[i];
            if x > 0 {
                v = v.min(d[i - 1] + 1.0);
            }
            if z > 0 {
                v = v.min(d[i - n] + 1.0);
                if x > 0 {
                    v = v.min(d[i - n - 1] + s2);
                }
                if x + 1 < n {
                    v = v.min(d[i - n + 1] + s2);
                }
            }
            d[i] = v;
        }
    }
    for z in (0..n).rev() {
        for x in (0..n).rev() {
            let i = z * n + x;
            let mut v = d[i];
            if x + 1 < n {
                v = v.min(d[i + 1] + 1.0);
            }
            if z + 1 < n {
                v = v.min(d[i + n] + 1.0);
                if x + 1 < n {
                    v = v.min(d[i + n + 1] + s2);
                }
                if x > 0 {
                    v = v.min(d[i + n - 1] + s2);
                }
            }
            d[i] = v;
        }
    }
    d
}

/// Сумма значений в квадрате за O(1): таблица накопленных сумм.
struct Integral {
    n: usize,
    sum: Vec<f64>,
}

impl Integral {
    fn new(n: usize, v: impl Fn(usize) -> f64) -> Self {
        let m = n + 1;
        let mut sum = vec![0.0; m * m];
        for z in 0..n {
            let mut row = 0.0;
            for x in 0..n {
                row += v(z * n + x);
                sum[(z + 1) * m + x + 1] = sum[z * m + x + 1] + row;
            }
        }
        Self { n, sum }
    }

    /// Среднее в квадрате с центром (x, z) и полустороной `r` точек.
    fn mean(&self, x: usize, z: usize, r: usize) -> f64 {
        let m = self.n + 1;
        let (x0, z0) = (x.saturating_sub(r), z.saturating_sub(r));
        let (x1, z1) = ((x + r + 1).min(self.n), (z + r + 1).min(self.n));
        let s = self.sum[z1 * m + x1] - self.sum[z0 * m + x1] - self.sum[z1 * m + x0]
            + self.sum[z0 * m + x0];
        s / ((x1 - x0) * (z1 - z0)) as f64
    }
}

/// Шаг перебора мест под поселения, точек сетки (×8 м).
const CANDIDATE_STEP: usize = 4;
/// Средний уклон, выше которого строиться нельзя (метров на метр).
const MAX_SLOPE: f64 = 0.12;
/// Доля воды в черте поселения, выше которой место не годится.
const MAX_WATER: f64 = 0.08;

/// Расставляет поселения по рельефу и воде. Одинаковые входы = одинаковый
/// результат. `landforms` идут по той же сетке, что и высоты.
pub fn place_settlements(
    seed: u64,
    terrain: &TerrainData,
    hydro: &Hydro,
    landforms: &[Landform],
) -> Vec<Settlement> {
    let n = terrain.points as usize;
    let h = |i: usize| terrain.heights[i] as f64 / 100.0;
    // Уклон в каждой точке.
    let slope = Integral::new(n, |i| {
        let (x, z) = (i % n, i / n);
        let (xa, xb) = (x.saturating_sub(1), (x + 1).min(n - 1));
        let (za, zb) = (z.saturating_sub(1), (z + 1).min(n - 1));
        let gx = (h(z * n + xb) - h(z * n + xa)) / ((xb - xa).max(1) as f64 * GRID_STEP as f64);
        let gz = (h(zb * n + x) - h(za * n + x)) / ((zb - za).max(1) as f64 * GRID_STEP as f64);
        (gx * gx + gz * gz).sqrt()
    });
    let water = Integral::new(n, |i| hydro.is_water(i) as u8 as f64);
    let mountains = Integral::new(n, |i| (landforms[i] == Landform::Mountains) as u8 as f64);
    // До любой воды и до большой (река, большая река, озеро).
    let to_any = distance_field(n, |i| hydro.is_water(i));
    let to_big = distance_field(n, |i| {
        hydro.lake_of[i] != 0 || hydro.stream(i) >= Some(Stream::River)
    });

    let lo = *terrain.heights.iter().min().unwrap_or(&0) as f64 / 100.0;
    let hi = (*terrain.heights.iter().max().unwrap_or(&0) as f64 / 100.0).max(lo + 1.0);
    let size = terrain.settings.size as f32;
    let area_km2 = size * size / 1.0e6;
    let half = terrain.half_size();
    let origin = -((n - 1) as f32) * GRID_STEP / 2.0;

    let mut placed: Vec<Settlement> = Vec::new();
    for kind in SettlementKind::ALL {
        let want = (area_km2 / kind.km2_per_one()).round() as usize;
        if want == 0 {
            continue;
        }
        let radius = kind.radius();
        let r_pts = (radius / GRID_STEP).ceil() as usize;
        let (water_weight, water_reach) = kind.water_need();
        let dist = if kind <= SettlementKind::Town {
            &to_big
        } else {
            &to_any
        };
        let margin = ((radius + 150.0) / GRID_STEP).ceil() as usize;
        let mut cands: Vec<(f32, usize)> = Vec::new();
        for z in (margin..n.saturating_sub(margin)).step_by(CANDIDATE_STEP) {
            for x in (margin..n.saturating_sub(margin)).step_by(CANDIDATE_STEP) {
                let i = z * n + x;
                if hydro.is_water(i) {
                    continue;
                }
                let s = slope.mean(x, z, r_pts);
                let wet = water.mean(x, z, r_pts);
                if s > MAX_SLOPE || wet > MAX_WATER {
                    continue;
                }
                let mtn = mountains.mean(x, z, r_pts);
                let d = dist[i] * GRID_STEP;
                let near = (1.0 - d / water_reach).clamp(0.0, 1.0);
                // Ровно, у воды, пониже, не в горах, плюс немного случайности.
                let score = 1.0 - (s / MAX_SLOPE) as f32
                    + water_weight * near
                    + 0.3 * (1.0 - ((h(i) - lo) / (hi - lo)) as f32)
                    - 1.5 * mtn as f32
                    + 0.35 * hash_unit(seed ^ 0x5E77 ^ kind as u64, x as i32, z as i32);
                cands.push((score, i));
            }
        }
        cands.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        let mut got = 0;
        for &(score, i) in &cands {
            if got >= want || score < 0.2 {
                break;
            }
            let x = origin + (i % n) as f32 * GRID_STEP;
            let z = origin + (i / n) as f32 * GRID_STEP;
            let fits = placed.iter().all(|p| {
                let d = ((p.x - x).powi(2) + (p.z - z).powi(2)).sqrt();
                let gap = if p.kind == kind {
                    kind.same_gap()
                } else {
                    p.radius + radius + 350.0
                };
                d >= gap
            });
            if fits && x.abs() < half && z.abs() < half {
                placed.push(Settlement { kind, x, z, radius });
                got += 1;
            }
        }
    }
    placed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hydro::generate_hydro;
    use crate::relief::{ReliefSettings, generate_varied};

    fn world(seed: u64, size: u32) -> (TerrainData, Hydro, Vec<Landform>) {
        let v = generate_varied(&ReliefSettings::new(seed, size));
        let (hy, carved) = generate_hydro(&v.terrain);
        (carved, hy, v.landforms)
    }

    /// На большой карте есть все ступени, никто не стоит в воде и не налезает
    /// на соседа, и результат повторяется.
    #[test]
    fn settlements_on_big_map() {
        let (t, hy, lf) = world(42, 8192);
        let a = place_settlements(42, &t, &hy, &lf);
        assert_eq!(a, place_settlements(42, &t, &hy, &lf));
        for k in SettlementKind::ALL {
            assert!(a.iter().any(|s| s.kind == k), "нет {k:?}");
        }
        for (i, s) in a.iter().enumerate() {
            assert!(!hy.is_water(hy.index_at(s.x, s.z)), "{s:?} в воде");
            for o in &a[i + 1..] {
                let d = ((s.x - o.x).powi(2) + (s.z - o.z).powi(2)).sqrt();
                assert!(d > s.radius + o.radius, "{s:?} налезает на {o:?}");
            }
        }
    }
}
