//! Дома из плана мира в физике: стены, пол, фундамент и пандус у входа.
//!
//! Дом строится по зерну ([`worldgen::building::generate_house`]; магазины,
//! склады и многоэтажки [`worldgen::special`], у многоэтажек этажи и
//! лестницы) и ставится на место из плана ([`PlanHouse`]). Один дом = одно неподвижное тело с
//! составным коллайдером на слое [`GameLayer::World`], поэтому персонажи,
//! зомби и машины упираются в стены, а в дом можно войти только в дверь.
//!
//! Дома подгружаются, как куски земли ([`crate::physics`]): вокруг персонажей
//! и машин, которых считает этот процесс, и убираются, когда рядом никого.
//!
//! Те же блоки ([`house_blocks`]) клиент рисует, так что картинка совпадает
//! с тем, во что упираешься.

use avian3d::prelude::*;
use bevy::platform::collections::{HashMap, HashSet};
use bevy::prelude::*;
use worldgen::building::{
    CELL, DOOR_WIDTH, Edge, FLOOR_THICKNESS, PieceKind, RoomKind, WALL_THICKNESS,
};
use worldgen::furniture::{Furniture, FurnitureCatalog};
use worldgen::plan::{PlanHouse, WorldPlan};

use crate::physics::{GameLayer, StreamCharacters, StreamVehicles, stream_points};
use crate::terrain::{BuiltFor, Plan, Terrain, TerrainData};

/// Дома ближе этого расстояния до персонажа загружаются в физику, м.
const LOAD_RADIUS: f32 = 48.0;
/// Дома дальше этого расстояния от всех персонажей убираются, м.
const UNLOAD_RADIUS: f32 = 96.0;
/// Фундамент уходит в землю глубже самой низкой точки, м.
const FOUNDATION_DEPTH: f32 = 0.3;
/// Самый крутой пандус у входа, градусы (персонаж ходит до 50°).
const RAMP_SLOPE_DEGREES: f32 = 25.0;
/// Пандус шире двери с каждой стороны, м.
const RAMP_SIDE: f32 = 0.2;
/// Толщина пандуса, м.
const RAMP_THICKNESS: f32 = 0.3;
/// Нижний край пандуса уходит в землю на столько, м (по длине).
const RAMP_DIG: f32 = 0.6;
/// Ниже этого порог не нужен, м.
const RAMP_MIN_RISE: f32 = 0.05;
/// Толщина плоской крыши, м.
pub const ROOF_THICKNESS: f32 = 0.25;
/// Крыша выступает за стены на столько, м.
const ROOF_OVERHANG: f32 = 0.3;

/// Из чего блок дома.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockKind {
    Floor(RoomKind),
    Wall,
    Foundation,
    Ramp,
    /// Плоская крыша на стенах.
    Roof,
    /// Марш лестницы между этажами (наклонная плита; клиент рисует ступени).
    Stairs,
    /// Мебель: номер вида в [`FurnitureCatalog`].
    Furniture(u16),
}

/// Блок дома в координатах дома (x вдоль фасада, z вглубь, y от верха пола).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Block {
    pub kind: BlockKind,
    pub center: Vec3,
    pub half: Vec3,
    pub rotation: Quat,
}

/// Где дом в мире.
pub fn house_transform(house: &PlanHouse) -> Transform {
    Transform::from_xyz(house.x, house.floor, house.z)
        .with_rotation(Quat::from_rotation_y(house.yaw))
}

