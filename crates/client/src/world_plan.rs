//! Вода и дороги на экране: озёра, реки и дороги из плана мира ([`Plan`]).
//!
//! Всё строится один раз, когда у клиента есть и рельеф, и план, и режется
//! на квадраты 256 м. Квадраты дальше дальности видимости земли скрыты, а
//! дороги видны только вблизи, где земля подробная (дальше она грубее, и
//! дорога то тонула бы в ней, то висела бы над ней).
//!
//! Озеро = ровная вода на своём уровне над точками озера (с запасом к
//! берегу: где берег выше воды, землю видно поверх). Река = лента воды по
//! руслу, дорога = лента по земле чуть выше неё. Как вода действует на
//! людей и машины, см. [`shared::water`]. Мосты = коробки из
//! [`worldgen::bridge::bridge_blocks`], те же, что в физике.

use std::collections::HashMap;

use bevy::{
    asset::RenderAssetUsages,
    mesh::{Indices, PrimitiveTopology},
    prelude::*,
};
use shared::terrain::{BuiltFor, GRID_STEP, Plan, Terrain, TerrainData};
use worldgen::bridge::{BridgePart, bridge_blocks};
use worldgen::index::RIVER_MARGIN;
use worldgen::plan::{RiverPoint, RoadKind, WorldPlan};

use crate::camera::GameCamera;
use crate::settings::Settings;
use crate::terrain::CHUNK_SIZE;

/// Сторона квадрата, на которые режутся сетки воды и дорог, м.
const TILE: f32 = 256.0;
/// Шаг точек вдоль рек и дорог, м (как у подробной земли).
const STEP: f32 = 2.0;
/// Дальше этого (в кусках земли) дорог не видно.
const ROAD_VIEW_CHUNKS: i32 = 5;
/// Насколько дорога выше земли, м: у крупных выше, чтобы на перекрёстках
/// не мерцали.
fn road_lift(kind: RoadKind) -> f32 {
    match kind {
        RoadKind::Highway => 0.14,
        RoadKind::Road => 0.12,
        RoadKind::MainStreet => 0.11,
        RoadKind::Street => 0.10,
        RoadKind::Track => 0.09,
    }
}

fn road_color(kind: RoadKind) -> [f32; 3] {
    match kind {
        RoadKind::Highway => [0.24, 0.24, 0.25],
        RoadKind::Road | RoadKind::MainStreet => [0.33, 0.33, 0.33],
        RoadKind::Street => [0.40, 0.39, 0.38],
        RoadKind::Track => [0.47, 0.38, 0.27],
    }
}

pub struct WorldPlanPlugin;

impl Plugin for WorldPlanPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Built>()
            .add_systems(
                Update,
                (
                    forget_old_world,
                    (build, show_near)
                        .chain()
                        .run_if(resource_exists::<Terrain>)
                        .run_if(resource_exists::<Plan>),
                )
                    .chain(),
            );
    }
}

/// Квадраты воды и дорог текущего мира (построены, если `done`).
#[derive(Resource, Default)]
struct Built {
    done: bool,
    tiles: Vec<Entity>,
}

/// Квадрат с водой или дорогами.
#[derive(Component)]
struct PlanTile {
    center: Vec2,
    road: bool,
}

/// Вершины одной сетки.
#[derive(Default)]
struct Buf {
    pos: Vec<[f32; 3]>,
    color: Vec<[f32; 4]>,
    idx: Vec<u32>,
}

impl Buf {
    fn quad(&mut self, v: [Vec3; 4], color: [f32; 4]) {
        let base = self.pos.len() as u32;
        for p in v {
            self.pos.push(p.to_array());
            self.color.push(color);
        }
        // Точки идут против часовой, если смотреть сверху: лицевая сторона вверх.
        self.idx
            .extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }

    fn mesh(self) -> Mesh {
        let n = self.pos.len();
        Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::RENDER_WORLD,
        )
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, self.pos)
        .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, vec![[0.0, 1.0, 0.0]; n])
        .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, self.color)
        .with_inserted_indices(Indices::U32(self.idx))
    }
}

fn tile_of(x: f32, z: f32) -> IVec2 {
    IVec2::new((x / TILE).floor() as i32, (z / TILE).floor() as i32)
}

fn linear(c: [f32; 3]) -> [f32; 4] {
    Color::srgb(c[0], c[1], c[2]).to_linear().to_f32_array()
}

/// Ломаная с шагом не больше [`STEP`]: (x, z, доля пути между исходными
/// точками a и b, номер a).
fn resample(points: &[(f32, f32)]) -> Vec<(Vec2, usize, f32)> {
    let mut out = Vec::new();
    for (k, w) in points.windows(2).enumerate() {
        let (a, b) = (Vec2::new(w[0].0, w[0].1), Vec2::new(w[1].0, w[1].1));
        let n = (a.distance(b) / STEP).ceil().max(1.0) as usize;
        for s in 0..n {
            let t = s as f32 / n as f32;
            out.push((a.lerp(b, t), k, t));
        }
    }
    if let Some(&(x, z)) = points.last() {
        out.push((Vec2::new(x, z), points.len().saturating_sub(2), 1.0));
    }
    out
}

