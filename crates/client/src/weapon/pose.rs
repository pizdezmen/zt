//! Поза с оружием: руки держат оружие и наводят его кодом, поверх анимации.
//!
//! Анимаций с оружием в наборах нет, поэтому после анимации (как IK ног)
//! кладём оружие туда, где оно должно быть, и тянем к нему руки:
//! - целится (правая кнопка, [`AimPose::raised`]): оружие смотрит туда же,
//!   куда прицел, по высоте тоже. Пистолет перед грудью на вытянутых руках,
//!   длинный ствол прикладом у правого плеча;
//! - не целится: пистолет висит в руке, как в анимации; длинный ствол
//!   держится двумя руками стволом вниз.
//!
//! Правая рука идёт к рукояти, левая к цевью (у пистолета под рукоять).
//! Локоть сгибается вниз и в сторону. Точки на оружии берутся из модели
//! (узлы `SupportPoint`, `StockPoint`, `MuzzlePoint`, их пишет
//! `tools/convert_synty_weapons.py`), без них берутся средние.

use super::*;

/// Как быстро поза догоняет нужную (чем больше, тем резче).
const POSE_SPEED: f32 = 14.0;
/// Длинный ствол без прицеливания: насколько стволом вниз, радианы.
const LOW_READY_PITCH: f32 = -0.75;
/// Пистолет: рукоять перед грудью на таком расстоянии, м.
const PISTOL_REACH: f32 = 0.42;
/// Пистолет: насколько ниже плеч, м.
const PISTOL_DROP: f32 = 0.06;
/// Приклад: насколько от плеча внутрь (к груди) и вниз, м.
const STOCK_IN: f32 = 0.06;
const STOCK_DOWN: f32 = 0.04;
/// Куда смотрит локоть: вниз и наружу (доля «наружу»).
const ELBOW_OUT: f32 = 0.5;

/// Кости рук у модели игрока (Mixamo): плечо, предплечье, кисть.
const RIGHT_ARM: [&str; 3] = [
    "mixamorig:RightArm",
    "mixamorig:RightForeArm",
    "mixamorig:RightHand",
];
const LEFT_ARM: [&str; 3] = [
    "mixamorig:LeftArm",
    "mixamorig:LeftForeArm",
    "mixamorig:LeftHand",
];

/// Точки на оружии (в осях модели оружия, метры): куда левую руку и где
/// приклад.
#[derive(Component, Clone, Copy, Debug)]
pub(super) struct GunPoints {
    pub(super) support: Vec3,
    pub(super) stock: Vec3,
}

impl GunPoints {
    /// Средние точки, если в модели их нет.
    pub(super) fn fallback(long: bool) -> Self {
        if long {
            Self {
                support: Vec3::new(0.0, -0.03, -0.35),
                stock: Vec3::new(0.0, -0.02, 0.3),
            }
        } else {
            Self {
                support: Vec3::new(-0.03, -0.07, 0.01),
                stock: Vec3::ZERO,
            }
        }
    }
}

/// Кости рук персонажа и насколько сейчас поза поверх анимации.
#[derive(Component, Debug)]
pub(super) struct ArmRig {
    pub(super) right: [Entity; 3],
    left: [Entity; 3],
    /// 0 = руки как в анимации, 1 = держат оружие.
    weight: f32,
    /// Наклон оружия сейчас (плавно догоняет нужный), радианы.
    pitch: f32,
}

/// Когда модель персонажа загрузилась, находим кости рук.
pub(super) fn find_arm_bones(
    mut commands: Commands,
    players: Query<Entity, (With<Player>, Without<ArmRig>)>,
    children: Query<&Children>,
    names: Query<&Name>,
) {
    for player in &players {
        let find = |bone: &str| {
            children
                .iter_descendants(player)
                .find(|e| names.get(*e).is_ok_and(|n| n.as_str() == bone))
        };
        let arm = |bones: [&str; 3]| Some([find(bones[0])?, find(bones[1])?, find(bones[2])?]);
        let (Some(right), Some(left)) = (arm(RIGHT_ARM), arm(LEFT_ARM)) else {
            continue;
        };
        commands.entity(player).insert(ArmRig {
            right,
            left,
            weight: 0.0,
            pitch: 0.0,
        });
    }
}

/// Модель оружия загрузилась: берём из неё точки для рук и дуло.
pub(super) fn find_gun_points(
    mut commands: Commands,
    guns: Query<(Entity, &GunModel, &GlobalTransform), Without<GunPoints>>,
    children: Query<&Children>,
    nodes: Query<(&Name, &GlobalTransform)>,
    mut muzzles: Query<&mut Transform, With<Muzzle>>,
) {
    for (gun, model, gun_global) in &guns {
        let mut points = GunPoints::fallback(model.long);
        let mut loaded = false;
        let mut muzzle_at = None;
        let to_gun = gun_global.affine().inverse();
        for e in children.iter_descendants(gun) {
            let Ok((name, global)) = nodes.get(e) else {
                continue;
            };
            let local = to_gun.transform_point3(global.translation());
            match name.as_str() {
                "Body" => loaded = true,
                "SupportPoint" => points.support = local,
                "StockPoint" => points.stock = local,
                "MuzzlePoint" => muzzle_at = Some(local),
                _ => {}
            }
        }
        if !loaded {
            continue;
        }
        if let Some(at) = muzzle_at {
            for kid in children.iter_descendants(gun) {
                if let Ok(mut tf) = muzzles.get_mut(kid) {
                    tf.translation = at;
                }
            }
        }
        commands.entity(gun).insert(points);
    }
}