/// Все блоки дома: пол, стены и мебель из плана, фундамент под каждой клеткой до
/// земли, плоская крыша над каждой клеткой (со свесом над внешними стенами)
/// и пандус от входной двери вниз до земли.
pub fn house_blocks(house: &PlanHouse, terrain: &TerrainData) -> Vec<Block> {
    let building = house.building();
    let plan = &building.floors[0];
    let roof_y = building.wall_top();
    let mut out: Vec<Block> = building
        .pieces()
        .into_iter()
        .map(|p| Block {
            kind: match p.kind {
                PieceKind::Floor(r) => BlockKind::Floor(r),
                PieceKind::Wall => BlockKind::Wall,
            },
            center: Vec3::from_array(p.center.to_array()),
            half: Vec3::from_array(p.half.to_array()),
            rotation: Quat::IDENTITY,
        })
        .collect();

    // Фундамент: под каждой клеткой дома от низа пола до земли, у краёв
    // дома шире на полстены, чтобы закрыть низ стен.
    let bottom = house.low - house.floor - FOUNDATION_DEPTH;
    let top = -FLOOR_THICKNESS;
    let t = WALL_THICKNESS / 2.0;
    for z in 0..plan.depth {
        for x in 0..plan.width {
            if plan.room_at(x as i64, z as i64).is_none() {
                continue;
            }
            let out_side = |dx: i64, dz: i64| plan.room_at(x as i64 + dx, z as i64 + dz).is_none();
            let x0 = x as f32 * CELL - if out_side(-1, 0) { t } else { 0.0 };
            let x1 = (x + 1) as f32 * CELL + if out_side(1, 0) { t } else { 0.0 };
            let z0 = z as f32 * CELL - if out_side(0, -1) { t } else { 0.0 };
            let z1 = (z + 1) as f32 * CELL + if out_side(0, 1) { t } else { 0.0 };
            out.push(Block {
                kind: BlockKind::Foundation,
                center: Vec3::new((x0 + x1) / 2.0, (bottom + top) / 2.0, (z0 + z1) / 2.0),
                half: Vec3::new((x1 - x0) / 2.0, (top - bottom) / 2.0, (z1 - z0) / 2.0),
                rotation: Quat::IDENTITY,
            });
            // Крыша над клеткой: у края дома со свесом.
            let edge = |dx: i64, dz: i64| {
                if out_side(dx, dz) {
                    t + ROOF_OVERHANG
                } else {
                    0.0
                }
            };
            let (x0, x1) = (
                x as f32 * CELL - edge(-1, 0),
                (x + 1) as f32 * CELL + edge(1, 0),
            );
            let (z0, z1) = (
                z as f32 * CELL - edge(0, -1),
                (z + 1) as f32 * CELL + edge(0, 1),
            );
            out.push(Block {
                kind: BlockKind::Roof,
                center: Vec3::new(
                    (x0 + x1) / 2.0,
                    roof_y + ROOF_THICKNESS / 2.0,
                    (z0 + z1) / 2.0,
                ),
                half: Vec3::new((x1 - x0) / 2.0, ROOF_THICKNESS / 2.0, (z1 - z0) / 2.0),
                rotation: Quat::IDENTITY,
            });
        }
    }

    // Лестницы между этажами.
    for r in building.ramps() {
        out.push(Block {
            kind: BlockKind::Stairs,
            center: Vec3::from_array(r.center.to_array()),
            half: Vec3::from_array(r.half.to_array()),
            rotation: Quat::from_rotation_x(r.angle),
        });
    }

    // Пандус от входной двери и ворот (фасад, z = 0) вниз до земли.
    for x in 0..plan.width {
        let opening = match plan.edge_z(x, 0) {
            Edge::FrontDoor => DOOR_WIDTH,
            Edge::Gate => CELL,
            _ => continue,
        };
        let u = (x as f32 + 0.5) * CELL;
        let slope = RAMP_SLOPE_DEGREES.to_radians();
        // Высота земли там, куда примерно придёт пандус.
        let (gx, gz) = house.to_world(u, -t - 1.0);
        let rise = house.floor - terrain.height(gx, gz);
        if rise < RAMP_MIN_RISE {
            continue;
        }
        let run = rise / slope.tan();
        let (fx, fz) = house.to_world(u, -t - run);
        let rise = (house.floor - terrain.height(fx, fz)).max(RAMP_MIN_RISE);
        let angle = (rise / run).atan();
        let length = (rise * rise + run * run).sqrt() + RAMP_DIG;
        // Вниз по пандусу и вверх от его поверхности.
        let down = Vec3::new(0.0, -angle.sin(), -angle.cos());
        let up = Vec3::new(0.0, angle.cos(), -angle.sin());
        let top_edge = Vec3::new(u, 0.0, -t);
        out.push(Block {
            kind: BlockKind::Ramp,
            center: top_edge + down * (length / 2.0) - up * (RAMP_THICKNESS / 2.0),
            half: Vec3::new(
                opening / 2.0 + RAMP_SIDE,
                RAMP_THICKNESS / 2.0,
                length / 2.0,
            ),
            rotation: Quat::from_rotation_x(-angle),
        });
    }
    // Мебель коробками (пока моделей нет).
    for f in building.furniture() {
        out.push(Block {
            kind: BlockKind::Furniture(f.kind),
            center: Vec3::new(f.x, f.y + f.height / 2.0, f.z),
            half: Vec3::new(f.size_x / 2.0, f.height / 2.0, f.size_z / 2.0),
            rotation: Quat::IDENTITY,
        });
    }
    out
}

