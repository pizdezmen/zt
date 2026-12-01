//! Простые модели зомби: одна сетка без скелета вместо полной модели.
//!
//! Полная модель зомби со скелетом = около 57 сущностей (кости, сетка, плеер
//! анимации), и каждый кадр Bevy проходит их все: анимация, положения
//! костей, границы, видимость. Тысяча полных моделей стоит больше, чем вся
//! остальная игра (строка «Отправка» в замерах F3).
//!
//! Поэтому полную модель получают только ближние зомби: не дальше
//! [`FAR_DISTANCE`] от камеры и не больше [`NEAR_BUDGET`] ближайших. Остальные
//! рисуются простой моделью: одна сетка, запечённая заранее в позах клипов
//! (см. `bake.rs`). Идущий или бегущий простой зомби меняет сетку на
//! следующий кадр клипа, стоящий стоит в позе `idle`.
//!
//! На границе переключение с запасом ([`HYSTERESIS`], [`BUDGET_HYSTERESIS`]),
//! чтобы не моргало. Пока сетки вида не запечены, такой зомби остаётся
//! полной моделью.

use bevy::prelude::*;
use shared::zombie::Zombie;

use super::bake::{FRAMES, FarMeshes, pose};
use super::{HasModel, IDLE, MODEL_NAME, ZombieAnimLod, ZombieAssets, clip_and_rate, view_transform};
use crate::camera::GameCamera;
use crate::foot_ik::{FootIk, FootIkRig, IkLod};
use crate::zombie_net::Corpse;

/// Переключение моделей до того, как зомби получат полные модели
/// (`add_models`), и смена кадров у простых.
pub(super) fn plugin(app: &mut App) {
    app.add_systems(
        Update,
        (switch_models.before(super::add_models), animate_far).run_if(resource_exists::<ZombieAssets>),
    );
}

/// Дальше этого от камеры (м) зомби всегда простой моделью.
pub const FAR_DISTANCE: f32 = 120.0;
/// Запас на границе, м: простой становится полным ближе
/// `FAR_DISTANCE - HYSTERESIS`, полный простым дальше `FAR_DISTANCE`.
const HYSTERESIS: f32 = 10.0;
/// Полных моделей не больше стольких ближайших к камере зомби. Толпа в
/// 10 тысяч рядом с игроком: полные только у передних, задние простые.
pub const NEAR_BUDGET: usize = 250;
/// Запас для ограничения [`NEAR_BUDGET`]: полный остаётся полным, пока он
/// среди стольких ближайших (на пятую часть больше), чтобы не моргал.
const BUDGET_KEEP: usize = NEAR_BUDGET + NEAR_BUDGET / 5;
/// Сколько простых зомби за кадр превращать в полные (модель со скелетом
/// создаётся дорого), чтобы не было рывка, когда подходишь к толпе.
const NEAR_PER_FRAME: usize = 48;

/// Зомби с сервера выбран для полной модели, `add_models` её поставит.
#[derive(Component)]
pub(super) struct WantsFull;

/// Зомби сейчас простой моделью: дочерние сущности с сетками, какая поза
/// показана и где он в клипе.
#[derive(Component)]
pub struct FarModel {
    parts: Vec<Entity>,
    pose: usize,
    clip: usize,
    /// Время в клипе, с.
    time: f32,
}

/// Расстояние до `n`-го ближайшего зомби (бесконечность, если их меньше).
fn nth_distance(distances: &mut [f32], n: usize) -> f32 {
    if distances.len() <= n {
        return f32::INFINITY;
    }
    *distances.select_nth_unstable_by(n, f32::total_cmp).1
}

/// До каких расстояний зомби может стать полным и остаться полным.
#[derive(Clone, Copy, Debug)]
struct Limits {
    enter: f32,
    keep: f32,
}

impl Limits {
    fn of(distances: &mut [f32]) -> Self {
        let keep = nth_distance(distances, BUDGET_KEEP).min(FAR_DISTANCE);
        let enter = nth_distance(distances, NEAR_BUDGET).min(FAR_DISTANCE - HYSTERESIS);
        Self { enter, keep }
    }

    /// Полным ли быть зомби на расстоянии `distance`.
    fn wants_full(self, distance: f32, now_full: bool) -> bool {
        if now_full { distance <= self.keep } else { distance < self.enter }
    }
}

