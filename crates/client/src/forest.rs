//! Деревья на экране: квадратами 64 × 64 м (как куски земли) вокруг камеры.
//!
//! Где стоит каждое дерево, считается по зерну мира ([`worldgen::trees`]),
//! те же деревья, что у сервера в физике. Все деревья квадрата сливаются в
//! одну сетку (одна отрисовка на квадрат), сетка считается в фоновом потоке.
//! Модели из простых фигур в стиле low-poly: ель = ствол и три конуса хвои,
//! лиственное = ствол и крона многогранником. Вдали деревья проще: без
//! ствола, крона одной фигурой.

use std::collections::HashMap;
use std::sync::Arc;

use bevy::{
    asset::RenderAssetUsages,
    mesh::{Indices, PrimitiveTopology},
    prelude::*,
    tasks::{AsyncComputeTaskPool, Task, block_on, poll_once},
};
use shared::terrain::{BuiltFor, Plan, Terrain, TerrainData};
use worldgen::noise::mix;
use worldgen::trees::{Tree, TreeKind, trees_in};

use crate::camera::GameCamera;
use crate::settings::Settings;
use crate::terrain::CHUNK_SIZE;

/// Ближе этого (в квадратах) деревья подробные.
const NEAR_TILES: i32 = 3;
/// Сколько квадратов начинать строить за кадр.
const STARTS_PER_FRAME: usize = 4;
/// Ствол уходит в землю на столько, м.
const TRUNK_DIG: f32 = 0.3;

pub struct ForestPlugin;

impl Plugin for ForestPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Tiles>().add_systems(
            Update,
            (
                forget_old_world,
                (setup_material, update_tiles, finish_tiles)
                    .chain()
                    .run_if(resource_exists::<Terrain>)
                    .run_if(resource_exists::<Plan>),
            )
                .chain(),
        );
    }
}

#[derive(Resource)]
struct ForestMaterial(Handle<StandardMaterial>);

struct Tile {
    entity: Option<Entity>,
    /// Подробность показанной сетки.
    near: bool,
    building: Option<(bool, Task<Option<Mesh>>)>,
}

#[derive(Resource, Default)]
struct Tiles(HashMap<IVec2, Tile>);

fn setup_material(
    mut commands: Commands,
    existing: Option<Res<ForestMaterial>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    if existing.is_some() {
        return;
    }
    commands.insert_resource(ForestMaterial(materials.add(StandardMaterial {
        base_color: Color::WHITE,
        perceptual_roughness: 0.9,
        ..default()
    })));
}

fn update_tiles(
    terrain: Res<Terrain>,
    plan: Res<Plan>,
    settings: Res<Settings>,
    camera: Single<&Transform, With<GameCamera>>,
    mut tiles: ResMut<Tiles>,
    mut commands: Commands,
) {
    if plan.cover.is_empty() {
        return;
    }
    let view = settings.quality.view_chunks();
    let half = terrain.half_size();
    let first = (-half / CHUNK_SIZE).floor() as i32;
    let last = (half / CHUNK_SIZE).ceil() as i32 - 1;
    let pos = camera.translation;
    let center = IVec2::new(
        (pos.x / CHUNK_SIZE).floor() as i32,
        (pos.z / CHUNK_SIZE).floor() as i32,
    );
    tiles.0.retain(|key, tile| {
        let keep = (*key - center).abs().max_element() <= view + 1;
        if !keep && let Some(e) = tile.entity {
            commands.entity(e).despawn();
        }
        keep
    });
    let mut wanted = Vec::new();
    for z in (center.y - view).max(first)..=(center.y + view).min(last) {
        for x in (center.x - view).max(first)..=(center.x + view).min(last) {
            let key = IVec2::new(x, z);
            let distance = (key - center).abs().max_element();
            let near = distance <= NEAR_TILES;
            let needs = match tiles.0.get(&key) {
                None => true,
                Some(t) => match &t.building {
                    Some((n, _)) => *n != near,
                    None => t.near != near,
                },
            };
            if needs {
                wanted.push((distance, key, near));
            }
        }
    }
    wanted.sort_by_key(|w| w.0);
    let pool = AsyncComputeTaskPool::get();
    for (_, key, near) in wanted.into_iter().take(STARTS_PER_FRAME) {
        let (data, plan) = (terrain.0.clone(), plan.clone());
        let task = pool.spawn(async move { build_tile(&data, &plan, key, near) });
        let tile = tiles.0.entry(key).or_insert(Tile {
            entity: None,
            near: false,
            building: None,
        });
        tile.building = Some((near, task));
    }
}

