//! Холодное оружие у клиента: модель в руке, взмах и кровь (как устроен
//! ближний бой, см. `shared::melee`).
//!
//! Анимаций ударов оружием в наборах нет, поэтому правая рука во время удара
//! ведётся кодом поверх анимации (как поза с огнестрелом в `pose`): замах,
//! удар, довод. Положения руки заданы ключами по времени удара.
//!
//! Урон считает сервер. Здесь в момент удара той же функцией
//! ([`pick_targets`]) ищем зомби, как они нарисованы, и рисуем кровь.

use shared::melee::{MeleeStyle, pick_targets};
use shared::{Action, MotionState};

use super::*;

/// Модель холодного оружия в руке.
#[derive(Component)]
pub(super) struct MeleeModel;

/// Сетки и материалы для заглушек, пока нет моделей из набора.
pub(super) struct MeleeLooks {
    wood: Handle<StandardMaterial>,
    metal: Handle<StandardMaterial>,
    bat: Handle<Mesh>,
    handle: Handle<Mesh>,
    axe_head: Handle<Mesh>,
    knife_handle: Handle<Mesh>,
    blade: Handle<Mesh>,
}

impl MeleeLooks {
    pub(super) fn new(meshes: &mut Assets<Mesh>, materials: &mut Assets<StandardMaterial>) -> Self {
        Self {
            wood: materials.add(StandardMaterial {
                base_color: Color::srgb(0.55, 0.38, 0.22),
                perceptual_roughness: 0.8,
                ..default()
            }),
            metal: materials.add(StandardMaterial {
                base_color: Color::srgb(0.6, 0.62, 0.65),
                metallic: 0.8,
                perceptual_roughness: 0.35,
                ..default()
            }),
            bat: meshes.add(Cuboid::new(0.055, 0.055, 0.8)),
            handle: meshes.add(Cuboid::new(0.035, 0.035, 0.62)),
            axe_head: meshes.add(Cuboid::new(0.025, 0.16, 0.1)),
            knife_handle: meshes.add(Cuboid::new(0.025, 0.03, 0.11)),
            blade: meshes.add(Cuboid::new(0.006, 0.03, 0.18)),
        }
    }
}

/// Заглушка вместо модели: длина вдоль -Z от рукояти, у топора лезвие к +Y.
pub(super) fn spawn_melee_placeholder(
    commands: &mut Commands,
    parent: Entity,
    assets: &WeaponAssets,
    style: MeleeStyle,
) {
    let l = &assets.melee;
    let parts: Vec<(Handle<Mesh>, Handle<StandardMaterial>, Vec3)> = match style {
        MeleeStyle::Swing => vec![(l.bat.clone(), l.wood.clone(), Vec3::new(0.0, 0.0, -0.3))],
        MeleeStyle::Chop => vec![
            (l.handle.clone(), l.wood.clone(), Vec3::new(0.0, 0.0, -0.22)),
            (l.axe_head.clone(), l.metal.clone(), Vec3::new(0.0, 0.04, -0.47)),
        ],
        MeleeStyle::Stab => vec![
            (l.knife_handle.clone(), l.wood.clone(), Vec3::new(0.0, 0.0, -0.005)),
            (l.blade.clone(), l.metal.clone(), Vec3::new(0.0, 0.0, -0.15)),
        ],
    };
    for (mesh, material, at) in parts {
        commands.entity(parent).with_child((
            Mesh3d(mesh),
            MeshMaterial3d(material),
            Transform::from_translation(at),
        ));
    }
}

/// Холодное оружие в руках у персонажа (по тому, что видно у него в руках).
fn melee_of<'a>(outfit: &Outfit, catalog: &'a ItemCatalog) -> Option<&'a shared::melee::MeleeDef> {
    catalog.get(outfit.in_hands?)?.melee.as_ref()
}

// ------------------------------------------------------------------- взмах