/// Куда положить оружие (в мире): начало модели (рукоять) и поворот.
fn gun_place(
    chest: Vec3,
    shoulder: Vec3,
    forward: Vec3,
    right: Vec3,
    pitch: f32,
    long: bool,
    points: &GunPoints,
) -> (Vec3, Quat) {
    let dir = Quat::from_axis_angle(right, pitch) * forward;
    let rotation = Transform::IDENTITY.looking_to(dir, Vec3::Y).rotation;
    let grip = if long {
        // Приклад у плеча, оружие от него вдоль прицела.
        let pocket = shoulder - right * STOCK_IN - Vec3::Y * STOCK_DOWN;
        pocket - rotation * points.stock
    } else {
        chest - Vec3::Y * PISTOL_DROP + dir * PISTOL_REACH
    };
    (grip, rotation)
}

/// После анимации: руки к оружию.
#[allow(clippy::type_complexity)]
pub(super) fn hold_pose(
    time: Res<Time>,
    mut players: Query<(&GlobalTransform, Option<&AimPose>, Option<&Held>, &mut ArmRig), With<Player>>,
    guns: Query<(&GunModel, &GunPoints)>,
    mut transforms: Query<(&mut Transform, &mut GlobalTransform), Without<Player>>,
    parents: Query<&ChildOf>,
    children: Query<&Children>,
) {
    let dt = time.delta_secs();
    let blend = 1.0 - (-POSE_SPEED * dt).exp();
    for (body, pose, held, mut rig) in &mut players {
        let gun = held
            .and_then(|h| h.model)
            .and_then(|g| Some((guns.get(g).ok()?, *transforms.get(g).ok()?.0)))
            .map(|((model, points), local)| (model, points, local));
        let raised = pose.is_some_and(|p| p.raised);
        let (target_weight, target_pitch) = match gun {
            Some((model, ..)) if raised || model.long => {
                let pitch = if raised {
                    pose.map_or(0.0, |p| p.pitch)
                } else {
                    LOW_READY_PITCH
                };
                (1.0, pitch)
            }
            _ => (0.0, rig.pitch),
        };
        // Включаемся с той высоты, куда смотрит прицел, без рывка снизу.
        if rig.weight < 0.01 {
            rig.pitch = target_pitch;
        }
        rig.weight += (target_weight - rig.weight) * blend;
        rig.pitch += (target_pitch - rig.pitch) * blend;
        let Some((model, points, gun_local)) = gun else {
            continue;
        };
        if rig.weight < 0.001 {
            continue;
        }

        let Ok([(_, r_upper), (_, l_upper), (_, r_hand)]) =
            transforms.get_many([rig.right[0], rig.left[0], rig.right[2]])
        else {
            continue;
        };
        let (r_shoulder, l_shoulder) = (r_upper.translation(), l_upper.translation());
        let hand_scale = r_hand.compute_transform().scale.x.max(1e-4);
        let chest = (r_shoulder + l_shoulder) * 0.5;
        let forward = *body.forward();
        let right = *body.right();
        let (grip, rotation) =
            gun_place(chest, r_shoulder, forward, right, rig.pitch, model.long, points);

        // Кисть такая, чтобы оружие (дочернее к ней) оказалось на месте.
        let hand_rot = rotation * gun_local.rotation.inverse();
        let hand_pos = grip - hand_rot * (gun_local.translation * hand_scale);
        let support = grip + rotation * points.support;

        let weight = rig.weight;
        let pole_r = (Vec3::NEG_Y + right * ELBOW_OUT).normalize();
        let pole_l = (Vec3::NEG_Y - right * ELBOW_OUT).normalize();
        place_arm(&mut transforms, &parents, &children, rig.right, hand_pos, Some(hand_rot), pole_r, weight);
        place_arm(&mut transforms, &parents, &children, rig.left, support, None, pole_l, weight);
    }
}