fn finish_tiles(
    material: Res<ForestMaterial>,
    mut tiles: ResMut<Tiles>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut commands: Commands,
) {
    for (key, tile) in tiles.0.iter_mut() {
        let Some((near, task)) = &mut tile.building else {
            continue;
        };
        let Some(mesh) = block_on(poll_once(task)) else {
            continue;
        };
        tile.near = *near;
        tile.building = None;
        match (mesh, tile.entity) {
            (None, Some(e)) => {
                commands.entity(e).despawn();
                tile.entity = None;
            }
            (None, None) => {}
            (Some(mesh), Some(e)) => {
                commands.entity(e).insert(Mesh3d(meshes.add(mesh)));
            }
            (Some(mesh), None) => {
                tile.entity = Some(
                    commands
                        .spawn((
                            Name::new(format!("Trees {} {}", key.x, key.y)),
                            Mesh3d(meshes.add(mesh)),
                            MeshMaterial3d(material.0.clone()),
                            Transform::default(),
                        ))
                        .id(),
                );
            }
        }
    }
}

/// Мир сменился или вышли в меню: деревья прошлого мира убираются.
fn forget_old_world(
    terrain: Option<Res<Terrain>>,
    plan: Option<Res<Plan>>,
    mut built: Local<BuiltFor>,
    mut tiles: ResMut<Tiles>,
    mut commands: Commands,
) {
    if !built.changed(terrain.as_deref(), plan.as_deref()) {
        return;
    }
    for (_, tile) in tiles.0.drain() {
        if let Some(e) = tile.entity {
            commands.entity(e).despawn();
        }
    }
}

/// Сетка деревьев квадрата (`None`, если деревьев нет).
fn build_tile(terrain: &Arc<TerrainData>, plan: &Plan, key: IVec2, near: bool) -> Option<Mesh> {
    let min = key.as_vec2() * CHUNK_SIZE;
    let trees = trees_in(terrain, &plan.0, plan.index(), min.x, min.y, CHUNK_SIZE);
    if trees.is_empty() {
        return None;
    }
    let mut buf = Buf::default();
    for t in &trees {
        tree(&mut buf, t, near);
    }
    Some(buf.mesh())
}

/// Плоские треугольники: у каждого свои вершины и своя нормаль (low-poly).
#[derive(Default)]
struct Buf {
    pos: Vec<[f32; 3]>,
    normal: Vec<[f32; 3]>,
    color: Vec<[f32; 4]>,
}

impl Buf {
    fn tri(&mut self, a: Vec3, b: Vec3, c: Vec3, color: [f32; 4]) {
        let n = (b - a).cross(c - a).normalize_or(Vec3::Y);
        for p in [a, b, c] {
            self.pos.push(p.to_array());
            self.normal.push(n.to_array());
            self.color.push(color);
        }
    }

    fn mesh(self) -> Mesh {
        let n = self.pos.len() as u32;
        Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::RENDER_WORLD)
            .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, self.pos)
            .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, self.normal)
            .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, self.color)
            .with_inserted_indices(Indices::U32((0..n).collect()))
    }

    /// Кольца по высоте: (высота, радиус) снизу вверх; радиус 0 = точка.
    /// Боковые грани между соседними кольцами, `sides` граней по кругу.
    fn lathe(&mut self, base: Vec3, yaw: f32, sides: u32, rings: &[(f32, f32)], color: [f32; 4]) {
        let at = |ring: (f32, f32), i: u32| {
            let a = yaw + i as f32 / sides as f32 * std::f32::consts::TAU;
            base + Vec3::new(a.cos() * ring.1, ring.0, a.sin() * ring.1)
        };
        for w in rings.windows(2) {
            let (lo, hi) = (w[0], w[1]);
            for i in 0..sides {
                let (a0, a1) = (at(lo, i), at(lo, i + 1));
                let (b0, b1) = (at(hi, i), at(hi, i + 1));
                // Наружу смотрит сторона, обходимая против часовой снаружи.
                if hi.1 > 0.0 {
                    self.tri(a0, b0, b1, color);
                }
                if lo.1 > 0.0 {
                    self.tri(a0, b1, a1, color);
                }
            }
        }
        // Донышко, если нижнее кольцо не точка.
        if let Some(&first) = rings.first()
            && first.1 > 0.0
        {
            let c = base + Vec3::Y * first.0;
            for i in 0..sides {
                self.tri(c, at(first, i), at(first, i + 1), color);
            }
        }
    }
}