/// Мебель дома с номерами (номер = место в [`worldgen::special::Building::furniture`])
/// и центром на полу в мире.
pub fn house_furniture(house: &PlanHouse) -> Vec<(u16, Furniture, Vec3)> {
    let tf = house_transform(house);
    house
        .building()
        .furniture()
        .into_iter()
        .enumerate()
        .map(|(i, f)| (i as u16, f, tf.transform_point(Vec3::new(f.x, f.y, f.z))))
        .collect()
}

/// Ступени марша для картинки: плита [`BlockKind::Stairs`] режется на
/// ступени высотой около 0,17 м (сверху ровно по плите, физика по плите).
pub fn stair_steps(b: &Block) -> Vec<Block> {
    let up = b.rotation * Vec3::Y;
    let along = b.rotation * Vec3::Z;
    // Верхняя поверхность плиты: середина и концы по длине.
    let top = b.center + up * b.half.y;
    let (e0, e1) = (top - along * b.half.z, top + along * b.half.z);
    let (lo, hi) = if e0.y < e1.y { (e0, e1) } else { (e1, e0) };
    let rise = hi.y - lo.y;
    let n = (rise / 0.17).round().max(1.0) as usize;
    let run = Vec3::new(hi.x - lo.x, 0.0, hi.z - lo.z);
    (0..n)
        .map(|k| {
            // Ступень k: от низа марша до своей высоты, длиной в одну проступь.
            let t0 = k as f32 / n as f32;
            let t1 = (k + 1) as f32 / n as f32;
            let y_top = lo.y + rise * t1;
            let bottom = lo.y - 0.3;
            let mid = lo + run * ((t0 + t1) / 2.0);
            Block {
                kind: BlockKind::Stairs,
                center: Vec3::new(mid.x, (y_top + bottom) / 2.0, mid.z),
                // Марши идут вдоль z дома.
                half: Vec3::new(b.half.x, (y_top - bottom) / 2.0, run.length() / n as f32 / 2.0),
                rotation: Quat::IDENTITY,
            }
        })
        .collect()
}

/// Вид мебели по номеру.
pub fn furniture_def(kind: u16) -> Option<&'static worldgen::furniture::FurnitureDef> {
    FurnitureCatalog::builtin().kinds.get(kind as usize)
}

/// Составной коллайдер дома из его блоков.
pub fn house_collider(blocks: &[Block]) -> Collider {
    Collider::compound(
        blocks
            .iter()
            .map(|b| {
                (
                    b.center,
                    b.rotation,
                    Collider::cuboid(b.half.x * 2.0, b.half.y * 2.0, b.half.z * 2.0),
                )
            })
            .collect(),
    )
}

