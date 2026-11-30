//! Физика мира на Avian.
//!
//! В мире Avian земля и машины. Земля это рельеф кусками ([`CHUNK_SIZE`]) как
//! неподвижные коллайдеры-heightfield. Куски подгружаются вокруг персонажей
//! и машин, которых считает этот процесс (на сервере вокруг всех игроков,
//! зомби и машин, у клиента вокруг своего персонажа и машины, которой он
//! рулит), и убираются, когда рядом никого нет.
//!
//! Вместе с куском земли грузятся стволы деревьев на нём ([`worldgen::trees`]):
//! одно неподвижное тело с цилиндрами. Мосты ([`worldgen::bridge`]) в
//! физике все сразу, их немного.
//!
//! Поверхность куска совпадает с [`TerrainData::height`] до миллиметра: те же
//! точки поверхности через [`SURFACE_STEP`] и та же диагональ в каждой клетке.
//! Поэтому сервер и клиент стоят на одной и той же земле, а картинка земли
//! совпадает с тем, обо что персонаж спотыкается.

use avian3d::parry::shape::{HeightField, HeightFieldCellStatus, HeightFieldFlags, SharedShape};
use avian3d::parry::utils::Array2;
use avian3d::prelude::*;
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use lightyear::prelude::Interpolated;

use crate::movement::{Character, SimPosition};
use crate::terrain::{BuiltFor, Plan, SURFACE_STEP, Terrain, TerrainData};
use worldgen::bridge::bridge_blocks;
use worldgen::trees::{Tree, trees_in};
use crate::vehicle::{Untouched, Vehicle, VehicleState};

/// Сторона куска земли в физике, м.
pub const CHUNK_SIZE: f32 = 32.0;
/// Клеток поверхности по стороне куска.
const CHUNK_CELLS: i32 = (CHUNK_SIZE / SURFACE_STEP) as i32;
/// Куски ближе этого расстояния до персонажа загружаются, м.
const LOAD_RADIUS: f32 = 64.0;
/// Куски дальше этого расстояния от всех персонажей убираются, м.
/// Больше, чем `LOAD_RADIUS`, чтобы кусок не грузился и не убирался
/// туда-сюда, когда персонаж ходит у границы.
const UNLOAD_RADIUS: f32 = 112.0;

/// Слои столкновений.
#[derive(PhysicsLayer, Clone, Copy, Debug, Default)]
pub enum GameLayer {
    /// Мир, в который упираются тела: земля, машины, дома, позже постройки, руды.
    #[default]
    World,
    /// Тела персонажей.
    Body,
    /// Тела, которые двигает сама физика Avian (падают, катятся, толкаются):
    /// только с ними мир ищет столкновения (см. [`world_layers`]).
    Dynamic,
}

/// Слои для всего неподвижного и твёрдого в мире: земля, деревья, мосты,
/// дома, машины.
///
/// Такое тело есть в мире для наших запросов (лучи колёс, MoveAndSlide
/// персонажей, пули), а сами запросы смотрят только на то, в каком оно слое.
/// Столкновения Avian ищет для него только с телами, которые двигает сама
/// физика ([`dynamic_layers`]). Между собой (машина и земля, машина и дом)
/// не ищет: мы их нигде не читаем, а иначе каждая машина рядом с игроком
/// каждый тик считала бы касания с землёй и домами.
pub fn world_layers() -> CollisionLayers {
    CollisionLayers::new(GameLayer::World, GameLayer::Dynamic)
}

/// Слои для тела, которое двигает сама физика Avian (`RigidBody::Dynamic`):
/// оно стоит на земле и упирается в дома и машины, а персонажи и наши
/// запросы видят его как часть мира.
pub fn dynamic_layers() -> CollisionLayers {
    CollisionLayers::new([GameLayer::World, GameLayer::Dynamic], LayerMask::ALL)
}

pub struct WorldPhysicsPlugin;

impl Plugin for WorldPhysicsPlugin {
    fn build(&self, app: &mut App) {
        // У выделенного сервера нет DefaultPlugins, а Avian нужны Transform.
        if !app.is_plugin_added::<TransformPlugin>() {
            app.add_plugins(TransformPlugin);
        }
        app.add_plugins(PhysicsPlugins::default())
            .add_plugins(crate::houses::HousePhysicsPlugin)
            .init_resource::<TerrainChunks>()
            .init_resource::<BridgeBodies>()
            .add_systems(PreUpdate, (stream_terrain_chunks, spawn_bridges));
    }
}

/// Кусок земли в физике.
#[derive(Component, Debug)]
pub struct TerrainChunk(pub IVec2);

/// Стволы деревьев куска земли в физике.
#[derive(Component, Debug)]
pub struct TreeTrunks(pub IVec2);

/// Мост в физике.
#[derive(Component, Debug)]
pub struct BridgeBody(pub u32);

/// Мосты мира в физике.
#[derive(Resource, Default)]
struct BridgeBodies {
    loaded: Vec<Entity>,
    built: BuiltFor,
}

