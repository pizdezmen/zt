//! IK ног: ступни встают точно на землю.
//!
//! Анимация ставит ступни так, будто земля ровная. На склоне, на кочке или
//! на ступеньке одна нога тогда висит в воздухе, а другая уходит в землю.
//! Здесь после анимации каждая нога подстраивается под землю под своей
//! ступнёй:
//! - таз опускается настолько, чтобы до земли дотянулась нижняя нога;
//! - бедро и голень поворачиваются так, чтобы щиколотка оказалась над
//!   землёй на той же высоте, что в анимации (поднятая в шаге нога остаётся
//!   поднятой);
//! - стопа ложится по наклону земли.
//!
//! В прыжке, в падении, в кувырке, в подкате и ползком IK плавно выключается:
//! там ноги ведёт анимация.
//!
//! Работает для любого персонажа с [`FootIkRig`]: и для игрока (скелет
//! Mixamo), и для зомби (скелет Synty).

use avian3d::prelude::*;
use bevy::prelude::*;
use shared::ground::ground_below;
use shared::physics::GameLayer;
use shared::terrain::Terrain;
use shared::seat::Seated;
use shared::zombie::Zombie;
use shared::{Action, MotionState, Stance};

/// Что IK ног положено в этом кадре (пишет тот, кто решает, насколько
/// подробно рисовать модель, например зомби вдали). Нет компонента: всё.
#[derive(Component, Debug, Clone, Copy)]
pub struct IkLod {
    /// Кости посчитаны анимацией в этом кадре.
    pub animated: bool,
    /// Достаточно близко для IK ног.
    pub ik: bool,
}

impl Default for IkLod {
    fn default() -> Self {
        Self { animated: true, ik: true }
    }
}

pub struct FootIkPlugin;

/// IK ног (после него можно двигать другие кости, например руки).
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct FootIkSystems;

impl Plugin for FootIkPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(
            PostUpdate,
            (find_leg_bones, solve_feet)
                .chain()
                .in_set(FootIkSystems)
                .after(TransformSystems::Propagate),
        );
    }
}

/// Насколько таз может опуститься, чтобы достать ногой до земли, м.
const MAX_PELVIS_DROP: f32 = 0.45;
/// Как быстро таз догоняет нужную высоту (чем больше, тем резче).
const PELVIS_SPEED: f32 = 12.0;
/// Как быстро IK включается и выключается.
const WEIGHT_SPEED: f32 = 8.0;
/// Выше этого над землёй щиколотка считается в шаге, стопа по склону
/// не ложится, м.
const FOOT_LIFTED: f32 = 0.25;

/// Кости одной ноги.
#[derive(Clone, Copy, Debug)]
struct Leg {
    thigh: Entity,
    shin: Entity,
    foot: Entity,
}

/// Состояние IK у персонажа.
#[derive(Component, Debug)]
pub struct FootIk {
    /// Сущность модели (её сдвигаем вниз вместе с тазом).
    model: Entity,
    legs: [Leg; 2],
    /// 0 = ноги как в анимации, 1 = ноги на земле.
    weight: f32,
    /// Насколько опущен таз, м (0 или меньше).
    pelvis: f32,
}

/// Скелет модели: по нему ищем кости ног.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Skeleton {
    /// Игрок (Mixamo).
    Mixamo,
    /// Зомби (Synty).
    Synty,
}

impl Skeleton {
    /// Имена костей бедра, голени и стопы.
    fn leg_bones(self, left: bool) -> [String; 3] {
        match self {
            Skeleton::Mixamo => {
                let side = if left { "Left" } else { "Right" };
                [
                    format!("mixamorig:{side}UpLeg"),
                    format!("mixamorig:{side}Leg"),
                    format!("mixamorig:{side}Foot"),
                ]
            }
            Skeleton::Synty => {
                let side = if left { "L" } else { "R" };
                [
                    format!("UpperLeg_{side}"),
                    format!("LowerLeg_{side}"),
                    format!("Ankle_{side}"),
                ]
            }
        }
    }
}

/// Персонажу нужен IK ног. `model` = имя дочерней сущности с моделью
/// (её сдвигаем вниз вместе с тазом), модель смотрит в свою +Z.
#[derive(Component, Clone, Copy, Debug)]
pub struct FootIkRig {
    pub model: &'static str,
    pub skeleton: Skeleton,
}

