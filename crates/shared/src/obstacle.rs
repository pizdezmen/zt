//! Что стоит на прямом пути между двумя точками: земля, дома, стволы
//! деревьев, мосты, машины.
//!
//! Одна проверка на всех: пуля у клиента, прицел у клиента и проверка
//! попадания на сервере. Поэтому клиент и сервер видят одни и те же стены.
//!
//! Дома проверяются по плану мира, а не по физике: в физике дома есть только
//! рядом с персонажами (см. [`crate::houses`]), а пуля летит дальше. У
//! клиента и сервера рядом с дальним домом разные персонажи (у сервера там
//! могут стоять зомби), так что по физике они видели бы разное. Стволы
//! деревьев так же: считаются по зерну вдоль пути. Мосты в физике все.

use avian3d::prelude::*;
use bevy::ecs::system::SystemParam;
use bevy::platform::collections::HashSet;
use bevy::prelude::*;

use crate::houses::{HouseBodies, house_blocks, house_transform};
use crate::physics::{CHUNK_SIZE, GameLayer, TRUNK_DIG, chunk_of, chunk_trees};
use crate::terrain::{Plan, Terrain, TerrainData};
use worldgen::plan::PlanHouse;

/// Запас к радиусу дома: свес крыши и пандус у входа, м.
const HOUSE_MARGIN: f32 = 8.0;

/// Всё, что нужно для проверки. Брать в систему параметром.
#[derive(SystemParam)]
pub struct Obstacles<'w, 's> {
    terrain: Option<Res<'w, Terrain>>,
    plan: Option<Res<'w, Plan>>,
    houses: Res<'w, HouseBodies>,
    spatial: SpatialQuery<'w, 's>,
}

impl Obstacles<'_, '_> {
    /// Первое препятствие на отрезке `a`–`b`: доля пути от `a` (0..1).
    pub fn first_hit(&self, a: Vec3, b: Vec3) -> Option<f32> {
        let len = a.distance(b);
        if len < 1e-6 {
            return None;
        }
        let mut best: Option<f32> = None;
        let mut take = |k: f32| best = Some(best.map_or(k, |b: f32| b.min(k)));

        if let Some(terrain) = self.terrain.as_deref()
            && let Some(k) = terrain_hit(a, b, |x, z| terrain.height(x, z))
        {
            take(k);
        }
        if let (Some(terrain), Some(plan), Some(grid)) =
            (self.terrain.as_deref(), self.plan.as_deref(), self.houses.grid())
        {
            let mut near = HashSet::new();
            let steps = (len / 32.0).ceil().max(1.0) as usize;
            for i in 0..=steps {
                let p = a.lerp(b, i as f32 / steps as f32);
                grid.near(p.x, p.z, 32.0, &mut near);
            }
            for i in near {
                let house = &plan.houses[i as usize];
                let (cx, cz) = house.center();
                if segment_xz_distance(a, b, Vec2::new(cx, cz)) > house.radius() + HOUSE_MARGIN {
                    continue;
                }
                if let Some(k) = segment_hits_house(house, terrain, a, b) {
                    take(k);
                }
            }
        }
        if let (Some(terrain), Some(plan)) = (self.terrain.as_deref(), self.plan.as_deref())
            && !plan.cover.is_empty()
        {
            // Куски физики, над которыми идёт отрезок (с запасом на радиус ствола).
            let mut chunks = HashSet::new();
            let steps = (len / (CHUNK_SIZE / 4.0)).ceil().max(1.0) as usize;
            for i in 0..=steps {
                let p = a.lerp(b, i as f32 / steps as f32);
                for (dx, dz) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                    chunks.insert(chunk_of(p.x + dx, p.z + dz));
                }
            }
            for chunk in chunks {
                for t in chunk_trees(terrain, plan, chunk) {
                    let bottom = t.y - TRUNK_DIG;
                    let top = t.y + t.trunk_height();
                    if let Some(k) = segment_hits_trunk(a, b, Vec2::new(t.x, t.z), t.trunk_radius(), bottom, top) {
                        take(k);
                    }
                }
            }
        }
        // Остальное в физике: машины и мосты (и загруженные куски земли и дома).
        if let Ok(dir) = Dir3::new(b - a) {
            let filter = SpatialQueryFilter::from_mask(GameLayer::World);
            if let Some(hit) = self.spatial.cast_ray(a, dir, len, true, &filter) {
                take(hit.distance / len);
            }
        }
        best
    }
}

