//! Запекание простых моделей зомби: сетки без скелета в позах из клипов.
//!
//! Модели каждого вида (по одной на клип) ставим глубоко под землёй
//! (скрытыми) и по очереди ставим в позы: одна из `idle` и по [`FRAMES`]
//! кадров шага и бега.
//! В каждой позе через пару кадров считаем по костям, где оказалась каждая
//! вершина, и сохраняем как обычную сетку ([`FarMeshes`]). Простая модель
//! потом «идёт», меняя сетку на следующий кадр клипа (см. `far.rs`).
//!
//! Сетки хранятся только в видеокарте (в памяти игры их нет), границы
//! посчитаны заранее: смена сетки зомби тогда почти ничего не стоит.

use bevy::asset::RenderAssetUsages;
use bevy::camera::primitives::{Aabb, MeshAabb};
use bevy::shape::Aabb3d;
use bevy::mesh::VertexAttributeValues;
use bevy::mesh::skinning::{SkinnedMesh, SkinnedMeshInverseBindposes};
use bevy::prelude::*;
use bevy::world_serialization::WorldAssetRoot;

use super::{IDLE, RUN, WALK, ZombieAssets};

/// Запекание идёт само, как только загрузились модели зомби.
pub(super) fn plugin(app: &mut App) {
    app.init_resource::<FarMeshes>().add_systems(
        Update,
        (start_bakers, bake).chain().run_if(resource_exists::<ZombieAssets>),
    );
}

/// Кадров на клип шага и бега.
pub(super) const FRAMES: usize = 8;
/// Всего поз: `idle`, шаг, бег.
const POSES: usize = 1 + 2 * FRAMES;
/// Где под землёй стоят модели для запекания, м.
const BAKE_DEPTH: f32 = -2000.0;
/// Момент клипа `idle`, в котором запекаем позу, с.
const IDLE_POSE_SECS: f32 = 0.5;
/// Сколько кадров ждать после смены позы: анимация и положения костей
/// считаются в конце кадра, в следующем кадре уже можно печь.
const BAKE_FRAMES: u32 = 1;

/// Часть простой модели в одной позе.
#[derive(Clone)]
pub(super) struct FarPart {
    pub(super) mesh: Handle<Mesh>,
    pub(super) material: Handle<StandardMaterial>,
    pub(super) aabb: Aabb,
}

/// Позы одного вида: `poses[pose][часть]`, номер позы из [`pose`].
#[derive(Clone, Default)]
pub(super) struct FarVariant {
    poses: Vec<Vec<FarPart>>,
    /// Сколько поз ещё не запечено.
    pending: usize,
    /// Запекание закончено (даже если не получилось).
    done: bool,
}

/// Простые модели по виду зомби (по месту в `ZombieAssets::scenes`) и
/// длительность клипов шага и бега.
#[derive(Resource, Default)]
pub struct FarMeshes {
    variants: Vec<FarVariant>,
    /// Длительность клипа по номеру клипа (`IDLE`, `WALK`, `RUN`), с.
    durations: [f32; 3],
}

impl FarMeshes {
    /// Все ли виды уже запечены (или не запеклись совсем).
    pub fn ready(&self) -> bool {
        !self.variants.is_empty() && self.variants.iter().all(|v| v.done)
    }

    /// Части модели вида `variant` в позе `pose`, если вид запечён.
    pub(super) fn parts(&self, variant: u8, pose: usize) -> Option<&[FarPart]> {
        if self.variants.is_empty() {
            return None;
        }
        let v = &self.variants[variant as usize % self.variants.len()];
        let parts = v.poses.get(pose).or_else(|| v.poses.first())?;
        (v.done && !parts.is_empty()).then_some(parts.as_slice())
    }

    /// Длительность клипа (`IDLE`, `WALK`, `RUN`), с.
    pub(super) fn duration(&self, clip: usize) -> f32 {
        self.durations.get(clip).copied().unwrap_or(0.0)
    }
}

/// Номер позы: кадр `frame` клипа `clip` (`IDLE` всегда одна поза).
pub(super) fn pose(clip: usize, frame: usize) -> usize {
    match clip {
        WALK => 1 + frame % FRAMES,
        RUN => 1 + FRAMES + frame % FRAMES,
        _ => 0,
    }
}

/// Клип и момент в нём для позы `pose`.
fn pose_moment(pose: usize, durations: &[f32; 3]) -> (usize, f32) {
    match pose {
        0 => (IDLE, IDLE_POSE_SECS),
        p if p <= FRAMES => (WALK, durations[WALK] * (p - 1) as f32 / FRAMES as f32),
        p => (RUN, durations[RUN] * (p - 1 - FRAMES) as f32 / FRAMES as f32),
    }
}