/// Дальние и лишние зомби становятся простыми, ближние полными. Новым
/// зомби сразу простая модель, если им не положена полная; полную ставит
/// `add_models` (идёт следом).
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
    let distance = |z: &Zombie| eye.map_or(0.0, |eye| eye.distance(z.position));
    let mut distances: Vec<f32> = zombies.iter().map(|(_, z, ..)| distance(z)).collect();
    let limits = Limits::of(&mut distances);

    let mut to_near = 0;
    for (entity, zombie, children, has_model, far_model) in &zombies {
        let parts = far.parts(zombie.variant, pose(IDLE, 0));
        let want_far =
            lod.far_models && parts.is_some() && !limits.wants_full(distance(zombie), far_model.is_none());
        match (far_model, want_far) {
            // Новому зомби положена полная модель: её поставит `add_models`
            // (только тем, кого выбрали здесь). Пока простые модели не
            // запечены (первую секунду), новые ждут без модели: иначе толпа
            // на старте вся встала бы полными.
            (None, false) if !has_model => {
                if !lod.far_models || far.ready() {
                    commands.entity(entity).insert(WantsFull);
                }
            }
            // Простой подошёл близко: убираем сетки, полную модель поставит
            // `add_models`.
            (Some(model), false) => {
                if to_near == NEAR_PER_FRAME {
                    continue;
                }
                to_near += 1;
                for part in &model.parts {
                    commands.entity(*part).despawn();
                }
                commands.entity(entity).remove::<FarModel>().insert(WantsFull);
            }
            // Полный (или новый) ушёл далеко или стал лишним.
            (None, true) => {
                let Some(parts) = parts else {
                    continue;
                };
                if has_model {
                    for child in children.into_iter().flatten() {
                        if names.get(*child).is_ok_and(|n| n.as_str() == MODEL_NAME) {
                            commands.entity(*child).despawn();
                        }
                    }
                    commands.entity(entity).remove::<(HasModel, IkLod, FootIkRig, FootIk)>();
                } else {
                    commands.entity(entity).insert((view_transform(zombie), Visibility::default()));
                }
                let mut spawned = Vec::with_capacity(parts.len());
                commands.entity(entity).with_children(|parent| {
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
                // Вразнобой, чтобы толпа не шагала в ногу.
                let time = (entity.index_u32() % 97) as f32 * 0.1;
                commands.entity(entity).insert(FarModel {
                    parts: spawned,
                    pose: pose(IDLE, 0),
                    clip: IDLE,
                    time,
                });
            }
            _ => {}
        }
    }
}

/// Простые зомби «идут»: время в клипе по скорости тела, сетка = ближайший
/// запечённый кадр. Сетка меняется, только когда сменился кадр.
fn animate_far(
    time: Res<Time>,
    far: Res<FarMeshes>,
    mut zombies: Query<(&Zombie, &mut FarModel)>,
    mut parts: Query<(&mut Mesh3d, &mut bevy::camera::primitives::Aabb)>,
) {
    let dt = time.delta_secs();
    for (zombie, mut model) in &mut zombies {
        let (clip, rate) = clip_and_rate(zombie);
        model.clip = clip;
        let duration = far.duration(clip);
        let frame = if duration > 0.0 && clip != IDLE {
            model.time = (model.time + dt * rate).rem_euclid(duration);
            (model.time / duration * FRAMES as f32) as usize
        } else {
            0
        };
        let wanted = pose(clip, frame);
        if wanted == model.pose {
            continue;
        }
        let Some(new_parts) = far.parts(zombie.variant, wanted) else {
            continue;
        };
        model.pose = wanted;
        for (entity, part) in model.parts.iter().zip(new_parts) {
            if let Ok((mut mesh, mut aabb)) = parts.get_mut(*entity) {
                mesh.0 = part.mesh.clone();
                *aabb = part.aabb;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn budget_keeps_nearest() {
        // Мало зомби: ограничение только по расстоянию.
        let limits = Limits::of(&mut vec![5.0; 10]);
        assert!(limits.wants_full(FAR_DISTANCE - HYSTERESIS - 1.0, false));
        assert!(!limits.wants_full(FAR_DISTANCE - 1.0, false));
        assert!(limits.wants_full(FAR_DISTANCE - 1.0, true));
        assert!(!limits.wants_full(FAR_DISTANCE + 1.0, true));
        // Много: новые полные только среди NEAR_BUDGET ближайших, а полные
        // держатся, пока среди BUDGET_KEEP ближайших.
        let mut many: Vec<f32> = (0..1000).map(|i| i as f32 * 0.1).collect();
        let limits = Limits::of(&mut many);
        let at = |rank: usize| rank as f32 * 0.1;
        assert!(limits.wants_full(at(NEAR_BUDGET - 1), false));
        assert!(!limits.wants_full(at(NEAR_BUDGET + 1), false));
        assert!(limits.wants_full(at(NEAR_BUDGET + 1), true));
        assert!(!limits.wants_full(at(BUDGET_KEEP + 1), true));
    }
}