/// Перпендикуляр к ломаной в каждой точке (влево от направления).
fn sides(p: &[Vec2]) -> Vec<Vec2> {
    (0..p.len())
        .map(|i| {
            let a = p[i.saturating_sub(1)];
            let b = p[(i + 1).min(p.len() - 1)];
            let d = (b - a).normalize_or(Vec2::X);
            Vec2::new(-d.y, d.x)
        })
        .collect()
}

/// Лента вдоль ломаной: полуширина и высота краёв в каждой точке.
fn ribbon(
    bufs: &mut HashMap<IVec2, Buf>,
    p: &[Vec2],
    half: &[f32],
    height: &dyn Fn(usize, Vec2) -> f32,
    color: [f32; 4],
) {
    let side = sides(p);
    let edge = |i: usize| {
        let (l, r) = (p[i] + side[i] * half[i], p[i] - side[i] * half[i]);
        (
            Vec3::new(l.x, height(i, l), l.y),
            Vec3::new(r.x, height(i, r), r.y),
        )
    };
    for i in 0..p.len().saturating_sub(1) {
        let (l0, r0) = edge(i);
        let (l1, r1) = edge(i + 1);
        let mid = (p[i] + p[i + 1]) / 2.0;
        bufs.entry(tile_of(mid.x, mid.y))
            .or_default()
            .quad([l0, l1, r1, r0], color);
    }
}

fn lakes(bufs: &mut HashMap<IVec2, Buf>, terrain: &TerrainData, plan: &WorldPlan, color: [f32; 4]) {
    let n = terrain.points as i64;
    let origin = -((n - 1) as f32) * GRID_STEP / 2.0;
    for lake in &plan.lakes {
        // Вода с запасом в две точки к берегу: под высоким берегом её не видно.
        let mut cells = std::collections::HashSet::new();
        for &c in &lake.cells {
            let (x, z) = ((c as i64) % n, (c as i64) / n);
            for dz in -2..=1 {
                for dx in -2..=1 {
                    let (xx, zz) = (x + dx, z + dz);
                    if xx >= 0 && zz >= 0 && xx < n - 1 && zz < n - 1 {
                        cells.insert((xx, zz));
                    }
                }
            }
        }
        let mut cells: Vec<_> = cells.into_iter().collect();
        cells.sort_unstable();
        for (x, z) in cells {
            let (x0, z0) = (origin + x as f32 * GRID_STEP, origin + z as f32 * GRID_STEP);
            let (x1, z1) = (x0 + GRID_STEP, z0 + GRID_STEP);
            let y = lake.level;
            bufs.entry(tile_of(x0, z0)).or_default().quad(
                [
                    Vec3::new(x0, y, z0),
                    Vec3::new(x0, y, z1),
                    Vec3::new(x1, y, z1),
                    Vec3::new(x1, y, z0),
                ],
                color,
            );
        }
    }
}

fn river(bufs: &mut HashMap<IVec2, Buf>, chain: &[RiverPoint], color: [f32; 4]) {
    let pts: Vec<(f32, f32)> = chain.iter().map(|p| (p.x, p.z)).collect();
    let samples = resample(&pts);
    let p: Vec<Vec2> = samples.iter().map(|s| s.0).collect();
    let lerp = |k: usize, t: f32, f: fn(&RiverPoint) -> f32| {
        let (a, b) = (&chain[k], &chain[(k + 1).min(chain.len() - 1)]);
        f(a) + (f(b) - f(a)) * t
    };
    // Лента шире воды: края уходят под берег, а видимый край воды там, где
    // склон русла пересекает её уровень.
    let half: Vec<f32> = samples
        .iter()
        .map(|&(_, k, t)| lerp(k, t, |r| r.width) / 2.0 + RIVER_MARGIN)
        .collect();
    let ys: Vec<f32> = samples
        .iter()
        .map(|&(_, k, t)| lerp(k, t, |r| r.y))
        .collect();
    ribbon(bufs, &p, &half, &|i, _| ys[i], color);
}

fn road(
    bufs: &mut HashMap<IVec2, Buf>,
    terrain: &TerrainData,
    kind: RoadKind,
    points: &[(f32, f32)],
) {
    let samples = resample(points);
    let p: Vec<Vec2> = samples.iter().map(|s| s.0).collect();
    let half = vec![kind.width() / 2.0; p.len()];
    let lift = road_lift(kind);
    ribbon(
        bufs,
        &p,
        &half,
        &|_, q| terrain.height(q.x, q.y) + lift,
        linear(road_color(kind)),
    );
}

