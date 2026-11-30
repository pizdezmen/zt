//! Земля на экране: куски 64 × 64 м вокруг камеры.
//!
//! Когда у клиента появляется ресурс [`Terrain`] (в одиночной игре сразу, в
//! сетевой после загрузки с сервера), вокруг камеры строятся куски земли.
//! Вблизи точки поверхности через 2 м, дальше реже. Каждый треугольник плоский
//! и своего цвета (low-poly), цвет из [`Terrain::grass_color`]. Сетки куска
//! считаются в фоновом потоке. Между кусками разной подробности опущена
//! «юбка», чтобы не было щелей. За краем мира земли нет.

use std::collections::HashMap;

use bevy::{
    asset::RenderAssetUsages,
    mesh::{Indices, PrimitiveTopology},
    prelude::*,
    tasks::{AsyncComputeTaskPool, Task, block_on, poll_once},
};
use shared::terrain::{BuiltFor, Plan, SURFACE_STEP, Terrain, TerrainData};

use crate::camera::GameCamera;
use crate::settings::Settings;

/// Сторона куска, м.
pub const CHUNK_SIZE: f32 = 64.0;
/// Сколько новых кусков начинать строить за кадр.
const STARTS_PER_FRAME: usize = 6;
/// Глубина «юбки» по краю куска, м.
const SKIRT_DEPTH: f32 = 3.0;

pub struct TerrainPlugin;

impl Plugin for TerrainPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Chunks>().add_systems(
            Update,
            (
                forget_old_world,
                (setup_material, update_chunks, finish_chunks)
                    .chain()
                    .run_if(resource_exists::<Terrain>),
            )
                .chain(),
        );
    }
}

/// Шаг точек куска по расстоянию от камеры (в кусках).
fn lod_step(distance: i32) -> f32 {
    match distance {
        0..=2 => SURFACE_STEP,
        3..=5 => SURFACE_STEP * 2.0,
        6..=8 => SURFACE_STEP * 4.0,
        _ => SURFACE_STEP * 8.0,
    }
}

#[derive(Resource)]
struct TerrainMaterial(Handle<StandardMaterial>);

struct Chunk {
    entity: Option<Entity>,
    /// Шаг уже показанной сетки.
    step: f32,
    /// Строится сетка с этим шагом.
    building: Option<(f32, Task<Mesh>)>,
}

#[derive(Resource, Default)]
struct Chunks(HashMap<IVec2, Chunk>);

fn setup_material(
    mut commands: Commands,
    existing: Option<Res<TerrainMaterial>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    if existing.is_some() {
        return;
    }
    // Белый материал: цвет земли берётся из цветов вершин.
    commands.insert_resource(TerrainMaterial(materials.add(StandardMaterial {
        base_color: Color::WHITE,
        perceptual_roughness: 0.95,
        ..default()
    })));
}

/// Какие куски нужны вокруг камеры и с какой подробностью; лишние убираем.
fn update_chunks(
    terrain: Res<Terrain>,
    settings: Res<Settings>,
    camera: Single<&Transform, With<GameCamera>>,
    mut chunks: ResMut<Chunks>,
    mut commands: Commands,
) {
    // Дальность зависит от качества графики (см. настройки).
    let view = settings.quality.view_chunks();
    let half = terrain.half_size();
    let first = (-half / CHUNK_SIZE).floor() as i32;
    let last = (half / CHUNK_SIZE).ceil() as i32 - 1;
    let pos = camera.translation;
    let center = IVec2::new(
        (pos.x / CHUNK_SIZE).floor() as i32,
        (pos.z / CHUNK_SIZE).floor() as i32,
    );

    // Лишние: далеко от камеры.
    chunks.0.retain(|key, chunk| {
        let keep = (*key - center).abs().max_element() <= view + 1;
        if !keep && let Some(entity) = chunk.entity {
            commands.entity(entity).despawn();
        }
        keep
    });

    // Нужные, ближние первыми.
    let mut wanted = Vec::new();
    for z in (center.y - view).max(first)..=(center.y + view).min(last) {
        for x in (center.x - view).max(first)..=(center.x + view).min(last) {
            let key = IVec2::new(x, z);
            let distance = (key - center).abs().max_element();
            let step = lod_step(distance);
            let needs = match chunks.0.get(&key) {
                None => true,
                Some(c) => match &c.building {
                    Some((s, _)) => *s != step,
                    None => c.step != step,
                },
            };
            if needs {
                wanted.push((distance, key, step));
            }
        }
    }
    wanted.sort_by_key(|w| w.0);

    let pool = AsyncComputeTaskPool::get();
    for (_, key, step) in wanted.into_iter().take(STARTS_PER_FRAME) {
        let data = terrain.0.clone();
        let task = pool.spawn(async move { build_chunk_mesh(&data, key, step) });
        let chunk = chunks.0.entry(key).or_insert(Chunk {
            entity: None,
            step: 0.0,
            building: None,
        });
        chunk.building = Some((step, task));
    }
}

