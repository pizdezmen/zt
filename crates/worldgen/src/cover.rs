//! Что покрывает землю: леса, поля, луга, болота, голые скалы и застройка.
//! В игре по нему растут деревья (только в лесах, см. [`crate::trees`]).
//!
//! Правила как в умеренной полосе:
//! - вокруг поселений поля, нарезанные полосами-участками (у каждого
//!   поселения свой поворот полос), часть участков под паром; чем дальше
//!   от поселения, тем меньше полей;
//! - на плоских низинах у воды болота;
//! - на крутых склонах и вершинах гор голые скалы;
//! - остальное лес с полянами-лугами; в холмах и горах леса больше.

use crate::hydro::Hydro;
use crate::noise::{hash2, mix};
use crate::relief::{Landform, fbm};
use crate::settlements::{Settlement, SettlementKind, distance_field};
use crate::terrain::{GRID_STEP, TerrainData};

/// Покрытие земли в точке сетки высот.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Cover {
    Forest,
    Meadow,
    /// Поле с посевами.
    Field,
    /// Вспаханное или под паром.
    Fallow,
    Swamp,
    Rock,
    /// Застройка поселения.
    Built,
}

impl Cover {
    pub const ALL: [Cover; 7] = [
        Cover::Forest,
        Cover::Meadow,
        Cover::Field,
        Cover::Fallow,
        Cover::Swamp,
        Cover::Rock,
        Cover::Built,
    ];

    pub fn from_u8(c: u8) -> Option<Self> {
        Self::ALL.get(c as usize).copied()
    }
}

/// Как далеко от края поселения тянутся поля, м.
fn field_reach(k: SettlementKind) -> f32 {
    match k {
        SettlementKind::City => 1400.0,
        SettlementKind::Town => 1100.0,
        SettlementKind::Village => 800.0,
        SettlementKind::Hamlet => 350.0,
    }
}

/// Размер участка поля вдоль и поперёк полосы, м.
const PARCEL: (f32, f32) = (260.0, 110.0);
/// Уклон, выше которого не пашут.
const FIELD_SLOPE: f32 = 0.08;
/// Уклон, выше которого голая скала.
const ROCK_SLOPE: f32 = 0.55;
/// Высота над самым низким местом, выше которой голые вершины, м.
const ROCK_HEIGHT: f32 = 300.0;