/// Где отрезок входит в дом (стены, пол, крыша, фундамент, пандус): доля
/// пути от `a`. Те же блоки, что у дома в физике.
pub fn segment_hits_house(house: &PlanHouse, terrain: &TerrainData, a: Vec3, b: Vec3) -> Option<f32> {
    let tf = house_transform(house);
    let inv = tf.rotation.inverse();
    let (la, lb) = (inv * (a - tf.translation), inv * (b - tf.translation));
    house_blocks(house, terrain)
        .iter()
        .filter_map(|block| segment_hits_box(la, lb, block.center, block.half, block.rotation))
        .min_by(f32::total_cmp)
}

/// Где отрезок `a`–`b` входит в стоячий цилиндр (ствол): доля пути от `a`.
pub fn segment_hits_trunk(a: Vec3, b: Vec3, center: Vec2, radius: f32, bottom: f32, top: f32) -> Option<f32> {
    let d = b - a;
    let o = a.xz() - center;
    let v = d.xz();
    let (qa, qb, qc) = (v.dot(v), 2.0 * o.dot(v), o.dot(o) - radius * radius);
    let (t0, t1) = if qa < 1e-12 {
        if qc > 0.0 {
            return None;
        }
        (0.0, 1.0)
    } else {
        let disc = qb * qb - 4.0 * qa * qc;
        if disc < 0.0 {
            return None;
        }
        let r = disc.sqrt();
        ((-qb - r) / (2.0 * qa), (-qb + r) / (2.0 * qa))
    };
    // По высоте: где отрезок между низом и верхом ствола.
    let (h0, h1) = if d.y.abs() < 1e-9 {
        if a.y < bottom || a.y > top {
            return None;
        }
        (0.0, 1.0)
    } else {
        let (ta, tb) = ((bottom - a.y) / d.y, (top - a.y) / d.y);
        (ta.min(tb), ta.max(tb))
    };
    let lo = t0.max(h0).max(0.0);
    let hi = t1.min(h1).min(1.0);
    (lo <= hi).then_some(lo)
}

/// Где отрезок первый раз уходит под землю (шагами в метр, потом точнее).
pub fn terrain_hit(a: Vec3, b: Vec3, height: impl Fn(f32, f32) -> f32) -> Option<f32> {
    let steps = a.distance(b).ceil().max(1.0) as usize;
    let below = |k: f32| {
        let p = a.lerp(b, k);
        p.y < height(p.x, p.z)
    };
    let mut prev = 0.0;
    for i in 1..=steps {
        let k = i as f32 / steps as f32;
        if below(k) {
            let (mut lo, mut hi) = (prev, k);
            for _ in 0..8 {
                let mid = 0.5 * (lo + hi);
                if below(mid) {
                    hi = mid;
                } else {
                    lo = mid;
                }
            }
            return Some(hi);
        }
        prev = k;
    }
    None
}

/// Расстояние по горизонтали от точки до отрезка.
fn segment_xz_distance(a: Vec3, b: Vec3, p: Vec2) -> f32 {
    let (a, b) = (a.xz(), b.xz());
    let d = b - a;
    let k = if d.length_squared() < 1e-12 {
        0.0
    } else {
        ((p - a).dot(d) / d.length_squared()).clamp(0.0, 1.0)
    };
    (a + d * k).distance(p)
}