/// Готовые сетки ставим на место старых.
/// Мир сменился или вышли в меню: земля прошлого мира больше не нужна.
fn forget_old_world(
    terrain: Option<Res<Terrain>>,
    plan: Option<Res<Plan>>,
    mut built: Local<BuiltFor>,
    mut chunks: ResMut<Chunks>,
    mut commands: Commands,
) {
    if !built.changed(terrain.as_deref(), plan.as_deref()) {
        return;
    }
    for (_, chunk) in chunks.0.drain() {
        if let Some(entity) = chunk.entity {
            commands.entity(entity).despawn();
        }
    }
}

fn finish_chunks(
    material: Res<TerrainMaterial>,
    mut chunks: ResMut<Chunks>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut commands: Commands,
) {
    for (key, chunk) in chunks.0.iter_mut() {
        let Some((step, task)) = &mut chunk.building else {
            continue;
        };
        let Some(mesh) = block_on(poll_once(task)) else {
            continue;
        };
        let step = *step;
        chunk.building = None;
        chunk.step = step;
        let mesh = meshes.add(mesh);
        match chunk.entity {
            Some(entity) => {
                commands.entity(entity).insert(Mesh3d(mesh));
            }
            None => {
                chunk.entity = Some(
                    commands
                        .spawn((
                            Name::new(format!("Terrain {} {}", key.x, key.y)),
                            Mesh3d(mesh),
                            MeshMaterial3d(material.0.clone()),
                            Transform::default(),
                        ))
                        .id(),
                );
            }
        }
    }
}

/// Координаты точек вдоль одной стороны куска: через `step`, но не за краем мира.
fn axis(start: f32, step: f32, half: f32) -> Vec<f32> {
    let from = start.max(-half);
    let to = (start + CHUNK_SIZE).min(half);
    let mut out = Vec::new();
    if to <= from {
        return out;
    }
    let mut v = from;
    // Первая точка может быть на краю мира, следующие на шагах сетки.
    out.push(v);
    v = (from / step).floor() * step + step;
    while v < to - 1e-3 {
        out.push(v);
        v += step;
    }
    out.push(to);
    out
}

