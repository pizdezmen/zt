//! Мосты: где дорога переходит реку, над водой идёт прямой настил от
//! берега до берега, с бортиками по краям и опорами в русле.
//!
//! [`find_bridges`] ищет места при создании мира (мосты хранятся в плане),
//! [`bridge_blocks`] даёт коробки моста: по ним сервер и клиент строят
//! физику, а клиент ещё и рисует, так что картинка совпадает с тем, по чему
//! едешь.

use glam::{Quat, Vec3};

use crate::index::{PlanIndex, project};
use crate::plan::{PlanBridge, WorldPlan};
use crate::terrain::TerrainData;

/// Настил выше воды хотя бы на столько, м: концы моста там, где берег
/// поднимается на эту высоту над водой.
const CLEARANCE: f32 = 0.6;
/// Дальше этого от воды конец моста не ищется, м.
const MAX_APPROACH: f32 = 30.0;
/// Конец моста хотя бы на столько от края воды, м.
const MIN_APPROACH: f32 = 1.5;
/// Шаг проверки вдоль дороги, м.
const STEP: f32 = 0.5;
/// Две полосы воды ближе этого (по дороге) = один мост, м.
const JOIN: f32 = 4.0;
/// Мосты, чьи середины ближе этого, считаются одним (дороги идут вместе), м.
const SAME_BRIDGE: f32 = 8.0;
/// Настил шире дороги на столько, м.
const EXTRA_WIDTH: f32 = 1.0;

/// Толщина настила, м.
pub const DECK_THICKNESS: f32 = 0.4;
/// Высота и толщина бортика, м.
pub const RAIL_HEIGHT: f32 = 0.8;
pub const RAIL_THICKNESS: f32 = 0.25;
/// Опоры не реже этого, м пролёта; толщина опоры вдоль моста, м.
const PIER_SPACING: f32 = 9.0;
const PIER_THICKNESS: f32 = 0.8;
/// Опора уходит в дно на столько, м.
const PIER_DIG: f32 = 0.5;

/// Из чего коробка моста.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BridgePart {
    Deck,
    Rail,
    Pier,
}

/// Коробка моста в мире.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BridgeBlock {
    pub part: BridgePart,
    pub center: Vec3,
    pub half: Vec3,
    pub rotation: Quat,
}