/// Ключ взмаха: время от начала удара (с), где кисть относительно правого
/// плеча и куда смотрит оружие. Оси: вправо, вверх, вперёд от персонажа.
struct Key {
    at: f32,
    hand: Vec3,
    dir: Vec3,
}

const fn key(at: f32, hand: [f32; 3], dir: [f32; 3]) -> Key {
    Key {
        at,
        hand: Vec3::from_array(hand),
        dir: Vec3::from_array(dir),
    }
}

/// Бита: замах вправо-назад, удар перед собой, довод влево.
const SWING: [Key; 4] = [
    key(0.0, [0.15, -0.35, 0.2], [0.0, 0.3, 1.0]),
    key(0.25, [0.3, 0.05, -0.1], [0.5, 0.6, -0.6]),
    key(0.35, [-0.1, -0.15, 0.55], [-0.3, 0.1, 1.0]),
    key(0.55, [-0.45, -0.25, 0.3], [-1.0, -0.2, 0.2]),
];
/// Топор: замах над головой, удар сверху вниз.
const CHOP: [Key; 4] = [
    key(0.0, [0.1, -0.35, 0.2], [0.0, 0.3, 1.0]),
    key(0.35, [0.05, 0.35, -0.05], [0.0, 0.5, -0.85]),
    key(0.5, [-0.05, -0.1, 0.55], [0.0, -0.2, 1.0]),
    key(0.7, [-0.1, -0.45, 0.35], [0.0, -1.0, 0.3]),
];
/// Нож: рука назад и тычок вперёд.
const STAB: [Key; 4] = [
    key(0.0, [0.05, -0.3, 0.2], [0.0, 0.0, 1.0]),
    key(0.12, [0.05, -0.25, 0.0], [0.0, 0.05, 1.0]),
    key(0.2, [-0.08, -0.15, 0.55], [-0.1, 0.0, 1.0]),
    key(0.32, [-0.05, -0.2, 0.42], [0.0, 0.0, 1.0]),
];

fn keys_of(action: Action) -> Option<&'static [Key; 4]> {
    match action {
        Action::Swing => Some(&SWING),
        Action::Chop => Some(&CHOP),
        Action::Stab => Some(&STAB),
        _ => None,
    }
}

/// Где кисть и куда оружие через `t` с от начала удара (в осях персонажа).
fn swing_at(keys: &[Key; 4], t: f32) -> (Vec3, Vec3) {
    let next = keys.iter().position(|k| k.at > t).unwrap_or(keys.len());
    if next == 0 {
        return (keys[0].hand, keys[0].dir);
    }
    if next == keys.len() {
        let last = &keys[keys.len() - 1];
        return (last.hand, last.dir);
    }
    let (a, b) = (&keys[next - 1], &keys[next]);
    let k = ((t - a.at) / (b.at - a.at)).clamp(0.0, 1.0);
    let k = k * k * (3.0 - 2.0 * k);
    (a.hand.lerp(b.hand, k), a.dir.normalize().slerp(b.dir.normalize(), k))
}

/// Насколько рука ведётся кодом: плавно включается в начале и отдаёт руку
/// анимации в конце.
fn swing_weight(t: f32, duration: f32) -> f32 {
    let smooth = |x: f32| {
        let x = x.clamp(0.0, 1.0);
        x * x * (3.0 - 2.0 * x)
    };
    smooth(t / 0.08).min(smooth((duration - t) / 0.2))
}