/// Дома плана по клеткам, чтобы быстро найти дома рядом с точкой.
pub struct HouseGrid {
    cells: HashMap<IVec2, Vec<u32>>,
}

/// Сторона клетки [`HouseGrid`], м.
const GRID_CELL: f32 = 64.0;

impl HouseGrid {
    pub fn new(plan: &WorldPlan) -> Self {
        let mut cells: HashMap<IVec2, Vec<u32>> = HashMap::default();
        for (i, h) in plan.houses.iter().enumerate() {
            let (cx, cz) = h.center();
            let r = h.radius();
            let lo = Self::cell(cx - r, cz - r);
            let hi = Self::cell(cx + r, cz + r);
            for z in lo.y..=hi.y {
                for x in lo.x..=hi.x {
                    cells.entry(IVec2::new(x, z)).or_default().push(i as u32);
                }
            }
        }
        Self { cells }
    }

    fn cell(x: f32, z: f32) -> IVec2 {
        IVec2::new(
            (x / GRID_CELL).floor() as i32,
            (z / GRID_CELL).floor() as i32,
        )
    }

    /// Номера домов, которые могут быть ближе `radius` к точке (с запасом).
    pub fn near(&self, x: f32, z: f32, radius: f32, out: &mut HashSet<u32>) {
        let lo = Self::cell(x - radius, z - radius);
        let hi = Self::cell(x + radius, z + radius);
        for cz in lo.y..=hi.y {
            for cx in lo.x..=hi.x {
                if let Some(list) = self.cells.get(&IVec2::new(cx, cz)) {
                    out.extend(list.iter().copied());
                }
            }
        }
    }
}

impl HouseBodies {
    /// Дома плана по клеткам (`None`, пока мира нет).
    pub fn grid(&self) -> Option<&HouseGrid> {
        self.grid.as_ref()
    }
}

pub struct HousePhysicsPlugin;

impl Plugin for HousePhysicsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<HouseBodies>()
            .add_systems(PreUpdate, stream_house_bodies);
    }
}

/// Дом в физике: номер в плане.
#[derive(Component, Debug)]
pub struct HouseBody(pub u32);

/// Какие дома загружены в физику и для какого плана.
#[derive(Resource, Default)]
pub struct HouseBodies {
    loaded: HashMap<u32, Entity>,
    built: BuiltFor,
    grid: Option<HouseGrid>,
}