/// Строит сетки воды и дорог для нового плана (и убирает старые).
fn build(
    terrain: Res<Terrain>,
    plan: Res<Plan>,
    mut built: ResMut<Built>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut commands: Commands,
) {
    if built.done {
        return;
    }
    built.done = true;
    let started = std::time::Instant::now();

    let water_color = linear([0.20, 0.38, 0.50]);
    let mut water: HashMap<IVec2, Buf> = HashMap::new();
    lakes(&mut water, &terrain, &plan, water_color);
    for chain in &plan.rivers {
        river(&mut water, chain, water_color);
    }
    let mut roads: HashMap<IVec2, Buf> = HashMap::new();
    for r in &plan.roads {
        road(&mut roads, &terrain, r.kind, &r.points);
    }

    let water_material = materials.add(StandardMaterial {
        base_color: Color::srgba(1.0, 1.0, 1.0, 0.85),
        alpha_mode: AlphaMode::Blend,
        perceptual_roughness: 0.15,
        reflectance: 0.3,
        double_sided: true,
        cull_mode: None,
        ..default()
    });
    let road_material = materials.add(StandardMaterial {
        base_color: Color::WHITE,
        perceptual_roughness: 0.9,
        ..default()
    });
    // Мосты: каждая коробка своей сущностью с общей сеткой куба.
    let cube = meshes.add(Cuboid::new(1.0, 1.0, 1.0));
    let deck = materials.add(StandardMaterial {
        base_color: Color::srgb(0.45, 0.44, 0.42),
        perceptual_roughness: 0.9,
        ..default()
    });
    let stone = materials.add(StandardMaterial {
        base_color: Color::srgb(0.58, 0.57, 0.54),
        perceptual_roughness: 0.9,
        ..default()
    });
    for bridge in &plan.bridges {
        for b in bridge_blocks(bridge, &terrain) {
            let e = commands
                .spawn((
                    Name::new("Bridge"),
                    Mesh3d(cube.clone()),
                    MeshMaterial3d(if b.part == BridgePart::Deck { deck.clone() } else { stone.clone() }),
                    Transform::from_translation(b.center)
                        .with_rotation(b.rotation)
                        .with_scale(b.half * 2.0),
                ))
                .id();
            built.tiles.push(e);
        }
    }
    for (set, material, road) in [(water, water_material, false), (roads, road_material, true)] {
        let mut keys: Vec<IVec2> = set.keys().copied().collect();
        keys.sort_by_key(|k| (k.x, k.y));
        let mut set = set;
        for key in keys {
            let buf = set.remove(&key).unwrap_or_default();
            let center = (key.as_vec2() + 0.5) * TILE;
            let e = commands
                .spawn((
                    Name::new(if road { "Roads" } else { "Water" }),
                    PlanTile { center, road },
                    Mesh3d(meshes.add(buf.mesh())),
                    MeshMaterial3d(material.clone()),
                    Transform::default(),
                    Visibility::Hidden,
                ))
                .id();
            built.tiles.push(e);
        }
    }
    info!(
        "Вода и дороги построены: {} квадратов за {:.2} с",
        built.tiles.len(),
        started.elapsed().as_secs_f32()
    );
}

/// Показывает только квадраты в пределах видимости земли (дороги ближе).
fn show_near(
    settings: Res<Settings>,
    camera: Single<&Transform, With<GameCamera>>,
    mut tiles: Query<(&PlanTile, &mut Visibility)>,
) {
    let pos = camera.translation.xz();
    let far = settings.quality.view_chunks() as f32 * CHUNK_SIZE;
    let near = ROAD_VIEW_CHUNKS as f32 * CHUNK_SIZE;
    // Половина диагонали квадрата: виден, если хоть край в пределах.
    let reach = TILE * std::f32::consts::FRAC_1_SQRT_2;
    for (tile, mut vis) in &mut tiles {
        let limit = if tile.road { near } else { far };
        let want = if tile.center.distance(pos) <= limit + reach {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };
        vis.set_if_neq(want);
    }
}

/// Мир сменился или вышли в меню: вода и дороги прошлого мира убираются.
fn forget_old_world(
    terrain: Option<Res<Terrain>>,
    plan: Option<Res<Plan>>,
    mut seen: Local<BuiltFor>,
    mut built: ResMut<Built>,
    mut commands: Commands,
) {
    if !seen.changed(terrain.as_deref(), plan.as_deref()) {
        return;
    }
    for e in built.tiles.drain(..) {
        commands.entity(e).despawn();
    }
    built.done = false;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ribbon_follows_line() {
        let mut bufs = HashMap::new();
        let p = [Vec2::new(0.0, 0.0), Vec2::new(10.0, 0.0)];
        ribbon(&mut bufs, &p, &[1.0, 1.0], &|_, _| 5.0, [1.0; 4]);
        let b = &bufs[&IVec2::ZERO];
        assert_eq!(b.pos.len(), 4);
        // Края на расстоянии полуширины по обе стороны.
        let zs: Vec<f32> = b.pos.iter().map(|p| p[2]).collect();
        assert!(zs.contains(&1.0) && zs.contains(&-1.0));
        assert!(b.pos.iter().all(|p| p[1] == 5.0));
        let r = resample(&[(0.0, 0.0), (10.0, 0.0)]);
        assert_eq!(r.len(), 6);
    }
}
