//! Оружие в руке: модель на кисти, дуло и затвор.

use super::*;

/// Холодное оружие в руке: поворот вокруг пальцев (оси кости), радианы.
const MELEE_TWIST: f32 = -1.3;

/// Висит на персонаже: какое оружие у него в руке и сущность модели.
#[derive(Component)]
pub(super) struct Held {
    item: Option<u16>,
    pub(super) model: Option<Entity>,
}

/// Модель оружия в руке. `long`: длинный ствол (держат у плеча).
#[derive(Component)]
pub(super) struct GunModel {
    pub(super) long: bool,
}

/// Точка дула (дочерняя к модели оружия).
#[derive(Component)]
pub(super) struct Muzzle {
    pub(super) owner: Entity,
}

/// Затвор: где стоит и сколько ещё откатываться.
#[derive(Component)]
pub(super) struct Slide {
    pub(super) rest: Vec3,
    pub(super) kick: f32,
}

/// Каждому персонажу: в правую руку модель того, что у него в руках
/// (огнестрел или холодное оружие; остальные вещи в руке пока не видны).
#[allow(clippy::too_many_arguments)]
pub(super) fn hold_guns(
    mut commands: Commands,
    catalog: Res<ItemCatalog>,
    assets: Option<Res<WeaponAssets>>,
    asset_server: Res<AssetServer>,
    players: Query<(Entity, &Outfit, Option<&Held>), With<Player>>,
    children: Query<&Children>,
    names: Query<&Name>,
    globals: Query<&GlobalTransform>,
) {
    let Some(assets) = assets else { return };
    for (player, outfit, held) in &players {
        let def = outfit.in_hands.and_then(|id| catalog.get(id));
        let gun = def.and_then(|d| d.gun.as_ref());
        let melee = def.and_then(|d| d.melee.as_ref());
        let want = outfit.in_hands.filter(|_| gun.is_some() || melee.is_some());
        if held.is_some_and(|h| h.item == want) {
            continue;
        }
        // Кость кисти появляется, когда модель персонажа загрузилась.
        let hand = children
            .iter_descendants(player)
            .find(|e| names.get(*e).is_ok_and(|n| n.as_str() == HAND_BONE));
        if want.is_some() && hand.is_none() {
            continue;
        }
        if let Some(old) = held.and_then(|h| h.model) {
            commands.entity(old).despawn();
        }
        let mut model = None;
        if let (Some(hand), true) = (hand, want.is_some()) {
            // Кость может быть в масштабе модели (Mixamo в сантиметрах):
            // оружие в метрах, масштаб убираем.
            let scale = globals
                .get(hand)
                .map_or(1.0, |g| g.compute_transform().scale.x.max(1e-4));
            // Ствол (-Z модели) вдоль пальцев (+Y кости), верх (+Y) к большому
            // пальцу.
            let mut rotation = Quat::from_rotation_x(core::f32::consts::FRAC_PI_2)
                * Quat::from_rotation_y(core::f32::consts::PI);
            if melee.is_some() {
                // Бита, нож, топор: рукоять в кулаке, длина (-Z модели) от
                // кулака в сторону большого пальца.
                // Ещё повернуть вокруг пальцев, чтобы в опущенной руке
                // оружие смотрело вперёд-вниз, а не за спину.
                rotation = Quat::from_rotation_y(MELEE_TWIST)
                    * rotation
                    * Quat::from_rotation_x(core::f32::consts::FRAC_PI_2);
            }
            let transform = Transform {
                translation: GRIP_OFFSET / scale,
                rotation,
                scale: Vec3::splat(1.0 / scale),
            };
            let entity = commands
                .spawn((
                    Name::new("GunModel"),
                    transform,
                    Visibility::default(),
                    ChildOf(hand),
                ))
                .id();
            let model_name = gun.map(|g| &g.model).or(melee.map(|m| &m.model));
            let file_ok = model_name.is_some_and(|m| model_exists(m));
            if let (true, Some(name)) = (file_ok, model_name) {
                commands.entity(entity).insert(WorldAssetRoot(
                    asset_server.load(GltfAssetLabel::Scene(0).from_asset(weapon_file(name))),
                ));
            }
            if let Some(gun) = gun {
                commands.entity(entity).insert(GunModel { long: gun.long });
                if !file_ok {
                    commands
                        .entity(entity)
                        .insert(GunPoints::fallback(gun.long))
                        .with_child((
                            Mesh3d(assets.placeholder.0.clone()),
                            MeshMaterial3d(assets.placeholder.1.clone()),
                            Transform::from_xyz(0.0, 0.0, -0.08),
                        ));
                }
                commands.entity(entity).with_child((
                    Name::new("Muzzle"),
                    Muzzle { owner: player },
                    Transform::from_translation(muzzle_of(&gun.model)),
                    Visibility::default(),
                ));
            }
            if let Some(melee) = melee {
                commands.entity(entity).insert(MeleeModel);
                if !file_ok {
                    spawn_melee_placeholder(&mut commands, entity, &assets, melee.style);
                }
            }
            model = Some(entity);
        }
        commands.entity(player).insert(Held { item: want, model });
    }
}

/// Модель оружия загрузилась: находим затвор, чтобы двигать его при выстреле.
pub(super) fn attach_muzzles(
    mut commands: Commands,
    guns: Query<Entity, With<GunModel>>,
    children: Query<&Children>,
    names: Query<(&Name, &Transform), Without<Slide>>,
) {
    for gun in &guns {
        for e in children.iter_descendants(gun) {
            if let Ok((name, transform)) = names.get(e)
                && name.as_str() == "Slide"
            {
                commands.entity(e).insert(Slide {
                    rest: transform.translation,
                    kick: 0.0,
                });
            }
        }
    }
}