/// Сетка одного куска: плоские треугольники со своим цветом и «юбка» по краю.
pub fn build_chunk_mesh(terrain: &TerrainData, key: IVec2, step: f32) -> Mesh {
    let half = terrain.half_size();
    let x0 = key.x as f32 * CHUNK_SIZE;
    let z0 = key.y as f32 * CHUNK_SIZE;
    let xs = axis(x0, step, half);
    let zs = axis(z0, step, half);

    let mut positions: Vec<[f32; 3]> = Vec::new();
    let mut normals: Vec<[f32; 3]> = Vec::new();
    let mut colors: Vec<[f32; 4]> = Vec::new();

    let mut tri = |a: Vec3, b: Vec3, c: Vec3, color: [f32; 3]| {
        let n = (b - a).cross(c - a);
        if n.length_squared() < 1e-8 {
            return;
        }
        let n = n.normalize();
        let lin = Color::srgb(color[0], color[1], color[2]).to_linear();
        for p in [a, b, c] {
            positions.push(p.to_array());
            normals.push(n.to_array());
            colors.push([lin.red, lin.green, lin.blue, 1.0]);
        }
    };

    if xs.len() >= 2 && zs.len() >= 2 {
        let h: Vec<Vec<f32>> = zs
            .iter()
            .map(|&z| xs.iter().map(|&x| terrain.height(x, z)).collect())
            .collect();
        let p = |i: usize, j: usize| Vec3::new(xs[i], h[j][i], zs[j]);

        for j in 0..zs.len() - 1 {
            for i in 0..xs.len() - 1 {
                // Диагональ от (i, j) к (i+1, j+1), как в `Terrain::height`.
                let (p00, p10, p01, p11) = (p(i, j), p(i + 1, j), p(i, j + 1), p(i + 1, j + 1));
                let c1 = (p00 + p10 + p11) / 3.0;
                let c2 = (p00 + p01 + p11) / 3.0;
                // Против часовой стрелки, если смотреть сверху (нормаль вверх).
                tri(p00, p11, p10, terrain.grass_color(c1.x, c1.z));
                tri(p00, p01, p11, terrain.grass_color(c2.x, c2.z));
            }
        }

        // «Юбка»: вертикальная полоса вниз по краю куска, кроме края мира.
        let mut skirt = |a: Vec3, b: Vec3, outward: Vec3| {
            let mid = (a + b) / 2.0;
            let color = terrain.grass_color(mid.x, mid.z);
            let da = a - Vec3::Y * SKIRT_DEPTH;
            let db = b - Vec3::Y * SKIRT_DEPTH;
            // Лицом наружу.
            if (b - a).cross(da - a).dot(outward) > 0.0 {
                tri(a, b, da, color);
                tri(b, db, da, color);
            } else {
                tri(a, da, b, color);
                tri(b, da, db, color);
            }
        };
        let (nx, nz) = (xs.len() - 1, zs.len() - 1);
        let edge = |v: f32| (v.abs() - half).abs() < 1e-3;
        if !edge(zs[0]) {
            for i in 0..nx {
                skirt(p(i, 0), p(i + 1, 0), Vec3::NEG_Z);
            }
        }
        if !edge(zs[nz]) {
            for i in 0..nx {
                skirt(p(i, nz), p(i + 1, nz), Vec3::Z);
            }
        }
        if !edge(xs[0]) {
            for j in 0..nz {
                skirt(p(0, j), p(0, j + 1), Vec3::NEG_X);
            }
        }
        if !edge(xs[nx]) {
            for j in 0..nz {
                skirt(p(nx, j), p(nx, j + 1), Vec3::X);
            }
        }
    }

    let count = positions.len() as u32;
    Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::RENDER_WORLD,
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
    .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normals)
    .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, colors)
    .with_inserted_indices(Indices::U32((0..count).collect()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use shared::terrain::{TerrainSettings, generate};

    #[test]
    fn axis_stops_at_map_edge() {
        assert_eq!(axis(0.0, 16.0, 1000.0), vec![0.0, 16.0, 32.0, 48.0, 64.0]);
        assert_eq!(axis(-1024.0, 16.0, 1000.0), vec![-1000.0, -992.0, -976.0, -960.0]);
        assert!(axis(1024.0, 2.0, 1000.0).is_empty());
    }

    #[test]
    fn chunk_mesh_faces_up() {
        let t = generate(&TerrainSettings::new(1, 512));
        let mesh = build_chunk_mesh(&t, IVec2::new(0, 0), SURFACE_STEP);
        let Some(bevy::mesh::VertexAttributeValues::Float32x3(normals)) =
            mesh.attribute(Mesh::ATTRIBUTE_NORMAL)
        else {
            panic!("нет нормалей");
        };
        // 32 × 32 квадрата по 2 треугольника по 3 вершины + юбки.
        assert!(normals.len() >= 32 * 32 * 6);
        let up = normals.iter().filter(|n| n[1] > 0.5).count();
        assert_eq!(up, 32 * 32 * 6);
    }
}
