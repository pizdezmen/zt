//! Дома на экране: те же блоки, что в физике ([`shared::houses::house_blocks`]),
//! одна сетка на дом с цветом в вершинах.
//!
//! Сетки строятся вокруг камеры в пределах дальности видимости земли (не
//! больше [`MAX_BUILD_PER_FRAME`] за кадр, чтобы не было рывков) и убираются,
//! когда камера ушла далеко.
//! Крыша плоская, видна всегда (и когда игрок внутри).
//! Мебели в сетке дома нет: её ставит [`crate::interior`] у ближних домов.

use bevy::{
    asset::RenderAssetUsages,
    mesh::{Indices, PrimitiveTopology},
    platform::collections::{HashMap, HashSet},
    prelude::*,
};
use shared::houses::{Block, BlockKind, HouseGrid, house_blocks, house_transform};
use shared::terrain::{BuiltFor, Plan, Terrain};
use worldgen::building::RoomKind;

use crate::camera::GameCamera;
use crate::settings::Settings;
use crate::terrain::CHUNK_SIZE;

/// Сколько домов строить за кадр.
const MAX_BUILD_PER_FRAME: usize = 12;
/// Дальше всего видны дома на таком расстоянии, м (даже если земля дальше).
const MAX_VIEW: f32 = 600.0;
/// Запас, чтобы дом на границе не строился и не убирался туда-сюда, м.
const HYSTERESIS: f32 = 48.0;

pub struct HousesPlugin;

impl Plugin for HousesPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<HouseMeshes>()
            .add_systems(
                Update,
                (
                    forget_old_world,
                    stream_house_meshes
                        .run_if(resource_exists::<Terrain>)
                        .run_if(resource_exists::<Plan>),
                )
                    .chain(),
            );
    }
}

#[derive(Resource, Default)]
struct HouseMeshes {
    grid: Option<HouseGrid>,
    loaded: HashMap<u32, Entity>,
    material: Option<Handle<StandardMaterial>>,
}

fn color(kind: BlockKind) -> [f32; 4] {
    let c = match kind {
        BlockKind::Wall => [0.80, 0.76, 0.68],
        BlockKind::Roof => [0.36, 0.33, 0.31],
        BlockKind::Furniture(_) => unreachable!("мебель не в сетке дома"),
        BlockKind::Foundation | BlockKind::Ramp | BlockKind::Stairs => [0.50, 0.49, 0.47],
        BlockKind::Floor(room) => match room {
            RoomKind::Kitchen => [0.62, 0.60, 0.55],
            RoomKind::Bathroom => [0.58, 0.66, 0.70],
            RoomKind::Hall => [0.48, 0.40, 0.32],
            RoomKind::Storage | RoomKind::Backroom | RoomKind::Stairs => [0.52, 0.52, 0.50],
            RoomKind::Grocery | RoomKind::Pharmacy | RoomKind::Clothing | RoomKind::Hardware | RoomKind::Office => {
                [0.70, 0.68, 0.62]
            }
            _ => [0.55, 0.42, 0.30],
        },
    };
    Color::srgb(c[0], c[1], c[2]).to_linear().to_f32_array()
}

/// Сетка дома: каждый блок = коробка из 6 граней.
fn house_mesh(blocks: &[Block]) -> Mesh {
    let mut pos = Vec::with_capacity(blocks.len() * 24);
    let mut normal = Vec::with_capacity(blocks.len() * 24);
    let mut col = Vec::with_capacity(blocks.len() * 24);
    let mut idx = Vec::with_capacity(blocks.len() * 36);
    for b in blocks.iter().filter(|b| !matches!(b.kind, BlockKind::Furniture(_))) {
        let c = color(b.kind);
        for axis in 0..3 {
            for sign in [-1.0f32, 1.0] {
                let mut n = Vec3::ZERO;
                n[axis] = sign;
                // Две оси грани так, чтобы u × v = n (лицом наружу).
                let u = Vec3::new(n.y, n.z, n.x);
                let v = n.cross(u);
                let face = n * b.half;
                let du = u * b.half;
                let dv = v * b.half;
                let base = pos.len() as u32;
                for (su, sv) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                    let p = b.center + b.rotation * (face + du * su + dv * sv);
                    pos.push(p.to_array());
                    normal.push((b.rotation * n).to_array());
                    col.push(c);
                }
                idx.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
            }
        }
    }
    Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::RENDER_WORLD,
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, pos)
    .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normal)
    .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, col)
    .with_inserted_indices(Indices::U32(idx))
}

fn stream_house_meshes(
    terrain: Res<Terrain>,
    plan: Res<Plan>,
    settings: Res<Settings>,
    camera: Single<&Transform, With<GameCamera>>,
    mut state: ResMut<HouseMeshes>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut commands: Commands,
) {
    if plan.houses.is_empty() {
        return;
    }
    let material = state
        .material
        .get_or_insert_with(|| {
            materials.add(StandardMaterial {
                base_color: Color::WHITE,
                perceptual_roughness: 0.9,
                ..default()
            })
        })
        .clone();

    let cam = camera.translation;
    let view = (settings.quality.view_chunks() as f32 * CHUNK_SIZE).min(MAX_VIEW);
    let state = &mut *state;
    state.loaded.retain(|&i, e| {
        let keep = plan.houses[i as usize].distance(cam.x, cam.z) <= view + HYSTERESIS;
        if !keep {
            commands.entity(*e).despawn();
        }
        keep
    });

    let mut near = HashSet::new();
    state
        .grid
        .as_ref()
        .expect("сетка вместе с планом")
        .near(cam.x, cam.z, view, &mut near);
    let mut wanted: Vec<(f32, u32)> = near
        .into_iter()
        .filter(|i| !state.loaded.contains_key(i))
        .map(|i| (plan.houses[i as usize].distance(cam.x, cam.z), i))
        .filter(|&(d, _)| d <= view)
        .collect();
    // Сначала ближние.
    wanted.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    for &(_, i) in wanted.iter().take(MAX_BUILD_PER_FRAME) {
        let house = &plan.houses[i as usize];
        // Марши лестниц рисуются ступенями.
        let blocks: Vec<Block> = house_blocks(house, &terrain)
            .into_iter()
            .flat_map(|b| match b.kind {
                BlockKind::Stairs => shared::houses::stair_steps(&b),
                _ => vec![b],
            })
            .collect();
        let mesh = house_mesh(&blocks);
        let e = commands
            .spawn((
                Name::new("House"),
                Mesh3d(meshes.add(mesh)),
                MeshMaterial3d(material.clone()),
                house_transform(house),
            ))
            .id();
        state.loaded.insert(i, e);
    }
}

/// Мир сменился или вышли в меню: дома прошлого мира убираем.
fn forget_old_world(
    terrain: Option<Res<Terrain>>,
    plan: Option<Res<Plan>>,
    mut built: Local<BuiltFor>,
    mut state: ResMut<HouseMeshes>,
    mut commands: Commands,
) {
    if !built.changed(terrain.as_deref(), plan.as_deref()) {
        return;
    }
    for (_, e) in state.loaded.drain() {
        commands.entity(e).despawn();
    }
    state.grid = plan.map(|p| HouseGrid::new(&p.0));
}
