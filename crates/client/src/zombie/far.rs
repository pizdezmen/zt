//! Дальние зомби: простая модель без скелета.
//!
//! Модель зомби со скелетом = около 57 сущностей (кости, сетка, плеер
//! анимации). Зомби видно на [`shared::zombie_net::ZOMBIE_VIEW_DISTANCE`]
//! (1 км), в городе это тысячи моделей и сотни тысяч сущностей. Каждый кадр
//! Bevy проходит их все: положения костей, анимация, границы, видимость.
//! Это и съедало кадр (строка «Отправка» в замерах F3).
//!
//! Поэтому дальше [`FAR_DISTANCE`] от камеры зомби рисуется одной сеткой без
//! костей, «запечённой» в позе из клипа `idle`, одна сущность на зомби.
//! Подошёл ближе: снова полная модель с анимацией и IK ног (переключение с
//! запасом [`HYSTERESIS`], чтобы на границе не моргало).
//!
//! Запекание: при загрузке модели каждого вида ставим глубоко под землёй
//! (скрытыми), включаем `idle`, через пару кадров считаем по костям, где
//! оказалась каждая вершина, и сохраняем как обычную сетку
//! ([`FarMeshes`]). Пока сетка вида не готова, такой зомби остаётся полной
//! моделью.

use bevy::camera::primitives::{Aabb, MeshAabb};
use bevy::mesh::VertexAttributeValues;
use bevy::mesh::skinning::{SkinnedMesh, SkinnedMeshInverseBindposes};
use bevy::prelude::*;
use bevy::world_serialization::WorldAssetRoot;
use shared::zombie::Zombie;

use crate::camera::GameCamera;
use crate::foot_ik::{FootIk, FootIkRig, IkLod};
use super::{HasModel, MODEL_NAME, ZombieAnimLod, ZombieAssets, view_transform};
use crate::zombie_net::Corpse;

/// Запекание простых сеток и переключение моделей, до того как зомби
/// получат полные модели (`add_models`).
pub(super) fn plugin(app: &mut App) {
    app.init_resource::<FarMeshes>().add_systems(
        Update,
        (start_bakers, bake, switch_models)
            .chain()
            .before(super::add_models)
            .run_if(resource_exists::<ZombieAssets>),
    );
}

/// Дальше этого от камеры (м) зомби простой моделью. Совпадает с
/// расстоянием, где кости и так считаются только раз в 4 кадра.
pub const FAR_DISTANCE: f32 = 120.0;
/// Запас на границе, м: простой становится полным ближе
/// `FAR_DISTANCE - HYSTERESIS`, полный простым дальше `FAR_DISTANCE`.
const HYSTERESIS: f32 = 10.0;
/// Сколько простых зомби за кадр превращать в полные (модель со скелетом
/// создаётся дорого), чтобы не было рывка, когда подходишь к толпе.
const NEAR_PER_FRAME: usize = 48;
/// Где под землёй стоят модели для запекания, м.
const BAKE_DEPTH: f32 = -2000.0;
/// Момент клипа `idle`, в котором запекаем позу, с.
const BAKE_POSE_SECS: f32 = 0.5;
/// Сколько кадров анимации ждать до запекания.
const BAKE_FRAMES: u32 = 3;

/// Простые сетки по виду зомби (по месту в `ZombieAssets::scenes`): сетка и
/// материал каждой части. Пустой список = вид ещё не запечён.
#[derive(Resource, Default)]
pub struct FarMeshes(Vec<Vec<FarPart>>);

/// Часть простой модели. Границы считаем один раз при запекании: иначе
/// Bevy считал бы их по всем вершинам у каждого нового простого зомби.
#[derive(Clone)]
struct FarPart {
    mesh: Handle<Mesh>,
    material: Handle<StandardMaterial>,
    aabb: Aabb,
}

impl FarMeshes {
    /// Все ли виды уже запечены (или не запеклись совсем).
    pub fn ready(&self) -> bool {
        !self.0.is_empty() && self.0.iter().all(|p| !p.is_empty())
    }

    fn of(&self, variant: u8) -> Option<&[FarPart]> {
        if self.0.is_empty() {
            return None;
        }
        let parts = &self.0[variant as usize % self.0.len()];
        (!parts.is_empty()).then_some(parts.as_slice())
    }
}

/// Зомби сейчас простой моделью: дочерние сущности с сетками.
#[derive(Component)]
pub struct FarModel(Vec<Entity>);

/// Модель вида `variant`, которую запекаем.
#[derive(Component)]
pub(crate) struct Baker {
    variant: usize,
    frames: u32,
}