/// Модель вида `variant`, которую запекаем: позы одного клипа по
/// очереди (у каждого вида три модели, по клипу, чтобы было быстрее),
/// какая сейчас и сколько кадров она уже стоит.
#[derive(Component)]
struct Baker {
    variant: usize,
    poses: Vec<usize>,
    next: usize,
    frames: u32,
}

/// Ставит модели всех видов для запекания (один раз).
fn start_bakers(
    mut commands: Commands,
    assets: Res<ZombieAssets>,
    graphs: Res<Assets<AnimationGraph>>,
    clips: Res<Assets<AnimationClip>>,
    mut far: ResMut<FarMeshes>,
    mut started: Local<bool>,
) {
    if *started {
        return;
    }
    // Длительности клипов: клипы должны уже загрузиться.
    let mut durations = [0.0; 3];
    for clip in [IDLE, WALK, RUN] {
        let Some(node) = assets.by_clip[clip] else {
            continue;
        };
        let handle = match graphs.get(&assets.graph).and_then(|g| g.get(node)).map(|n| &n.node_type) {
            Some(AnimationNodeType::Clip(handle)) => handle,
            _ => continue,
        };
        let Some(clip_asset) = clips.get(handle) else {
            return;
        };
        durations[clip] = clip_asset.duration();
    }
    *started = true;
    far.durations = durations;
    far.variants = vec![
        FarVariant {
            poses: vec![Vec::new(); POSES],
            pending: POSES,
            done: false,
        };
        assets.scenes.len()
    ];
    let clip_poses = [vec![pose(IDLE, 0)], (0..FRAMES).map(|f| pose(WALK, f)).collect(), (0..FRAMES).map(|f| pose(RUN, f)).collect()];
    for (variant, (_, scene)) in assets.scenes.iter().enumerate() {
        for poses in &clip_poses {
            commands
                .spawn((
                    Name::new("ZombieBaker"),
                    Baker {
                        variant,
                        poses: poses.clone(),
                        next: 0,
                        frames: 0,
                    },
                    Transform::from_xyz(0.0, BAKE_DEPTH, 0.0),
                    Visibility::Hidden,
                ))
                .with_child((WorldAssetRoot(scene.clone()), Transform::default()));
        }
    }
}

/// Ставит модели для запекания в позы по очереди и запекает каждую.
#[allow(clippy::too_many_arguments)]
fn bake(
    mut commands: Commands,
    assets: Res<ZombieAssets>,
    mut bakers: Query<(Entity, &mut Baker, &GlobalTransform)>,
    descendants: Query<&Children>,
    mut players: Query<(&mut AnimationPlayer, Has<AnimationGraphHandle>)>,
    skinned: Query<(&Mesh3d, &MeshMaterial3d<StandardMaterial>, &SkinnedMesh)>,
    globals: Query<&GlobalTransform>,
    bindposes: Res<Assets<SkinnedMeshInverseBindposes>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut far: ResMut<FarMeshes>,
) {
    let durations = far.durations;
    for (root, mut baker, root_global) in &mut bakers {
        // Сцена ещё не появилась.
        let Some(player) = descendants.iter_descendants(root).find(|e| players.contains(*e)) else {
            continue;
        };
        let Ok((mut animation, has_graph)) = players.get_mut(player) else {
            continue;
        };
        if !has_graph {
            commands.entity(player).insert(AnimationGraphHandle(assets.graph.clone()));
        }
        if baker.frames == 0 {
            // Новая поза: клип с нужного места, стоит.
            let (clip, at) = pose_moment(baker.poses[baker.next], &durations);
            let node = assets.by_clip[clip].or(assets.by_clip[IDLE]);
            animation.stop_all();
            if let Some(node) = node {
                animation.play(node).seek_to(at);
                animation.pause_all();
            }
        }
        baker.frames += 1;
        if baker.frames <= BAKE_FRAMES {
            continue;
        }
        let to_local = root_global.to_matrix().inverse();
        let mut parts = Vec::new();
        for entity in descendants.iter_descendants(root) {
            let Ok((mesh, material, skin)) = skinned.get(entity) else {
                continue;
            };
            let Some(inverse) = bindposes.get(&skin.inverse_bindposes) else {
                continue;
            };
            let joints: Option<Vec<Mat4>> = skin
                .joints
                .iter()
                .zip(inverse.iter())
                .map(|(joint, inverse)| globals.get(*joint).ok().map(|g| to_local * g.to_matrix() * *inverse))
                .collect();
            let baked = joints.and_then(|joints| meshes.get(&mesh.0).and_then(|m| bake_mesh(m, &joints)));
            if let Some((baked, aabb)) = baked {
                parts.push(FarPart {
                    mesh: meshes.add(baked),
                    material: material.0.clone(),
                    aabb,
                });
            }
        }
        let pose_index = baker.poses[baker.next];
        baker.next += 1;
        baker.frames = 0;
        if baker.next == baker.poses.len() {
            commands.entity(root).despawn();
        }
        let Some(slot) = far.variants.get_mut(baker.variant) else {
            continue;
        };
        slot.poses[pose_index] = parts;
        slot.pending -= 1;
        if slot.pending == 0 {
            slot.done = true;
            if slot.poses.iter().any(Vec::is_empty) {
                warn!("Зомби вида {}: не удалось запечь простую модель", baker.variant);
                slot.poses.clear();
            }
        }
    }
}