/// Когда модель персонажа загрузилась, находим кости ног.
fn find_leg_bones(
    mut commands: Commands,
    rigs: Query<(Entity, &Children, &FootIkRig), Without<FootIk>>,
    descendants: Query<&Children>,
    names: Query<&Name>,
) {
    for (owner, children, rig) in &rigs {
        let Some(model) = children
            .iter()
            .find(|c| names.get(*c).is_ok_and(|n| n.as_str() == rig.model))
        else {
            continue;
        };
        let find = |bone: &str| {
            descendants
                .iter_descendants(model)
                .find(|e| names.get(*e).is_ok_and(|n| n.as_str() == bone))
        };
        let leg = |left: bool| {
            let [thigh, shin, foot] = rig.skeleton.leg_bones(left);
            Some(Leg {
                thigh: find(&thigh)?,
                shin: find(&shin)?,
                foot: find(&foot)?,
            })
        };
        let (Some(left), Some(right)) = (leg(true), leg(false)) else {
            continue;
        };
        commands.entity(owner).insert(FootIk {
            model,
            legs: [left, right],
            weight: 0.0,
            pelvis: 0.0,
        });
    }
}

/// Когда IK должен работать.
fn wants_ik(state: &MotionState) -> bool {
    let busy_legs = state.action.is_some_and(|a| {
        matches!(
            a.action,
            Action::Jump | Action::RunningJump | Action::Roll | Action::Slide | Action::Kick
        )
    });
    state.air_time == 0.0 && !busy_legs && state.stance != Stance::Prone
}

fn solve_feet(
    time: Res<Time>,
    terrain: Option<Res<Terrain>>,
    spatial: SpatialQuery,
    mut rigs: Query<(
        &Transform,
        Option<&MotionState>,
        Option<&Zombie>,
        Option<&IkLod>,
        Has<Seated>,
        &mut FootIk,
    )>,
    mut transforms: Query<(&mut Transform, &mut GlobalTransform), Without<FootIk>>,
    parents: Query<&ChildOf>,
    children: Query<&Children>,
) {
    let dt = time.delta_secs();
    let filter = SpatialQueryFilter::from_mask(GameLayer::World);
    for (root_tf, state, zombie, lod, seated, mut ik) in &mut rigs {
        // Кости зомби в этом кадре не считались (далеко или не видно):
        // ноги остаются как были.
        if lod.is_some_and(|l| !l.animated) {
            continue;
        }
        let near = lod.is_none_or(|l| l.ik);
        let wanted = near
            && match (state, zombie) {
                // В машине ноги не на земле.
                _ if seated => false,
                (Some(state), _) => wants_ik(state),
                (None, Some(zombie)) => !zombie.airborne,
                // Пробный зомби у клиента всегда стоит на земле.
                (None, None) => true,
            };
        let target_weight = if wanted { 1.0 } else { 0.0 };
        ik.weight += (target_weight - ik.weight) * (1.0 - (-WEIGHT_SPEED * dt).exp());
        if seated {
            ik.weight = 0.0;
        }
        // IK выключился совсем: лучи в землю не нужны, таз на место.
        if !wanted && ik.weight < 0.001 {
            if ik.pelvis != 0.0 {
                ik.pelvis = 0.0;
                if let Ok((mut model_tf, _)) = transforms.get_mut(ik.model) {
                    model_tf.translation.y = 0.0;
                }
            }
            continue;
        }
        let root_y = root_tf.translation.y;
        // Модель смотрит в свою +Z, значит её «вправо» это -X.
        let Ok((_, model_global)) = transforms.get(ik.model) else {
            continue;
        };
        let right = model_global.to_scale_rotation_translation().1 * Vec3::NEG_X;

        // Где ступни по анимации и где под ними земля.
        let mut plans = Vec::with_capacity(2);
        for leg in ik.legs {
            let Ok([(_, thigh), (_, shin), (_, foot)]) =
                transforms.get_many([leg.thigh, leg.shin, leg.foot])
            else {
                return;
            };
            let a = thigh.translation();
            let b = shin.translation();
            let c = foot.translation();
            // Высота щиколотки над ровной землёй в анимации (без опущенного таза).
            let lift = c.y - ik.pelvis - root_y;
            // Земля под ступнёй: луч в физику с 0,7 м выше на 1,8 м вниз.
            let Some((ground, normal)) =
                ground_below(&spatial, terrain.as_deref(), c, 0.7, 1.8, &filter)
            else {
                return;
            };
            let target_y = ground + lift;
            plans.push((leg, a, b, c, lift, target_y, normal));
        }

        // Таз опускаем под нижнюю ногу (вверх не поднимаем: нога согнётся).
        let drop = plans
            .iter()
            .map(|&(_, _, _, c, _, target_y, _)| target_y - (c.y - ik.pelvis))
            .fold(0.0f32, f32::min)
            .max(-MAX_PELVIS_DROP)
            * ik.weight;
        // Новая высота таза попадёт на экран со следующего кадра (модель
        // сдвигается до расчёта костей), ноги считаем по тому, что есть сейчас.
        ik.pelvis += (drop - ik.pelvis) * (1.0 - (-PELVIS_SPEED * dt).exp());
        if let Ok((mut model_tf, _)) = transforms.get_mut(ik.model) {
            model_tf.translation.y = ik.pelvis;
        }
        if ik.weight < 0.001 {
            continue;
        }

        for (leg, a, b, c, lift, target_y, normal) in plans {
            let target = Vec3::new(c.x, c.y + (target_y - c.y) * ik.weight, c.z);
            let (hip, knee) = solve_two_bone(a, b, c, target, right);
            // Стопа по склону, только когда она у земли.
            let on_ground = (1.0 - lift / FOOT_LIFTED).clamp(0.0, 1.0) * ik.weight;
            let slope = Quat::IDENTITY.slerp(Quat::from_rotation_arc(Vec3::Y, normal), on_ground);
            set_leg(
                &mut transforms,
                &parents,
                &children,
                leg,
                hip,
                knee,
                slope,
            );
        }
    }
}

