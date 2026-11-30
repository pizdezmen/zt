//! Деревья в лесах.
//!
//! Деревьев сотни тысяч, поэтому они нигде не хранятся: где стоит каждое,
//! считается по зерну мира кусками, когда кусок нужен (сервер для физики
//! рядом с персонажами, клиент для картинки вокруг камеры). Сервер и клиент
//! считают одинаково и получают одни и те же деревья.
//!
//! Земля поделена на клетки [`TREE_CELL`] м. В каждой клетке леса может
//! стоять одно дерево в случайном месте клетки. Дерево принадлежит ровно
//! одной клетке, поэтому кусок любого размера, кратного клетке, получает
//! свои деревья без повторов. Не растут: вне леса ([`Cover::Forest`]), в
//! воде и у самого берега, на дорогах и у их обочин, у домов и мостов.

use crate::cover::Cover;
use crate::index::PlanIndex;
use crate::noise::{hash2, mix, value_noise};
use crate::plan::WorldPlan;
use crate::terrain::{GRID_STEP, TerrainData};

/// Сторона клетки, м. Куски, которыми спрашивают деревья, кратны ей.
pub const TREE_CELL: f32 = 4.0;
/// Доля клеток сплошного леса, где стоит дерево (в среднем одно дерево на
/// 16 / 0,5 = 32 м²).
const DENSITY: f32 = 0.5;
/// Дерево не ближе этого к краю дороги, м.
const ROAD_GAP: f32 = 1.5;
/// И к стене дома, м.
const HOUSE_GAP: f32 = 3.0;
/// Дерево не там, где вода ниже земли меньше чем на столько, м.
const SHORE_GAP: f32 = 0.3;
/// Место в клетке: не ближе этого к краю клетки, м (между стволами соседних
/// клеток остаётся проход).
const CELL_MARGIN: f32 = 0.6;

/// Вид дерева.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TreeKind {
    /// Ель: конус хвои почти от земли.
    Spruce,
    /// Лиственное: ствол и крона шапкой.
    Broadleaf,
}

/// Дерево: где стоит и какое.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tree {
    pub x: f32,
    pub z: f32,
    /// Земля под стволом, м.
    pub y: f32,
    pub kind: TreeKind,
    /// Во сколько раз больше обычного (0,75..1,3).
    pub scale: f32,
    /// Поворот вокруг вертикали, рад.
    pub yaw: f32,
}

/// Размеры обычного дерева вида (при `scale` = 1), м.
#[derive(Clone, Copy, Debug)]
pub struct TreeShape {
    /// Высота до макушки.
    pub height: f32,
    /// Радиус ствола у земли.
    pub trunk_radius: f32,
    /// Высота, где начинается крона.
    pub crown_bottom: f32,
    /// Радиус кроны в самом широком месте.
    pub crown_radius: f32,
}

impl TreeKind {
    pub fn shape(self) -> TreeShape {
        match self {
            TreeKind::Spruce => TreeShape {
                height: 12.0,
                trunk_radius: 0.22,
                crown_bottom: 1.6,
                crown_radius: 2.3,
            },
            TreeKind::Broadleaf => TreeShape {
                height: 10.0,
                trunk_radius: 0.26,
                crown_bottom: 3.8,
                crown_radius: 3.0,
            },
        }
    }
}

impl Tree {
    /// Радиус ствола, м: в него упираются люди, зомби, машины и пули.
    pub fn trunk_radius(&self) -> f32 {
        self.kind.shape().trunk_radius * self.scale
    }

    /// Высота ствола для столкновений, м (выше только крона, сквозь неё
    /// пуля пролетает).
    pub fn trunk_height(&self) -> f32 {
        self.kind.shape().height * self.scale * 0.8
    }
}

/// Насколько точка в лесу: доля леса в четырёх точках сетки высот вокруг,
/// плавно между ними (0..1). На краю леса деревья редеют.
fn forest_share(plan: &WorldPlan, terrain: &TerrainData, x: f32, z: f32) -> f32 {
    let n = terrain.points as i64;
    let origin = -((n - 1) as f32) * GRID_STEP / 2.0;
    let gx = (x - origin) / GRID_STEP;
    let gz = (z - origin) / GRID_STEP;
    let (ix, iz) = (gx.floor() as i64, gz.floor() as i64);
    let (fx, fz) = (gx - ix as f32, gz - iz as f32);
    let f = |dx: i64, dz: i64| -> f32 {
        let (x, z) = (ix + dx, iz + dz);
        if x < 0 || z < 0 || x >= n || z >= n {
            return 0.0;
        }
        (plan.cover_at((z * n + x) as usize) == Some(Cover::Forest)) as u8 as f32
    };
    let a = f(0, 0) + (f(1, 0) - f(0, 0)) * fx;
    let b = f(0, 1) + (f(1, 1) - f(0, 1)) * fx;
    a + (b - a) * fz
}