/// Где отрезок `a`–`b` входит в повёрнутый ящик: доля пути от `a`.
pub fn segment_hits_box(a: Vec3, b: Vec3, center: Vec3, half: Vec3, rotation: Quat) -> Option<f32> {
    let inv = rotation.inverse();
    let (a, b) = (inv * (a - center), inv * (b - center));
    let d = b - a;
    let (mut t0, mut t1) = (0.0f32, 1.0f32);
    for axis in 0..3 {
        let (o, v, h) = (a[axis], d[axis], half[axis]);
        if v.abs() < 1e-9 {
            if o < -h || o > h {
                return None;
            }
            continue;
        }
        let (ta, tb) = ((-h - o) / v, (h - o) / v);
        t0 = t0.max(ta.min(tb));
        t1 = t1.min(ta.max(tb));
        if t0 > t1 {
            return None;
        }
    }
    Some(t0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn box_hit() {
        let half = Vec3::new(1.0, 1.0, 1.0);
        // Прямо в бок ящика в 5 м.
        let k = segment_hits_box(Vec3::ZERO, Vec3::new(10.0, 0.0, 0.0), Vec3::X * 5.0, half, Quat::IDENTITY)
            .unwrap();
        assert!((k - 0.4).abs() < 1e-5);
        // Мимо.
        assert!(
            segment_hits_box(Vec3::ZERO, Vec3::new(10.0, 3.0, 0.0), Vec3::X * 5.0, half, Quat::IDENTITY)
                .is_none()
        );
        // Не долетает.
        assert!(
            segment_hits_box(Vec3::ZERO, Vec3::new(3.0, 0.0, 0.0), Vec3::X * 5.0, half, Quat::IDENTITY)
                .is_none()
        );
        // Ящик повёрнут на 45°: угол ближе к началу.
        let k = segment_hits_box(
            Vec3::ZERO,
            Vec3::new(10.0, 0.0, 0.0),
            Vec3::X * 5.0,
            half,
            Quat::from_rotation_y(core::f32::consts::FRAC_PI_4),
        )
        .unwrap();
        assert!((k * 10.0 - (5.0 - 2f32.sqrt())).abs() < 1e-4);
    }

    /// Дом по плану останавливает отрезок там же, где коллайдер дома в физике.
    #[test]
    fn house_hit_matches_collider() {
        use crate::houses::house_collider;
        let (terrain, plan) = worldgen::plan::build_world(42, 4096);
        let mut checked = 0;
        for house in plan.houses.iter().take(50) {
            let blocks = house_blocks(house, &terrain);
            let tf = house_transform(house);
            let collider = house_collider(&blocks);
            let (cx, cz) = house.center();
            let target = Vec3::new(cx, house.floor + 1.5, cz);
            for angle in [0.3f32, 1.9, 4.0] {
                let from = target + Vec3::new(angle.cos(), 0.0, angle.sin()) * 40.0;
                let k = segment_hits_house(house, &terrain, from, target);
                let dir = (target - from).normalize();
                let ray = collider.cast_ray(tf.translation, tf.rotation, from, dir, 40.0, true);
                match (k, ray) {
                    (Some(k), Some((d, _))) => {
                        assert!((k * 40.0 - d).abs() < 1e-2, "план {}, физика {d}", k * 40.0);
                        checked += 1;
                    }
                    (None, None) => {}
                    other => panic!("план и физика не сошлись: {other:?}"),
                }
            }
        }
        assert!(checked > 20, "проверено {checked}");
    }

    #[test]
    fn trunk_hit() {
        let c = Vec2::new(5.0, 0.0);
        let k = segment_hits_trunk(Vec3::new(0.0, 1.0, 0.0), Vec3::new(10.0, 1.0, 0.0), c, 0.5, 0.0, 8.0).unwrap();
        assert!((k * 10.0 - 4.5).abs() < 1e-4, "{k}");
        // Над стволом.
        assert!(segment_hits_trunk(Vec3::new(0.0, 9.0, 0.0), Vec3::new(10.0, 9.0, 0.0), c, 0.5, 0.0, 8.0).is_none());
        // Мимо сбоку.
        assert!(segment_hits_trunk(Vec3::new(0.0, 1.0, 1.0), Vec3::new(10.0, 1.0, 1.0), c, 0.5, 0.0, 8.0).is_none());
    }

    #[test]
    fn ground_hit() {
        // Земля поднимается: на x = 7 высота 0,7.
        let k = terrain_hit(Vec3::new(0.0, 0.5, 0.0), Vec3::new(10.0, 0.5, 0.0), |x, _| x * 0.1).unwrap();
        assert!((k * 10.0 - 5.0).abs() < 0.01, "{k}");
        assert!(terrain_hit(Vec3::new(0.0, 2.0, 0.0), Vec3::new(10.0, 2.0, 0.0), |x, _| x * 0.1).is_none());
    }
}