/// Точка ломаной на расстоянии `s` от начала.
fn at(points: &[(f32, f32)], cum: &[f32], s: f32) -> (f32, f32) {
    let k = cum.partition_point(|&c| c <= s).clamp(1, points.len() - 1) - 1;
    let len = cum[k + 1] - cum[k];
    let t = if len > 1e-6 { ((s - cum[k]) / len).clamp(0.0, 1.0) } else { 0.0 };
    let (a, b) = (points[k], points[k + 1]);
    (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
}

/// Мосты везде, где дорога (или улица) идёт над водой реки.
pub fn find_bridges(terrain: &TerrainData, plan: &WorldPlan, index: &PlanIndex) -> Vec<PlanBridge> {
    let mut out: Vec<PlanBridge> = Vec::new();
    for road in &plan.roads {
        if road.points.len() < 2 {
            continue;
        }
        let mut cum = vec![0.0f32];
        for w in road.points.windows(2) {
            let d = ((w[1].0 - w[0].0).powi(2) + (w[1].1 - w[0].1).powi(2)).sqrt();
            cum.push(cum.last().unwrap() + d);
        }
        let total = *cum.last().unwrap();
        let wet = |s: f32| -> Option<f32> {
            let (x, z) = at(&road.points, &cum, s);
            index
                .river_level(plan, x, z)
                .filter(|&l| terrain.height(x, z) < l)
        };
        // Полосы воды вдоль дороги: (начало, конец, уровень).
        let mut runs: Vec<(f32, f32, f32)> = Vec::new();
        let mut s = 0.0;
        while s <= total {
            if let Some(level) = wet(s) {
                match runs.last_mut() {
                    Some(r) if s - r.1 <= JOIN => {
                        r.1 = s;
                        r.2 = r.2.max(level);
                    }
                    _ => runs.push((s, s, level)),
                }
            }
            s += STEP;
        }
        for (s0, s1, level) in runs {
            // Концы: на сухом берегу, поднявшемся над водой.
            let dry = |s: f32| {
                let (x, z) = at(&road.points, &cum, s);
                terrain.height(x, z) >= level + CLEARANCE
            };
            let mut a = s0 - MIN_APPROACH;
            while a > s0 - MAX_APPROACH && a > 0.0 && !dry(a) {
                a -= STEP;
            }
            let mut b = s1 + MIN_APPROACH;
            while b < s1 + MAX_APPROACH && b < total && !dry(b) {
                b += STEP;
            }
            let (a, b) = (a.max(0.0), b.min(total));
            let (ax, az) = at(&road.points, &cum, a);
            let (bx, bz) = at(&road.points, &cum, b);
            let (ay, by) = (terrain.height(ax, az), terrain.height(bx, bz));
            // Берег не поднялся (дорога кончилась у воды): настил всё равно
            // над водой, концы приподняты.
            let (ay, by) = (ay.max(level + CLEARANCE), by.max(level + CLEARANCE));
            let mid = ((ax + bx) / 2.0, (az + bz) / 2.0);
            if out.iter().any(|o| {
                let m = ((o.a.0 + o.b.0) / 2.0, (o.a.2 + o.b.2) / 2.0);
                (m.0 - mid.0).powi(2) + (m.1 - mid.1).powi(2) < SAME_BRIDGE * SAME_BRIDGE
            }) {
                continue;
            }
            out.push(PlanBridge {
                a: (ax, ay, az),
                b: (bx, by, bz),
                width: road.kind.width() + EXTRA_WIDTH,
                water: level,
            });
        }
    }
    out
}

impl PlanBridge {
    /// Длина настила по горизонтали, м.
    pub fn span(&self) -> f32 {
        ((self.b.0 - self.a.0).powi(2) + (self.b.2 - self.a.2).powi(2)).sqrt()
    }

    /// Расстояние по горизонтали от точки до оси моста и доля пути вдоль него.
    pub fn locate(&self, x: f32, z: f32) -> (f32, f32) {
        project((x, z), (self.a.0, self.a.2), (self.b.0, self.b.2))
    }

    /// Верх настила над точкой, если точка над настилом.
    pub fn deck_top(&self, x: f32, z: f32) -> Option<f32> {
        let (t, d) = self.locate(x, z);
        (d <= self.width / 2.0 && t > 0.0 && t < 1.0).then(|| self.a.1 + (self.b.1 - self.a.1) * t)
    }
}

/// Коробки моста: настил, два бортика и опоры в русле до дна.
pub fn bridge_blocks(bridge: &PlanBridge, terrain: &TerrainData) -> Vec<BridgeBlock> {
    let a = Vec3::new(bridge.a.0, bridge.a.1, bridge.a.2);
    let b = Vec3::new(bridge.b.0, bridge.b.1, bridge.b.2);
    let d = b - a;
    let horizontal = (d.x * d.x + d.z * d.z).sqrt().max(1e-3);
    let length = d.length().max(1e-3);
    // Ось z моста от a к b, x поперёк (горизонтально), y вверх от настила.
    let rotation = Quat::from_rotation_y(d.x.atan2(d.z)) * Quat::from_rotation_x(-d.y.atan2(horizontal));
    let up = rotation * Vec3::Y;
    let mid = (a + b) / 2.0;
    let half_w = bridge.width / 2.0;
    let mut out = vec![BridgeBlock {
        part: BridgePart::Deck,
        center: mid - up * (DECK_THICKNESS / 2.0),
        half: Vec3::new(half_w, DECK_THICKNESS / 2.0, length / 2.0),
        rotation,
    }];
    for side in [-1.0, 1.0] {
        let x = side * (half_w - RAIL_THICKNESS / 2.0);
        out.push(BridgeBlock {
            part: BridgePart::Rail,
            center: mid + rotation * Vec3::new(x, RAIL_HEIGHT / 2.0, 0.0),
            half: Vec3::new(RAIL_THICKNESS / 2.0, RAIL_HEIGHT / 2.0, length / 2.0),
            rotation,
        });
    }
    // Опоры: поровну по пролёту, только там, где под настилом не земля вплотную.
    let piers = (horizontal / PIER_SPACING).floor() as i32;
    let yaw = Quat::from_rotation_y(d.x.atan2(d.z));
    for i in 1..=piers {
        let t = i as f32 / (piers + 1) as f32;
        let p = a + d * t;
        let bottom = terrain.height(p.x, p.z) - PIER_DIG;
        let top = p.y - DECK_THICKNESS;
        if top - bottom < PIER_DIG + 0.3 {
            continue;
        }
        out.push(BridgeBlock {
            part: BridgePart::Pier,
            center: Vec3::new(p.x, (top + bottom) / 2.0, p.z),
            half: Vec3::new(half_w - 0.5, (top - bottom) / 2.0, PIER_THICKNESS / 2.0),
            rotation: yaw,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::build_world;

    /// Мосты есть, концы на берегу выше воды, середина над водой.
    #[test]
    fn bridges_over_rivers() {
        let (terrain, plan) = build_world(42, 4096);
        assert!(!plan.bridges.is_empty(), "нет мостов");
        for br in &plan.bridges {
            assert!(br.a.1 >= br.water + CLEARANCE - 1e-3 && br.b.1 >= br.water + CLEARANCE - 1e-3, "{br:?}");
            assert!(br.span() > 2.0 && br.span() < 2.0 * MAX_APPROACH + 60.0, "{br:?}");
            let blocks = bridge_blocks(br, &terrain);
            let deck = blocks[0];
            // Верх настила посередине там, где ждём.
            let top = deck.center + deck.rotation * Vec3::Y * deck.half.y;
            let expect = (br.a.1 + br.b.1) / 2.0;
            assert!((top.y - expect).abs() < 1e-3, "{top} {expect}");
            let (mx, mz) = ((br.a.0 + br.b.0) / 2.0, (br.a.2 + br.b.2) / 2.0);
            assert!((br.deck_top(mx, mz).unwrap() - expect).abs() < 1e-3);
        }
    }
}
