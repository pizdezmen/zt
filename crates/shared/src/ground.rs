//! Где земля: под точкой или на луче. Одно место на всю игру, им пользуются
//! машина (колёса, углы кузова, куда высадить) и IK ног у клиента.
//!
//! Сначала спрашиваем физику: там куски земли, машины, позже полы построек.
//! Если куска земли в физике рядом ещё нет (он подгружается), ищем по самому
//! рельефу ([`Terrain`]): земля неизменяемая, она всегда известна целиком.
//!
//! Ходьба землю ищет не лучом, а всем объёмом тела (см. `movement`), но
//! правило то же: физика, а под рельеф не проваливаемся.

use avian3d::prelude::*;
use bevy::prelude::*;

use crate::terrain::Terrain;

/// Земля (или машина, позже пол постройки) на луче: расстояние от `origin`
/// и нормаль. Луч может идти в любую сторону. Сначала физика; если кусок земли
/// в физике ещё не появился, ищем по самому рельефу. Если нашлось и то, и
/// другое, берём ближнее.
pub fn ground_on_ray(
    spatial: &SpatialQuery,
    terrain: Option<&Terrain>,
    origin: Vec3,
    dir: Dir3,
    max: f32,
    filter: &SpatialQueryFilter,
) -> Option<(f32, Vec3)> {
    let hit = spatial
        .cast_ray(origin, dir, max, true, filter)
        .map(|h| (h.distance, h.normal));
    let terrain = terrain?;
    let below = |p: Vec3| p.y < terrain.height(p.x, p.z);
    // Рельеф: первая точка луча под землёй, уточнённая делением пополам.
    let steps = 8;
    let mut lo = 0.0;
    let mut found = None;
    if below(origin) {
        found = Some(0.0);
    } else {
        for i in 1..=steps {
            let t = max * i as f32 / steps as f32;
            if below(origin + *dir * t) {
                let mut hi = t;
                for _ in 0..8 {
                    let mid = (lo + hi) / 2.0;
                    if below(origin + *dir * mid) {
                        hi = mid;
                    } else {
                        lo = mid;
                    }
                }
                found = Some(hi);
                break;
            }
            lo = t;
        }
    }
    let from_terrain = found.map(|t| {
        let p = origin + *dir * t;
        (t, terrain.normal(p.x, p.z))
    });
    match (hit, from_terrain) {
        (Some(a), Some(b)) => Some(if a.0 <= b.0 { a } else { b }),
        (a, b) => a.or(b),
    }
}

/// Земля под точкой `p`: высота и нормаль. Луч в физику идёт вниз с высоты
/// `above` над точкой на глубину `depth`. Если физика ничего не нашла, берём
/// высоту рельефа прямо под точкой.
pub fn ground_below(
    spatial: &SpatialQuery,
    terrain: Option<&Terrain>,
    p: Vec3,
    above: f32,
    depth: f32,
    filter: &SpatialQueryFilter,
) -> Option<(f32, Vec3)> {
    let origin = Vec3::new(p.x, p.y + above, p.z);
    if let Some(hit) = spatial.cast_ray(origin, Dir3::NEG_Y, depth, true, filter) {
        return Some((origin.y - hit.distance, hit.normal));
    }
    let terrain = terrain?;
    Some((terrain.height(p.x, p.z), terrain.normal(p.x, p.z)))
}