fn linear(c: [f32; 3], k: f32) -> [f32; 4] {
    Color::srgb(c[0] * k, c[1] * k, c[2] * k).to_linear().to_f32_array()
}

/// Одно дерево в сетку.
fn tree(buf: &mut Buf, t: &Tree, near: bool) {
    let shape = t.kind.shape();
    let s = t.scale;
    let base = Vec3::new(t.x, t.y, t.z);
    let (h, cb, cr, tr) = (shape.height * s, shape.crown_bottom * s, shape.crown_radius * s, shape.trunk_radius * s);
    // Немного разный оттенок у каждого дерева.
    let tint = 0.85 + 0.3 * ((mix(t.x.to_bits() as u64 ^ ((t.z.to_bits() as u64) << 32)) & 0xFF) as f32 / 255.0);
    let bark = linear([0.36, 0.26, 0.18], tint);
    match t.kind {
        TreeKind::Spruce => {
            let needles = linear([0.16, 0.33, 0.20], tint);
            if near {
                buf.lathe(base, t.yaw, 5, &[(-TRUNK_DIG, tr), (cb + 0.6, tr * 0.7)], bark);
                // Три яруса хвои, каждый выше и уже.
                let span = h - cb;
                for i in 0..3 {
                    let k = i as f32;
                    let bottom = cb + span * 0.26 * k;
                    let top = if i == 2 { h } else { bottom + span * 0.5 };
                    let r = cr * (1.0 - 0.28 * k);
                    let dark = linear([0.16, 0.33, 0.20], tint * (1.0 - 0.08 * k));
                    buf.lathe(base, t.yaw + k * 0.6, 7, &[(bottom, r), (top, 0.0)], if i == 0 { needles } else { dark });
                }
            } else {
                buf.lathe(base, t.yaw, 5, &[(cb * 0.5, cr), (h, 0.0)], needles);
            }
        }
        TreeKind::Broadleaf => {
            let leaves = linear([0.30, 0.47, 0.20], tint);
            let mid = cb + (h - cb) * 0.45;
            if near {
                buf.lathe(base, t.yaw, 5, &[(-TRUNK_DIG, tr), (mid, tr * 0.6)], bark);
                buf.lathe(
                    base,
                    t.yaw,
                    7,
                    &[
                        (cb, 0.0),
                        (cb + (h - cb) * 0.2, cr * 0.8),
                        (mid, cr),
                        (cb + (h - cb) * 0.75, cr * 0.85),
                        (h, 0.0),
                    ],
                    leaves,
                );
            } else {
                buf.lathe(base, t.yaw, 5, &[(cb, 0.0), (mid, cr), (h, 0.0)], leaves);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Грани кроны смотрят наружу.
    #[test]
    fn crown_faces_out() {
        let mut buf = Buf::default();
        let t = Tree { x: 0.0, z: 0.0, y: 0.0, kind: TreeKind::Broadleaf, scale: 1.0, yaw: 0.3 };
        tree(&mut buf, &t, true);
        assert!(!buf.pos.is_empty());
        for (p, n) in buf.pos.iter().zip(&buf.normal) {
            let out = Vec2::new(p[0], p[2]);
            if out.length() > 0.5 {
                assert!(Vec2::new(n[0], n[2]).dot(out) > 0.0, "грань внутрь в {p:?}");
            }
        }
    }
}