/// Поворачивает кости ноги на поворот бедра `hip` и колена `knee` (в мире),
/// стопу дополнительно на `foot_extra`, и пересчитывает мировые позиции
/// костей ноги и всего, что ниже них.
fn set_leg(
    transforms: &mut Query<(&mut Transform, &mut GlobalTransform), Without<FootIk>>,
    parents: &Query<&ChildOf>,
    children: &Query<&Children>,
    leg: Leg,
    hip: Quat,
    knee: Quat,
    foot_extra: Quat,
) {
    let world_rot = |q: &Query<(&mut Transform, &mut GlobalTransform), Without<FootIk>>, e: Entity| {
        q.get(e).map(|(_, g)| g.to_scale_rotation_translation().1).unwrap_or_default()
    };
    let thigh_rot = world_rot(transforms, leg.thigh);
    let shin_rot = world_rot(transforms, leg.shin);
    let foot_rot = world_rot(transforms, leg.foot);
    let Ok(thigh_parent) = parents.get(leg.thigh).map(|p| p.parent()) else {
        return;
    };
    let parent_rot = world_rot(transforms, thigh_parent);

    let new_thigh = hip * thigh_rot;
    let new_shin = hip * knee * shin_rot;
    let new_foot = foot_extra * hip * knee * foot_rot;

    if let Ok((mut tf, _)) = transforms.get_mut(leg.thigh) {
        tf.rotation = parent_rot.inverse() * new_thigh;
    }
    if let Ok((mut tf, _)) = transforms.get_mut(leg.shin) {
        tf.rotation = new_thigh.inverse() * new_shin;
    }
    if let Ok((mut tf, _)) = transforms.get_mut(leg.foot) {
        tf.rotation = new_shin.inverse() * new_foot;
    }

    // Мировые положения ноги и всего ниже: родитель * своё.
    let Ok((_, parent_global)) = transforms.get(thigh_parent) else {
        return;
    };
    let parent_global = *parent_global;
    recompute(transforms, children, leg.thigh, parent_global);
}

fn recompute(
    transforms: &mut Query<(&mut Transform, &mut GlobalTransform), Without<FootIk>>,
    children: &Query<&Children>,
    entity: Entity,
    parent: GlobalTransform,
) {
    let Ok((tf, mut global)) = transforms.get_mut(entity) else {
        return;
    };
    let new_global = parent.mul_transform(*tf);
    *global = new_global;
    if let Ok(kids) = children.get(entity) {
        for kid in kids.iter() {
            recompute(transforms, children, kid, new_global);
        }
    }
}