/// Какие куски загружены, и для какого рельефа: земля и (если есть) стволы.
#[derive(Resource, Default)]
struct TerrainChunks {
    loaded: HashMap<IVec2, (Entity, Option<Entity>)>,
    /// Мир, из которого построены куски. Сменился мир = всё заново.
    built: BuiltFor,
}

/// Вокруг чего грузить мир в физику: персонажи и машины, которых считает
/// этот процесс (у клиента свой персонаж и своя машина, у сервера все).
pub type StreamCharacters<'w, 's> =
    Query<'w, 's, &'static SimPosition, (With<Character>, Without<Interpolated>)>;
///
/// Нетронутые машины, расставленные по миру ([`Untouched`]), мир вокруг себя
/// не грузят: их много, а стоят они там, где игроки и так рядом.
pub type StreamVehicles<'w, 's> = Query<
    'w,
    's,
    &'static VehicleState,
    (With<Vehicle>, Without<Interpolated>, Without<Untouched>),
>;

/// Точки, вокруг которых грузить землю и дома.
///
/// Толпа стоит плотно: от каждых 0,5 м берём одну точку, иначе на тысячах
/// зомби одни и те же куски проверялись бы тысячи раз. Грузится с запасом,
/// полметра на это не влияют.
pub fn stream_points(characters: &StreamCharacters, vehicles: &StreamVehicles) -> Vec<Vec3> {
    let mut seen = bevy::platform::collections::HashSet::new();
    characters
        .iter()
        .map(|p| p.0)
        .chain(vehicles.iter().map(|v| v.position))
        .filter(|p| seen.insert(((p.x * 2.0).floor() as i32, (p.z * 2.0).floor() as i32)))
        .collect()
}

/// Номер куска, в котором лежит точка (X, Z).
pub fn chunk_of(x: f32, z: f32) -> IVec2 {
    IVec2::new(
        (x / CHUNK_SIZE).floor() as i32,
        (z / CHUNK_SIZE).floor() as i32,
    )
}

/// Расстояние по горизонтали от точки до прямоугольника куска.
fn distance_to_chunk(chunk: IVec2, x: f32, z: f32) -> f32 {
    let min = chunk.as_vec2() * CHUNK_SIZE;
    let max = min + Vec2::splat(CHUNK_SIZE);
    let p = Vec2::new(x, z);
    (p - p.clamp(min, max)).length()
}

/// Коллайдер куска и его центр в мире.
pub fn chunk_collider(terrain: &TerrainData, chunk: IVec2) -> (Collider, Vec3) {
    let n = CHUNK_CELLS as usize + 1;
    let ix0 = chunk.x * CHUNK_CELLS;
    let iz0 = chunk.y * CHUNK_CELLS;
    // У parry строки идут по Z, столбцы по X.
    let mut heights = Array2::zeros(n, n);
    for row in 0..n {
        for col in 0..n {
            heights[(row, col)] = terrain.surface_point(ix0 + col as i32, iz0 + row as i32);
        }
    }
    let mut field = HeightField::with_flags(
        heights,
        Vec3::new(CHUNK_SIZE, 1.0, CHUNK_SIZE),
        HeightFieldFlags::FIX_INTERNAL_EDGES,
    );
    // Клетка делится диагональю от (x0, z0) к (x1, z1), как в `TerrainData::height`.
    for status in field.cells_statuses_mut().data_mut() {
        *status = HeightFieldCellStatus::ZIGZAG_SUBDIVISION;
    }
    let center = (chunk.as_vec2() + Vec2::splat(0.5)) * CHUNK_SIZE;
    (
        Collider::from(SharedShape::new(field)),
        Vec3::new(center.x, 0.0, center.y),
    )
}

/// Стволы деревьев куска одним коллайдером (`None`, если деревьев нет) и
/// его центр. Ствол = цилиндр от чуть ниже земли.
pub fn trunks_collider(trees: &[Tree], chunk: IVec2) -> Option<(Collider, Vec3)> {
    if trees.is_empty() {
        return None;
    }
    let center = (chunk.as_vec2() + Vec2::splat(0.5)) * CHUNK_SIZE;
    let center = Vec3::new(center.x, 0.0, center.y);
    let parts = trees
        .iter()
        .map(|t| {
            let h = t.trunk_height() + TRUNK_DIG;
            (
                Vec3::new(t.x, t.y - TRUNK_DIG + h / 2.0, t.z) - center,
                Rotation::default(),
                Collider::cylinder(t.trunk_radius(), h),
            )
        })
        .collect();
    Some((Collider::compound(parts), center))
}

/// Ствол уходит в землю на столько, м (на склоне не висит над землёй).
pub const TRUNK_DIG: f32 = 0.5;

/// Деревья на куске физики.
pub fn chunk_trees(terrain: &TerrainData, plan: &Plan, chunk: IVec2) -> Vec<Tree> {
    let min = chunk.as_vec2() * CHUNK_SIZE;
    trees_in(terrain, &plan.0, plan.index(), min.x, min.y, CHUNK_SIZE)
}