/// Сетка со скелетом → обычная сетка в позе, где матрица кости `i` =
/// `joints[i]` (уже с обратной матрицей привязки, в координатах зомби).
/// Вместе с границами сетки.
fn bake_mesh(mesh: &Mesh, joints: &[Mat4]) -> Option<(Mesh, Aabb)> {
    let Ok(VertexAttributeValues::Float32x3(positions)) = mesh.try_attribute(Mesh::ATTRIBUTE_POSITION) else {
        return None;
    };
    let indices: Vec<[u16; 4]> = match mesh.try_attribute(Mesh::ATTRIBUTE_JOINT_INDEX).ok()? {
        VertexAttributeValues::Uint16x4(v) => v.clone(),
        VertexAttributeValues::Uint8x4(v) => v.iter().map(|j| j.map(u16::from)).collect(),
        _ => return None,
    };
    let Ok(VertexAttributeValues::Float32x4(weights)) = mesh.try_attribute(Mesh::ATTRIBUTE_JOINT_WEIGHT) else {
        return None;
    };
    if indices.len() != positions.len() || weights.len() != positions.len() {
        return None;
    }
    let skin: Vec<Mat4> = indices
        .iter()
        .zip(weights)
        .map(|(index, weight)| {
            let mut m = Mat4::ZERO;
            for k in 0..4 {
                if weight[k] != 0.0 {
                    m += *joints.get(index[k] as usize).unwrap_or(&Mat4::IDENTITY) * weight[k];
                }
            }
            m
        })
        .collect();
    let mut out = mesh.clone();
    let new_positions: Vec<[f32; 3]> = positions
        .iter()
        .zip(&skin)
        .map(|(p, m)| m.transform_point3(Vec3::from(*p)).to_array())
        .collect();
    out.try_insert_attribute(Mesh::ATTRIBUTE_POSITION, new_positions).ok()?;
    if let Ok(VertexAttributeValues::Float32x3(normals)) = mesh.try_attribute(Mesh::ATTRIBUTE_NORMAL) {
        let normals: Vec<[f32; 3]> = normals
            .iter()
            .zip(&skin)
            .map(|(n, m)| m.transform_vector3(Vec3::from(*n)).normalize_or(Vec3::Y).to_array())
            .collect();
        out.try_insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals).ok()?;
    }
    if let Ok(VertexAttributeValues::Float32x4(tangents)) = mesh.try_attribute(Mesh::ATTRIBUTE_TANGENT) {
        let tangents: Vec<[f32; 4]> = tangents
            .iter()
            .zip(&skin)
            .map(|(t, m)| {
                let v = m.transform_vector3(Vec3::new(t[0], t[1], t[2])).normalize_or(Vec3::X);
                [v.x, v.y, v.z, t[3]]
            })
            .collect();
        out.try_insert_attribute(Mesh::ATTRIBUTE_TANGENT, tangents).ok()?;
    }
    out.try_remove_attribute(Mesh::ATTRIBUTE_JOINT_INDEX).ok()?;
    out.try_remove_attribute(Mesh::ATTRIBUTE_JOINT_WEIGHT).ok()?;
    out.final_aabb = None;
    let aabb = out.get_aabb()?;
    // Границы готовы: Bevy не будет пересчитывать их по вершинам, а копия
    // сетки в памяти игры не нужна.
    out.final_aabb = Some(Aabb3d::new(aabb.center, aabb.half_extents));
    out.asset_usage = RenderAssetUsages::RENDER_WORLD;
    Some((out, aabb))
}