/// Решатель «две кости»: бедро в `a`, колено в `b`, щиколотка в `c`.
/// Возвращает повороты в мире: сначала голень поворачивается на `knee`
/// вокруг колена, потом вся нога на `hip` вокруг бедра, и щиколотка
/// оказывается в `target` (или как можно ближе, если нога не достаёт).
/// Колено гнётся в той же плоскости, что и в анимации; если нога прямая,
/// гнётся вокруг `bend_axis` (ось «вправо» персонажа).
pub fn solve_two_bone(a: Vec3, b: Vec3, c: Vec3, target: Vec3, bend_axis: Vec3) -> (Quat, Quat) {
    let upper = (b - a).length();
    let lower = (c - b).length();
    if upper < 1e-5 || lower < 1e-5 {
        return (Quat::IDENTITY, Quat::IDENTITY);
    }
    let reach = (target - a)
        .length()
        .clamp((upper - lower).abs() + 1e-4, upper + lower - 1e-4);

    let mut axis = (b - a).cross(c - b);
    if axis.length_squared() < 1e-10 {
        axis = bend_axis;
    }
    let axis = axis.normalize_or(Vec3::X);

    // Угол в колене сейчас и нужный (по теореме косинусов).
    let current = (a - b).angle_between(c - b);
    let wanted = ((upper * upper + lower * lower - reach * reach) / (2.0 * upper * lower))
        .clamp(-1.0, 1.0)
        .acos();
    let mut knee = Quat::from_axis_angle(axis, current - wanted);
    if ((a - b).angle_between(knee * (c - b)) - wanted).abs() > 1e-3 {
        knee = Quat::from_axis_angle(axis, wanted - current);
    }
    let c1 = b + knee * (c - b);

    let from = (c1 - a).normalize_or(Vec3::NEG_Y);
    let to = (target - a).normalize_or(from);
    let hip = Quat::from_rotation_arc(from, to);
    (hip, knee)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply(a: Vec3, b: Vec3, c: Vec3, hip: Quat, knee: Quat) -> (Vec3, Vec3) {
        let c1 = b + knee * (c - b);
        let b2 = a + hip * (b - a);
        let c2 = a + hip * (c1 - a);
        (b2, c2)
    }

    #[test]
    fn reaches_target_and_keeps_bones() {
        let a = Vec3::new(0.1, 0.9, 0.0);
        let b = Vec3::new(0.1, 0.5, 0.05);
        let c = Vec3::new(0.1, 0.1, 0.0);
        for target in [
            Vec3::new(0.1, 0.25, 0.0),
            Vec3::new(0.1, 0.15, 0.1),
            Vec3::new(0.15, 0.3, -0.1),
        ] {
            let (hip, knee) = solve_two_bone(a, b, c, target, Vec3::X);
            let (b2, c2) = apply(a, b, c, hip, knee);
            assert!((c2 - target).length() < 1e-3, "{target}: щиколотка в {c2}");
            assert!(((b2 - a).length() - (b - a).length()).abs() < 1e-4);
            assert!(((c2 - b2).length() - (c - b).length()).abs() < 1e-4);
            // Колено гнётся вперёд, как в анимации.
            assert!(b2.z > a.z.min(c2.z) - 1e-4, "колено назад: {b2}");
        }
    }

    #[test]
    fn straight_leg_bends_and_unreachable_goes_closest() {
        let a = Vec3::new(0.0, 1.0, 0.0);
        let b = Vec3::new(0.0, 0.55, 0.0);
        let c = Vec3::new(0.0, 0.1, 0.0);
        // Прямая нога, цель выше: колено сгибается вокруг оси «вправо».
        let target = Vec3::new(0.0, 0.3, 0.0);
        let (hip, knee) = solve_two_bone(a, b, c, target, Vec3::X);
        let (_, c2) = apply(a, b, c, hip, knee);
        assert!((c2 - target).length() < 1e-3, "{c2}");
        // Цель ниже, чем достаёт нога: нога вытягивается к ней.
        let target = Vec3::new(0.0, -0.5, 0.0);
        let (hip, knee) = solve_two_bone(a, b, c, target, Vec3::X);
        let (_, c2) = apply(a, b, c, hip, knee);
        assert!(c2.y < 0.11 && c2.x.abs() < 1e-3, "{c2}");
    }
}