/// Покрытие для каждой точки сетки высот (как `terrain.heights`).
pub fn land_cover(
    seed: u64,
    terrain: &TerrainData,
    hydro: &Hydro,
    landforms: &[Landform],
    towns: &[Settlement],
) -> Vec<Cover> {
    let n = terrain.points as usize;
    let origin = -((n - 1) as f32) * GRID_STEP / 2.0;
    let h = |i: usize| terrain.heights[i] as f32 / 100.0;
    let lo = *terrain.heights.iter().min().unwrap_or(&0) as f32 / 100.0;
    let to_water = distance_field(n, |i| hydro.is_water(i));
    let slope: Vec<f32> = (0..n * n)
        .map(|i| {
            let (gx, gz) = (i % n, i / n);
            let (xa, xb) = (gx.saturating_sub(1), (gx + 1).min(n - 1));
            let (za, zb) = (gz.saturating_sub(1), (gz + 1).min(n - 1));
            let sx = (h(gz * n + xb) - h(gz * n + xa)) / ((xb - xa).max(1) as f32 * GRID_STEP);
            let sz = (h(zb * n + gx) - h(za * n + gx)) / ((zb - za).max(1) as f32 * GRID_STEP);
            (sx * sx + sz * sz).sqrt()
        })
        .collect();
    // Уклон, сглаженный по округе ~80 м: поля и болота не рвутся на пятна
    // из-за мелких кочек.
    let smooth = box_mean(&box_mean(&slope, n, 5, true), n, 5, false);
    // Поворот полос у каждого поселения.
    let angle: Vec<(f32, f32)> = (0..towns.len())
        .map(|k| {
            let a = (mix(seed ^ 0xF1E1D ^ k as u64) % 3600) as f32 / 3600.0 * std::f32::consts::PI;
            (a.cos(), a.sin())
        })
        .collect();

    (0..n * n)
        .map(|i| {
            let (gx, gz) = (i % n, i / n);
            let (x, z) = (
                origin + gx as f32 * GRID_STEP,
                origin + gz as f32 * GRID_STEP,
            );
            // Под озером покрытие не важно: вода рисуется своим слоем.
            if hydro.lake_of[i] != 0 {
                return Cover::Meadow;
            }
            let slope = slope[i];
            let smooth = smooth[i];
            let rel = h(i) - lo;
            if slope > ROCK_SLOPE || (landforms[i] == Landform::Mountains && rel > ROCK_HEIGHT) {
                return Cover::Rock;
            }
            // Ближайшее поселение: насколько глубоко мы в его полях.
            let ragged = fbm(mix(seed ^ 0xB0B), x as f64, z as f64, 120.0, 2, 0.5) as f32;
            let mut near: Option<(usize, f32)> = None;
            for (k, s) in towns.iter().enumerate() {
                let d = ((s.x - x).powi(2) + (s.z - z).powi(2)).sqrt();
                if d < s.radius * (0.85 + 0.25 * ragged) {
                    return Cover::Built;
                }
                let depth = (d - s.radius) / field_reach(s.kind);
                if depth < 1.0 && near.is_none_or(|(_, b)| depth < b) {
                    near = Some((k, depth));
                }
            }
            let wet = fbm(mix(seed ^ 0x5A4D), x as f64, z as f64, 300.0, 3, 0.5) as f32;
            if smooth < 0.02 && to_water[i] * GRID_STEP < 70.0 && wet > 0.05 {
                return Cover::Swamp;
            }
            if let Some((k, depth)) = near
                && smooth < FIELD_SLOPE
            {
                let (c, s) = angle[k];
                let (u, v) = (x * c + z * s, -x * s + z * c);
                let (pu, pv) = ((u / PARCEL.0).floor() as i64, (v / PARCEL.1).floor() as i64);
                let roll = (hash2(seed ^ 0xF1E1D ^ k as u64, pu, pv) % 1000) as f32 / 1000.0;
                // Ближе к селу почти всё распахано, к краю всё меньше.
                if roll < 0.92 - 0.75 * depth {
                    return if roll < 0.3 - 0.2 * depth {
                        Cover::Fallow
                    } else {
                        Cover::Field
                    };
                }
                if roll < 0.97 - 0.5 * depth {
                    return Cover::Meadow;
                }
            }
            // Лес: в холмах и горах больше.
            let woods = fbm(mix(seed ^ 0x700D), x as f64, z as f64, 700.0, 4, 0.5) as f32;
            let need = match landforms[i] {
                Landform::Plain => 0.0,
                Landform::Hills => -0.15,
                Landform::Uplands => -0.25,
                Landform::Mountains => -0.3,
            };
            if woods > need {
                Cover::Forest
            } else {
                Cover::Meadow
            }
        })
        .collect()
}

/// Среднее по отрезку ±`r` точек вдоль строк (`rows`) или столбцов.
fn box_mean(v: &[f32], n: usize, r: usize, rows: bool) -> Vec<f32> {
    let at = |line: usize, k: usize| if rows { line * n + k } else { k * n + line };
    let mut out = vec![0.0; v.len()];
    for line in 0..n {
        let mut acc = vec![0.0f64; n + 1];
        for k in 0..n {
            acc[k + 1] = acc[k] + v[at(line, k)] as f64;
        }
        for k in 0..n {
            let (a, b) = (k.saturating_sub(r), (k + r + 1).min(n));
            out[at(line, k)] = ((acc[b] - acc[a]) / (b - a) as f64) as f32;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hydro::generate_hydro;
    use crate::relief::{ReliefSettings, generate_varied};
    use crate::settlements::place_settlements;

    /// На большой карте есть все виды покрытия, лес занимает заметную, но не
    /// всю площадь, поля есть у поселений.
    #[test]
    fn cover_on_big_map() {
        let v = generate_varied(&ReliefSettings::new(42, 8192));
        let (hy, t) = generate_hydro(&v.terrain);
        let towns = place_settlements(42, &t, &hy, &v.landforms);
        let c = land_cover(42, &t, &hy, &v.landforms, &towns);
        let share = |k: Cover| c.iter().filter(|&&x| x == k).count() as f32 / c.len() as f32;
        for k in Cover::ALL {
            assert!(share(k) > 0.001, "{k:?}: {}", share(k));
        }
        let forest = share(Cover::Forest);
        assert!((0.2..0.7).contains(&forest), "лес {forest}");
        assert!(share(Cover::Field) + share(Cover::Fallow) > 0.05);
    }
}