/// Ставит модели всех видов для запекания (один раз).
fn start_bakers(
    mut commands: Commands,
    assets: Res<ZombieAssets>,
    mut far: ResMut<FarMeshes>,
    mut started: Local<bool>,
) {
    if *started {
        return;
    }
    *started = true;
    far.0 = vec![Vec::new(); assets.scenes.len()];
    for (variant, (_, scene)) in assets.scenes.iter().enumerate() {
        commands
            .spawn((
                Name::new("ZombieBaker"),
                Baker { variant, frames: 0 },
                Transform::from_xyz(0.0, BAKE_DEPTH, 0.0),
                Visibility::Hidden,
            ))
            .with_child((WorldAssetRoot(scene.clone()), Transform::default()));
    }
}

/// Включает `idle` у загрузившихся моделей для запекания и через
/// [`BAKE_FRAMES`] кадров запекает их сетки.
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
    for (root, mut baker, root_global) in &mut bakers {
        // Сцена ещё не появилась.
        let Some(player) = descendants.iter_descendants(root).find(|e| players.contains(*e)) else {
            continue;
        };
        let Ok((mut animation, has_graph)) = players.get_mut(player) else {
            continue;
        };
        if !has_graph {
            if let Some(&idle) = assets.clips.first() {
                animation.play(idle).repeat().seek_to(BAKE_POSE_SECS);
                animation.pause_all();
                commands.entity(player).insert(AnimationGraphHandle(assets.graph.clone()));
            }
            continue;
        }
        baker.frames += 1;
        if baker.frames < BAKE_FRAMES {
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
            if let Some(baked) = baked
                && let Some(aabb) = baked.get_aabb()
            {
                parts.push(FarPart {
                    mesh: meshes.add(baked),
                    material: material.0.clone(),
                    aabb,
                });
            }
        }
        if parts.is_empty() {
            warn!("Зомби вида {}: не удалось запечь простую модель", baker.variant);
        }
        if let Some(slot) = far.0.get_mut(baker.variant) {
            *slot = parts;
        }
        commands.entity(root).despawn();
    }
}

/// Сетка со скелетом → обычная сетка в позе, где матрица кости `i` =
/// `joints[i]` (уже с обратной матрицей привязки, в координатах зомби).
fn bake_mesh(mesh: &Mesh, joints: &[Mat4]) -> Option<Mesh> {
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
    Some(out)
}

/// Дальние зомби становятся простыми, ближние полными. Новым зомби сразу
/// простая модель, если далеко; полную ставит `add_models` (идёт следом).
#[allow(clippy::type_complexity)]
fn switch_models(
    mut commands: Commands,
    lod: Res<ZombieAnimLod>,
    far: Res<FarMeshes>,
    cameras: Query<&GlobalTransform, With<GameCamera>>,
    zombies: Query<
        (Entity, &Zombie, Option<&Children>, Has<HasModel>, Option<&FarModel>),
        Without<Corpse>,
    >,
    names: Query<&Name>,
) {
    let eye = cameras.iter().next().map(|c| c.translation());
    let mut to_near = 0;
    for (entity, zombie, children, has_model, far_model) in &zombies {
        let distance = eye.map_or(0.0, |eye| eye.distance(zombie.position));
        let parts = far.of(zombie.variant);
        let want_far = lod.far_models
            && parts.is_some()
            && match far_model {
                Some(_) => distance > FAR_DISTANCE - HYSTERESIS,
                None => distance > FAR_DISTANCE,
            };
        match (far_model, want_far) {
            // Простой подошёл близко: убираем сетки, полную модель поставит
            // `add_models`.
            (Some(model), false) => {
                if to_near == NEAR_PER_FRAME {
                    continue;
                }
                to_near += 1;
                for part in &model.0 {
                    commands.entity(*part).despawn();
                }
                commands.entity(entity).remove::<FarModel>();
            }
            // Полный (или новый) ушёл далеко.
            (None, true) => {
                let Some(parts) = parts else {
                    continue;
                };
                let mut e = commands.entity(entity);
                if has_model {
                    for child in children.into_iter().flatten() {
                        if names.get(*child).is_ok_and(|n| n.as_str() == MODEL_NAME) {
                            commands.entity(*child).despawn();
                        }
                    }
                    e = commands.entity(entity);
                    e.remove::<(HasModel, IkLod, FootIkRig, FootIk)>();
                } else {
                    e.insert((view_transform(zombie), Visibility::default()));
                }
                let mut spawned = Vec::with_capacity(parts.len());
                e.with_children(|parent| {
                    for part in parts {
                        spawned.push(
                            parent
                                .spawn((
                                    Mesh3d(part.mesh.clone()),
                                    MeshMaterial3d(part.material.clone()),
                                    part.aabb,
                                    Transform::default(),
                                ))
                                .id(),
                        );
                    }
                });
                e.insert(FarModel(spawned));
            }
            _ => {}
        }
    }
}