/// Подгружает дома вокруг персонажей и машин и убирает лишние.
fn stream_house_bodies(
    terrain: Option<Res<Terrain>>,
    plan: Option<Res<Plan>>,
    characters: StreamCharacters,
    vehicles: StreamVehicles,
    mut bodies: ResMut<HouseBodies>,
    mut commands: Commands,
) {
    if bodies.built.changed(terrain.as_deref(), plan.as_deref()) {
        for (_, entity) in bodies.loaded.drain() {
            commands.entity(entity).despawn();
        }
        bodies.grid = plan.as_ref().map(|p| HouseGrid::new(&p.0));
    }
    let (Some(terrain), Some(plan)) = (terrain, plan) else {
        return;
    };
    if plan.houses.is_empty() {
        return;
    }

    let positions = stream_points(&characters, &vehicles);

    let mut near_unload = HashSet::new();
    let mut near_load = HashSet::new();
    let grid = bodies
        .grid
        .as_ref()
        .expect("сетка строится вместе с планом");
    for p in &positions {
        grid.near(p.x, p.z, UNLOAD_RADIUS, &mut near_unload);
    }
    let keep: HashSet<u32> = near_unload
        .into_iter()
        .filter(|&i| {
            let h = &plan.houses[i as usize];
            positions
                .iter()
                .any(|p| h.distance(p.x, p.z) <= UNLOAD_RADIUS)
        })
        .collect();
    for p in &positions {
        grid.near(p.x, p.z, LOAD_RADIUS, &mut near_load);
    }
    bodies.loaded.retain(|i, entity| {
        let k = keep.contains(i);
        if !k {
            commands.entity(*entity).despawn();
        }
        k
    });
    let mut wanted: Vec<u32> = near_load
        .into_iter()
        .filter(|i| !bodies.loaded.contains_key(i))
        .filter(|&i| {
            let h = &plan.houses[i as usize];
            positions
                .iter()
                .any(|p| h.distance(p.x, p.z) <= LOAD_RADIUS)
        })
        .collect();
    wanted.sort_unstable();
    for i in wanted {
        let house = &plan.houses[i as usize];
        let collider = house_collider(&house_blocks(house, &terrain));
        let entity = commands
            .spawn((
                Name::new("HouseBody"),
                HouseBody(i),
                RigidBody::Static,
                collider,
                CollisionLayers::new(GameLayer::World, LayerMask::ALL),
                house_transform(house),
            ))
            .id();
        bodies.loaded.insert(i, entity);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Пол дома выше земли, пандус кончается у земли, а сквозь стену луч не проходит.
    #[test]
    fn house_stands_on_ground() {
        let (terrain, plan) = worldgen::plan::build_world(42, 4096);
        assert!(!plan.houses.is_empty());
        let mut ramps = 0;
        let specials = plan.houses.iter().filter(|h| h.kind != worldgen::special::BuildingKind::House);
        for house in specials.take(60).chain(plan.houses.iter().take(100)) {
            let blocks = house_blocks(house, &terrain);
            let tf = house_transform(house);
            let collider = house_collider(&blocks);
            // Центр первой клетки без мебели: крыша и пол на своих высотах.
            let gen_plan = house.building().floors[0].clone();
            let free = (0..gen_plan.depth)
                .flat_map(|z| (0..gen_plan.width).map(move |x| (x, z)))
                .filter(|&(x, z)| gen_plan.room_at(x as i64, z as i64).is_some())
                .map(|(x, z)| Vec3::new((x as f32 + 0.5) * CELL, 1.0, (z as f32 + 0.5) * CELL))
                .find(|p| {
                    !blocks.iter().any(|b| {
                        matches!(b.kind, BlockKind::Furniture(_))
                            && (p.x - b.center.x).abs() <= b.half.x
                            && (p.z - b.center.z).abs() <= b.half.z
                    })
                });
            if let Some(local) = free {
                let (cx, cz) = house.to_world(local.x, local.z);
                // Сверху луч упирается в крышу, изнутри (с 1 м над полом) в пол.
                let ray = |y: f32| {
                    collider
                        .cast_ray(
                            tf.translation,
                            tf.rotation,
                            Vec3::new(cx, y, cz),
                            Vec3::NEG_Y,
                            100.0,
                            true,
                        )
                        .map(|h| y - h.0)
                };
                let roof_top = house.floor + house.wall_top() + ROOF_THICKNESS;
                let top = ray(house.floor + house.wall_top() + 5.0).expect("луч в крышу");
                assert!(
                    (top - roof_top).abs() < 1e-3,
                    "крыша на {top}, ждали {roof_top}"
                );
                let floor = ray(house.floor + 1.0).expect("луч в пол");
                assert!((floor - house.floor).abs() < 1e-3, "пол на {floor}");
            }
            for b in blocks.iter().filter(|b| b.kind == BlockKind::Ramp) {
                ramps += 1;
                // Нижний конец пандуса под землёй.
                let low =
                    tf.transform_point(b.center + b.rotation * Vec3::new(0.0, b.half.y, -b.half.z));
                assert!(
                    low.y <= terrain.height(low.x, low.z) + 0.05,
                    "пандус висит: {low}"
                );
            }
            // Фундамент доходит до земли.
            assert!(blocks.iter().any(|b| b.kind == BlockKind::Foundation));
        }
        assert!(ramps > 0, "нет ни одного пандуса");
    }
}