/// Тянет руку (плечо, предплечье, кисть) кистью в `target`, локтем к
/// `pole`. Кисть поворачивается на `hand_rot` (в мире), если он есть.
/// `weight` смешивает с позой из анимации. Пересчитывает мировые
/// положения руки и всего, что на ней (оружие, дуло).
#[allow(clippy::too_many_arguments)]
pub(super) fn place_arm(
    transforms: &mut Query<(&mut Transform, &mut GlobalTransform), Without<Player>>,
    parents: &Query<&ChildOf>,
    children: &Query<&Children>,
    bones: [Entity; 3],
    target: Vec3,
    hand_rot: Option<Quat>,
    pole: Vec3,
    weight: f32,
) {
    let Ok([(_, upper), (_, lower), (_, hand)]) = transforms.get_many(bones) else {
        return;
    };
    let (a, b, c) = (upper.translation(), lower.translation(), hand.translation());
    let rot = |g: &GlobalTransform| g.to_scale_rotation_translation().1;
    let (upper_rot, lower_rot, hand_rot_now) = (rot(upper), rot(lower), rot(hand));
    let Ok(parent) = parents.get(bones[0]).map(|p| p.parent()) else {
        return;
    };
    let Ok((_, parent_global)) = transforms.get(parent) else {
        return;
    };
    let parent_global = *parent_global;

    let target = c.lerp(target, weight);
    let (q_upper, q_lower) = solve_arm(a, b, c, target, pole);
    let new_upper = q_upper * upper_rot;
    let new_lower = q_lower * q_upper * lower_rot;
    let new_hand = match hand_rot {
        Some(wanted) => (q_lower * q_upper * hand_rot_now).slerp(wanted, weight),
        None => q_lower * q_upper * hand_rot_now,
    };

    let parent_rot = rot(&parent_global);
    if let Ok((mut tf, _)) = transforms.get_mut(bones[0]) {
        tf.rotation = parent_rot.inverse() * new_upper;
    }
    if let Ok((mut tf, _)) = transforms.get_mut(bones[1]) {
        tf.rotation = new_upper.inverse() * new_lower;
    }
    if let Ok((mut tf, _)) = transforms.get_mut(bones[2]) {
        tf.rotation = new_lower.inverse() * new_hand;
    }
    recompute(transforms, children, bones[0], parent_global);
}

/// Решатель руки: плечо `a`, локоть `b`, кисть `c`. Возвращает повороты в
/// мире: плечо на `upper`, потом предплечье ещё на `lower`, и кисть
/// оказывается в `target` (или как можно ближе). Локоть уходит в сторону
/// `pole`.
pub(super) fn solve_arm(a: Vec3, b: Vec3, c: Vec3, target: Vec3, pole: Vec3) -> (Quat, Quat) {
    let l1 = (b - a).length();
    let l2 = (c - b).length();
    let to = target - a;
    if l1 < 1e-5 || l2 < 1e-5 || to.length() < 1e-5 {
        return (Quat::IDENTITY, Quat::IDENTITY);
    }
    let dir = to.normalize();
    let d = to.length().clamp((l1 - l2).abs() + 1e-4, l1 + l2 - 1e-4);
    let cos_a = ((l1 * l1 + d * d - l2 * l2) / (2.0 * l1 * d)).clamp(-1.0, 1.0);
    let sin_a = (1.0 - cos_a * cos_a).sqrt();
    let mut side = pole - dir * pole.dot(dir);
    if side.length_squared() < 1e-8 {
        side = dir.any_orthonormal_vector();
    }
    let side = side.normalize();
    let elbow = a + dir * (l1 * cos_a) + side * (l1 * sin_a);
    let wrist = a + dir * d;

    let upper = Quat::from_rotation_arc((b - a) / l1, (elbow - a) / l1);
    let lower_now = (upper * (c - b)).normalize();
    let lower = Quat::from_rotation_arc(lower_now, (wrist - elbow).normalize());
    (upper, lower)
}

fn recompute(
    transforms: &mut Query<(&mut Transform, &mut GlobalTransform), Without<Player>>,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arm_reaches_with_elbow_down() {
        let a = Vec3::new(0.2, 1.45, 0.0);
        let b = Vec3::new(0.2, 1.17, 0.0);
        let c = Vec3::new(0.2, 0.9, 0.02);
        let target = Vec3::new(0.05, 1.35, -0.4);
        let (upper, lower) = solve_arm(a, b, c, target, Vec3::NEG_Y);
        let b2 = a + upper * (b - a);
        let c2 = b2 + lower * (upper * (c - b));
        assert!((c2 - target).length() < 1e-3, "кисть в {c2}");
        assert!(((b2 - a).length() - (b - a).length()).abs() < 1e-4);
        assert!(b2.y < a.y.min(target.y), "локоть не внизу: {b2}");
    }

    #[test]
    fn rifle_stock_at_shoulder_and_barrel_along_aim() {
        let points = GunPoints::fallback(true);
        let shoulder = Vec3::new(0.2, 1.45, 0.0);
        let (grip, rot) = gun_place(
            Vec3::new(0.0, 1.45, 0.0),
            shoulder,
            Vec3::NEG_Z,
            Vec3::X,
            0.3,
            true,
            &points,
        );
        let stock = grip + rot * points.stock;
        assert!((stock - (shoulder - Vec3::X * STOCK_IN - Vec3::Y * STOCK_DOWN)).length() < 1e-4);
        let barrel = rot * Vec3::NEG_Z;
        assert!((barrel.y - 0.3f32.sin()).abs() < 1e-4 && barrel.z < 0.0, "{barrel}");
    }
}