/// Деревья в квадрате от (`x0`, `z0`) со стороной `size` м (углы и сторона
/// кратны [`TREE_CELL`]). Порядок всегда один и тот же.
pub fn trees_in(
    terrain: &TerrainData,
    plan: &WorldPlan,
    index: &PlanIndex,
    x0: f32,
    z0: f32,
    size: f32,
) -> Vec<Tree> {
    let mut out = Vec::new();
    if plan.cover.is_empty() {
        return out;
    }
    let seed = mix(terrain.settings.seed ^ 0x7EE5_7EE5);
    let half = terrain.half_size();
    let cells = (size / TREE_CELL).round() as i64;
    let (cx0, cz0) = (
        (x0 / TREE_CELL).round() as i64,
        (z0 / TREE_CELL).round() as i64,
    );
    for cz in cz0..cz0 + cells {
        for cx in cx0..cx0 + cells {
            let h = hash2(seed, cx, cz);
            let unit = |shift: u32| ((h >> shift) & 0xFFFF) as f32 / 65535.0;
            let span = TREE_CELL - 2.0 * CELL_MARGIN;
            let x = cx as f32 * TREE_CELL + CELL_MARGIN + span * unit(0);
            let z = cz as f32 * TREE_CELL + CELL_MARGIN + span * unit(16);
            if x.abs() >= half - 1.0 || z.abs() >= half - 1.0 {
                continue;
            }
            let share = forest_share(plan, terrain, x, z);
            if unit(32) >= DENSITY * share {
                continue;
            }
            let y = terrain.height(x, z);
            if index
                .water_level(plan, x, z)
                .is_some_and(|l| l > y - SHORE_GAP)
                || index.near_road(plan, x, z, ROAD_GAP)
                || index.near_house(plan, x, z, HOUSE_GAP)
                || index.bridges_near(plan, x, z).any(|b| b.locate(x, z).1 < b.width / 2.0 + ROAD_GAP)
            {
                continue;
            }
            // Ели и лиственные рощами, с примесью.
            let grove = value_noise(seed ^ 0x9A0E, x / 180.0, z / 180.0);
            let mut spruce = grove > -0.1;
            if (h >> 48) % 100 < 15 {
                spruce = !spruce;
            }
            let r = hash2(seed ^ 0x5CA1E, cx, cz);
            out.push(Tree {
                x,
                z,
                y,
                kind: if spruce { TreeKind::Spruce } else { TreeKind::Broadleaf },
                scale: 0.75 + 0.55 * ((r & 0xFFFF) as f32 / 65535.0),
                yaw: ((r >> 16) & 0xFFFF) as f32 / 65535.0 * std::f32::consts::TAU,
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::build_world;

    /// В лесу деревья есть, одинаковые при каждом счёте, не на дорогах и не
    /// в воде; куски разного размера дают те же деревья.
    #[test]
    fn trees_grow_in_forests() {
        let (terrain, plan) = build_world(42, 4096);
        let index = PlanIndex::new(&plan, terrain.points);
        let mut total = 0;
        let mut checked_split = false;
        for k in -8..8 {
            for j in -8..8 {
                let (x0, z0) = (k as f32 * 256.0, j as f32 * 256.0);
                let trees = trees_in(&terrain, &plan, &index, x0, z0, 256.0);
                assert_eq!(trees, trees_in(&terrain, &plan, &index, x0, z0, 256.0));
                for t in &trees {
                    assert!(!index.near_road(&plan, t.x, t.z, 1.0));
                    assert!(index.water_level(&plan, t.x, t.z).is_none_or(|l| l <= t.y));
                }
                if !checked_split && trees.len() > 50 {
                    // Тот же квадрат четырьмя кусками.
                    let mut parts = Vec::new();
                    for (a, b) in [(0.0, 0.0), (128.0, 0.0), (0.0, 128.0), (128.0, 128.0)] {
                        parts.extend(trees_in(&terrain, &plan, &index, x0 + a, z0 + b, 128.0));
                    }
                    assert_eq!(parts.len(), trees.len());
                    checked_split = true;
                }
                total += trees.len();
            }
        }
        assert!(checked_split);
        // 4 км², лес около 40 %: десятки тысяч деревьев.
        assert!(total > 10_000, "деревьев {total}");
    }
}