/// Мосты в физике: все сразу, как только есть мир.
fn spawn_bridges(
    terrain: Option<Res<Terrain>>,
    plan: Option<Res<Plan>>,
    mut bodies: ResMut<BridgeBodies>,
    mut commands: Commands,
) {
    if !bodies.built.changed(terrain.as_deref(), plan.as_deref()) {
        return;
    }
    for e in bodies.loaded.drain(..) {
        commands.entity(e).despawn();
    }
    let (Some(terrain), Some(plan)) = (terrain, plan) else {
        return;
    };
    for (i, bridge) in plan.bridges.iter().enumerate() {
        let blocks = bridge_blocks(bridge, &terrain);
        let Some(origin) = blocks.first().map(|b| b.center) else {
            continue;
        };
        let parts = blocks
            .iter()
            .map(|b| {
                (
                    b.center - origin,
                    Rotation(b.rotation),
                    Collider::cuboid(b.half.x * 2.0, b.half.y * 2.0, b.half.z * 2.0),
                )
            })
            .collect();
        let e = commands
            .spawn((
                Name::new("BridgeBody"),
                BridgeBody(i as u32),
                RigidBody::Static,
                Collider::compound(parts),
                world_layers(),
                Transform::from_translation(origin),
            ))
            .id();
        bodies.loaded.push(e);
    }
}

/// Подгружает куски земли вокруг персонажей и убирает лишние.
fn stream_terrain_chunks(
    terrain: Option<Res<Terrain>>,
    plan: Option<Res<Plan>>,
    characters: StreamCharacters,
    vehicles: StreamVehicles,
    mut chunks: ResMut<TerrainChunks>,
    mut commands: Commands,
) {
    if chunks.built.changed(terrain.as_deref(), plan.as_deref()) {
        for (_, (entity, trees)) in chunks.loaded.drain() {
            commands.entity(entity).despawn();
            if let Some(t) = trees {
                commands.entity(t).despawn();
            }
        }
    }
    let Some(terrain) = terrain else { return };
    let positions = stream_points(&characters, &vehicles);

    chunks.loaded.retain(|&chunk, (entity, trees)| {
        let keep = positions
            .iter()
            .any(|p| distance_to_chunk(chunk, p.x, p.z) <= UNLOAD_RADIUS);
        if !keep {
            commands.entity(*entity).despawn();
            if let Some(t) = trees {
                commands.entity(*t).despawn();
            }
        }
        keep
    });

    let half = terrain.half_size();
    let reach = (LOAD_RADIUS / CHUNK_SIZE).ceil() as i32;
    for p in &positions {
        let center = chunk_of(p.x, p.z);
        for dz in -reach..=reach {
            for dx in -reach..=reach {
                let chunk = center + IVec2::new(dx, dz);
                if chunks.loaded.contains_key(&chunk)
                    || distance_to_chunk(chunk, p.x, p.z) > LOAD_RADIUS
                {
                    continue;
                }
                // За краем мира земли нет.
                let min = chunk.as_vec2() * CHUNK_SIZE;
                if min.x >= half || min.y >= half || min.x + CHUNK_SIZE <= -half || min.y + CHUNK_SIZE <= -half {
                    continue;
                }
                let (collider, center) = chunk_collider(&terrain, chunk);
                let entity = commands
                    .spawn((
                        Name::new("TerrainChunk"),
                        TerrainChunk(chunk),
                        RigidBody::Static,
                        collider,
                        world_layers(),
                        Transform::from_translation(center),
                    ))
                    .id();
                let trees = plan
                    .as_deref()
                    .and_then(|plan| trunks_collider(&chunk_trees(&terrain, plan, chunk), chunk))
                    .map(|(collider, center)| {
                        commands
                            .spawn((
                                Name::new("TreeTrunks"),
                                TreeTrunks(chunk),
                                RigidBody::Static,
                                collider,
                                world_layers(),
                                Transform::from_translation(center),
                            ))
                            .id()
                    });
                chunks.loaded.insert(chunk, (entity, trees));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terrain::{TerrainSettings, generate};

    /// Поверхность куска в физике совпадает с `height`.
    #[test]
    fn chunk_matches_height() {
        let terrain = generate(&TerrainSettings::new(7, 512));
        for chunk in [IVec2::new(0, 0), IVec2::new(-2, 3), IVec2::new(4, -5)] {
            let (collider, center) = chunk_collider(&terrain, chunk);
            let base = chunk.as_vec2() * CHUNK_SIZE;
            for (fx, fz) in [(0.3, 0.7), (0.71, 0.2), (0.5, 0.5), (0.05, 0.93), (0.999, 0.001)] {
                let x = base.x + fx * CHUNK_SIZE;
                let z = base.y + fz * CHUNK_SIZE;
                let origin = Vec3::new(x, 500.0, z);
                let hit = collider
                    .cast_ray(center, Quat::IDENTITY, origin, Vec3::NEG_Y, 1000.0, true)
                    .expect("луч должен попасть в землю");
                let y = 500.0 - hit.0;
                let expected = terrain.height(x, z);
                assert!(
                    (y - expected).abs() < 1e-3,
                    "кусок {chunk}, точка ({x}, {z}): физика {y}, рельеф {expected}"
                );
            }
        }
    }
}