/// После анимации: во время удара правая рука с оружием по ключам.
#[allow(clippy::type_complexity)]
pub(super) fn swing_pose(
    players: Query<(&GlobalTransform, &MotionState, Option<&Held>, &ArmRig), With<Player>>,
    melee: Query<(), With<MeleeModel>>,
    mut transforms: Query<(&mut Transform, &mut GlobalTransform), Without<Player>>,
    parents: Query<&ChildOf>,
    children: Query<&Children>,
) {
    for (body, state, held, rig) in &players {
        let Some(active) = state.action else { continue };
        let Some(keys) = keys_of(active.action) else {
            continue;
        };
        let Some(model) = held.and_then(|h| h.model).filter(|m| melee.contains(*m)) else {
            continue;
        };
        let Ok((local, _)) = transforms.get(model) else {
            continue;
        };
        let local = *local;
        let Ok([(_, shoulder), (_, hand)]) = transforms.get_many([rig.right[0], rig.right[2]])
        else {
            continue;
        };
        let shoulder = shoulder.translation();
        let hand_scale = hand.compute_transform().scale.x.max(1e-4);
        let (forward, right) = (*body.forward(), *body.right());
        let to_world = |v: Vec3| right * v.x + Vec3::Y * v.y + forward * v.z;

        let t = active.elapsed;
        let (hand_at, dir) = swing_at(keys, t);
        let grip = shoulder + to_world(hand_at);
        let dir = to_world(dir).normalize_or(forward);
        // Сбоку (бита) оружие держим «верхом» вверх, сверху вниз и тычком
        // лезвием туда, куда идёт удар.
        let up = match active.action {
            Action::Swing => Vec3::Y,
            _ => dir.cross(right),
        };
        let up = if up.cross(dir).length_squared() < 1e-4 { forward } else { up };
        let rotation = Transform::IDENTITY.looking_to(dir, up).rotation;

        let hand_rot = rotation * local.rotation.inverse();
        let hand_pos = grip - hand_rot * (local.translation * hand_scale);
        let weight = swing_weight(t, active.action.duration());
        let pole = (Vec3::NEG_Y + right * 0.6).normalize();
        place_arm(
            &mut transforms,
            &parents,
            &children,
            rig.right,
            hand_pos,
            Some(hand_rot),
            pole,
            weight,
        );
    }
}

// -------------------------------------------------------------------- кровь

/// Какой удар этого персонажа уже показан (номер действия).
#[derive(Component, Default)]
pub(super) struct MeleeSeen(u32);

/// Удар дошёл: кровь на зомби, которых он задел (как они нарисованы).
#[allow(clippy::type_complexity)]
pub(super) fn melee_blood(
    catalog: Res<ItemCatalog>,
    assets: Option<Res<WeaponAssets>>,
    mut players: Query<(Entity, &GlobalTransform, &MotionState, &Outfit, Option<&mut MeleeSeen>), With<Player>>,
    zombies: Query<(&ZombieId, &GlobalTransform)>,
    mut commands: Commands,
) {
    let Some(assets) = assets else { return };
    for (entity, body, state, outfit, seen) in &mut players {
        let Some(active) = state.action else { continue };
        let Some(hit_at) = active.action.melee_hit_at() else {
            continue;
        };
        let Some(mut seen) = seen else {
            commands.entity(entity).insert(MeleeSeen(active.seq.wrapping_sub(1)));
            continue;
        };
        if active.elapsed < hit_at || seen.0 == active.seq {
            continue;
        }
        seen.0 = active.seq;
        // Удар уже давно прошёл (персонаж только что появился): не рисуем.
        if active.elapsed > hit_at + 0.2 {
            continue;
        }
        let Some(def) = melee_of(outfit, &catalog).filter(|d| d.style.action() == active.action)
        else {
            continue;
        };
        let feet = body.translation();
        let facing = body.forward().xz();
        let bodies = zombies.iter().filter_map(|(_, z)| {
            let at = z.translation();
            (at.xz().distance_squared(feet.xz()) < (def.reach + 1.0).powi(2)).then_some(at)
        });
        let mut rng = Rng(active.seq as u64 ^ entity.to_bits());
        for at in pick_targets(feet, facing, def, bodies.map(|p| (p, p))) {
            let chest = at + Vec3::Y * 1.3;
            let toward = (feet - at).with_y(0.0).normalize_or_zero();
            spawn_burst(&mut commands, &assets.blood, chest, -toward, 10, &mut rng);
        }
    }
}
