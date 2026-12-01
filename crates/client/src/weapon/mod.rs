//! Стрельба у клиента: оружие в руке, выстрел, пули в полёте, попадания,
//! вспышки, кровь и патроны на экране (как всё устроено, см. `shared::weapon`).
//!
//! Свой выстрел показывается сразу: вспышка, отдача затвора, пуля летит,
//! патронов на один меньше. Серверу уходит [`Fire`]. Пулю ведём сами
//! кадр за кадром по формуле полёта; задела зомби там, где он нарисован,
//! шлём серверу [`HitClaim`] и сразу рисуем кровь. Урон и смерть решает
//! сервер (убитый зомби приходит трупом, см. `zombie_net.rs`).
//!
//! Чужие выстрелы приходят [`ShotFired`]: рисуем вспышку и такую же пулю,
//! но о попаданиях она серверу не пишет.
//!
//! Куда летит пуля: луч из камеры через центр экрана находит точку прицела
//! (зомби, земля, машина или 300 м вперёд), пуля летит от дула к этой точке
//! с разбросом. Сверху (вид F5) целимся в точку под курсором на высоте груди.
//!
//! Модели оружия лежат в `assets/weapons/<model>.glb` (собираются локально,
//! см. `tools/convert_synty_weapons.py`). Нет файла: в руке тёмная коробка.
//! Анимаций с оружием пока нет: оружие просто в правой руке.
//! Холодное оружие (бита, нож, топор) тоже здесь, см. `melee`.

use std::collections::VecDeque;

use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use lightyear::prelude::{Client, MessageReceiver, MessageSender};
use shared::inventory::{ItemCatalog, ItemStack};
use crate::inventory::MyInventory;
use lightyear::prelude::MessageSystems;
use shared::inventory_net::Outfit;
use shared::seat::Seated;
use shared::obstacle::Obstacles;
use shared::weapon::{
    AimPose, BULLET_MAX_TIME, Fire, GunDef, HitClaim, HitZone, Reload, WeaponStatus, ShotFired,
    WeaponChannel, bullet_at, bullet_velocity, segment_hits_body, shot_newer,
};
use shared::zombie::{Rng, ZombieId};
use shared::{Player, STANDING_HEIGHT};

use crate::camera::{CameraMode, GameCamera};
use crate::focus::Focus;
use crate::net::GameState;
use crate::player::LocalPlayer;
use crate::settings::{Control, Settings};
use crate::sound::{PlaySfx, Sfx};
use crate::ui::UiFont;


mod ammo_text;
mod effects;
mod flight;
mod hand;
mod melee;
mod pose;

use ammo_text::*;
use effects::*;
use flight::*;
use hand::*;
use melee::*;
use pose::*;

/// Дальше этого прицел не ищет, м.
const AIM_RANGE: f32 = 300.0;
/// Во сколько раз уже разброс, когда целится.
const AIM_SPREAD: f32 = 0.5;
/// Кость правой кисти у модели игрока (Mixamo).
const HAND_BONE: &str = "mixamorig:RightHand";
/// Где оружие лежит в кисти (в осях кости, метры модели) и как повёрнуто.
/// Подобрано на глаз по картинке: рукоять в ладони, ствол вдоль пальцев.
const GRIP_OFFSET: Vec3 = Vec3::new(-0.02, 0.09, 0.03);
/// Сторона клетки сетки зомби для поиска попаданий, м.
const CELL: f32 = 2.0;
/// Длина светящегося следа пули, м.
const TRACER_LENGTH: f32 = 2.5;
/// Сколько горит вспышка у дула, с.
const FLASH_SECS: f32 = 0.05;
/// Насколько откатывается затвор, м, и за сколько возвращается, с.
const SLIDE_KICK: f32 = 0.035;
const SLIDE_SECS: f32 = 0.09;

pub struct WeaponPlugin;

/// Своё последнее [`WeaponStatus`] (и в одиночной игре тоже приходит
/// сообщением).
#[derive(Resource, Default, Debug)]
pub struct MyWeaponStatus(pub Option<WeaponStatus>);

/// Запомнить присланное сервером.
fn receive_status(
    mut receivers: Query<&mut MessageReceiver<WeaponStatus>, With<Client>>,
    mut mine: ResMut<MyWeaponStatus>,
) {
    for mut receiver in &mut receivers {
        for status in receiver.receive() {
            mine.0 = Some(status);
        }
    }
}

impl Plugin for WeaponPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<MyWeaponStatus>()
            .add_systems(PreUpdate, receive_status.after(MessageSystems::Receive))
            .init_resource::<MyGun>()
            .init_resource::<Flights>()
            .add_systems(Startup, (setup_assets, spawn_ammo_text))
            .add_systems(
                Update,
                (
                    hold_guns,
                    attach_muzzles,
                    (sync_status, reload, fire, receive_shots, fly_bullets)
                        .chain()
                        .run_if(in_state(GameState::InGame)),
                    (kick_slides, fade_flashes, move_particles),
                    melee_blood,
                    update_ammo_text,
                ),
            )
            .add_systems(
                PostUpdate,
                (find_arm_bones, find_gun_points, hold_pose, swing_pose)
                    .chain()
                    .after(TransformSystems::Propagate)
                    .after(crate::foot_ik::FootIkSystems),
            )
            .add_systems(OnEnter(GameState::Menu), clear_flights);
    }
}

/// Оружие в руках у своего игрока (по последнему инвентарю от сервера).
pub fn gun_in_hands<'a>(
    mine: &'a MyInventory,
    catalog: &'a ItemCatalog,
) -> Option<(&'a ItemStack, &'a GunDef)> {
    let stack = mine.0.as_ref()?.in_hands()?;
    let gun = catalog.get(stack.item)?.gun.as_ref()?;
    Some((stack, gun))
}

/// Холодное оружие в руках у своего игрока.
pub fn melee_in_hands<'a>(
    mine: &'a MyInventory,
    catalog: &'a ItemCatalog,
) -> Option<&'a shared::melee::MeleeDef> {
    let stack = mine.0.as_ref()?.in_hands()?;
    catalog.get(stack.item)?.melee.as_ref()
}

/// Своя стрельба: номера выстрелов, ещё не разобранные сервером, когда
/// можно стрелять снова и перезарядка.
#[derive(Resource, Default)]
struct MyGun {
    next_shot: u16,
    /// Выстрелы, о которых сервер ещё не сказал, что разобрал.
    pending: VecDeque<u16>,
    /// Раньше этого времени не стреляем (скорострельность), с.
    next_allowed: f64,
    /// Перезарядка идёт до этого времени, с.
    reload_until: Option<f64>,
}

impl MyGun {
    /// Сколько патронов в оружии с учётом ещё не разобранных выстрелов.
    fn loaded(&self, stack: &ItemStack) -> u16 {
        stack.loaded.saturating_sub(self.pending.len() as u16)
    }
}

/// Модели, сетки и материалы для оружия и эффектов.
#[derive(Resource)]
struct WeaponAssets {
    tracer: (Handle<Mesh>, Handle<StandardMaterial>),
    flash: (Handle<Mesh>, Handle<StandardMaterial>),
    blood: (Handle<Mesh>, Handle<StandardMaterial>),
    dust: (Handle<Mesh>, Handle<StandardMaterial>),
    placeholder: (Handle<Mesh>, Handle<StandardMaterial>),
    melee: MeleeLooks,
}

pub(crate) fn weapon_file(model: &str) -> String {
    format!("weapons/{model}.glb")
}

pub(crate) fn model_exists(model: &str) -> bool {
    let base = std::env::var_os("CARGO_MANIFEST_DIR")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::current_exe().ok()?.parent().map(Into::into))
        .unwrap_or_default();
    base.join(crate::assets_dir())
        .join(weapon_file(model))
        .exists()
}

/// Где дуло у модели (в её осях). Печатает `tools/convert_synty_weapons.py`.
fn muzzle_of(model: &str) -> Vec3 {
    match model {
        "pistol_01" => Vec3::new(0.0, 0.050, -0.213),
        _ => Vec3::new(0.0, 0.05, -0.25),
    }
}

fn setup_assets(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let glow = |materials: &mut Assets<StandardMaterial>, color: Color, power: f32| {
        materials.add(StandardMaterial {
            base_color: color,
            emissive: color.to_linear() * power,
            unlit: true,
            ..default()
        })
    };
    let tracer = (
        meshes.add(Cuboid::new(0.02, 0.02, TRACER_LENGTH)),
        glow(&mut materials, Color::srgb(1.0, 0.85, 0.45), 8.0),
    );
    let flash = (
        meshes.add(Sphere::new(0.07)),
        glow(&mut materials, Color::srgb(1.0, 0.75, 0.3), 20.0),
    );
    let blood = (
        meshes.add(Cuboid::from_length(0.05)),
        materials.add(StandardMaterial {
            base_color: Color::srgb(0.45, 0.02, 0.02),
            perceptual_roughness: 0.6,
            ..default()
        }),
    );
    let dust = (
        meshes.add(Cuboid::from_length(0.06)),
        materials.add(StandardMaterial {
            base_color: Color::srgb(0.45, 0.4, 0.33),
            perceptual_roughness: 1.0,
            ..default()
        }),
    );
    let placeholder = (
        meshes.add(Cuboid::new(0.04, 0.12, 0.22)),
        materials.add(StandardMaterial {
            base_color: Color::srgb(0.1, 0.1, 0.1),
            perceptual_roughness: 0.5,
            ..default()
        }),
    );
    let melee = MeleeLooks::new(&mut meshes, &mut materials);
    commands.insert_resource(WeaponAssets {
        melee,
        tracer,
        flash,
        blood,
        dust,
        placeholder,
    });
}

// ----------------------------------------------------------------- выстрел

/// Сервер разобрал выстрелы и сказал, идёт ли перезарядка.
fn sync_status(time: Res<Time<Real>>, status: Res<MyWeaponStatus>, mut gun: ResMut<MyGun>) {
    if !status.is_changed() {
        return;
    }
    let Some(status) = status.0 else { return };
    gun.pending.retain(|&s| shot_newer(s, status.last_shot));
    let now = time.elapsed_secs_f64();
    gun.reload_until = (status.reload_left > 0.0).then(|| now + status.reload_left as f64);
}


fn reload(
    time: Res<Time<Real>>,
    keys: Res<ButtonInput<KeyCode>>,
    mouse: Res<ButtonInput<MouseButton>>,
    settings: Res<Settings>,
    focus: Focus,
    mine: Res<MyInventory>,
    catalog: Res<ItemCatalog>,
    player: Option<Single<Has<Seated>, With<LocalPlayer>>>,
    mut gun: ResMut<MyGun>,
    mut senders: Query<&mut MessageSender<Reload>, With<Client>>,
    mut sounds: MessageWriter<PlaySfx>,
) {
    let Some(seated) = player.map(|p| *p) else {
        return;
    };
    if !focus.hands_free()
        || seated
        || !settings
            .bindings
            .just_pressed(Control::Reload, &keys, &mouse)
    {
        return;
    }
    if request_reload(
        time.elapsed_secs_f64(),
        &mine,
        &catalog,
        &mut gun,
        &mut senders,
    ) {
        sounds.write(PlaySfx::ui(Sfx::Reload));
    }
}

/// Просим сервер перезарядить, если есть что и чем. `true` = попросили.
fn request_reload(
    now: f64,
    mine: &MyInventory,
    catalog: &ItemCatalog,
    gun: &mut MyGun,
    senders: &mut Query<&mut MessageSender<Reload>, With<Client>>,
) -> bool {
    let Some((stack, def)) = gun_in_hands(mine, catalog) else {
        return false;
    };
    let has_ammo = catalog
        .by_key(&def.ammo)
        .zip(mine.0.as_ref())
        .is_some_and(|(ammo, inv)| inv.count_item(ammo.id) > 0);
    if gun.reload_until.is_some() || gun.loaded(stack) >= def.capacity || !has_ammo {
        return false;
    }
    gun.reload_until = Some(now + def.reload as f64);
    for mut sender in senders.iter_mut() {
        sender.send::<WeaponChannel>(Reload);
    }
    true
}

/// Нажал «выстрел» с оружием в руках: пуля вылетает сразу, серверу
/// уходит [`Fire`]. Пусто: перезарядка.
#[allow(clippy::too_many_arguments)]
#[allow(clippy::type_complexity)]
fn fire(
    (time, keys, mouse, settings, focus, mine, catalog, mode): (
        Res<Time<Real>>,
        Res<ButtonInput<KeyCode>>,
        Res<ButtonInput<MouseButton>>,
        Res<Settings>,
        Focus,
        Res<MyInventory>,
        Res<ItemCatalog>,
        Res<CameraMode>,
    ),
    window: Single<&Window>,
    camera: Single<(&Camera, &GlobalTransform), With<GameCamera>>,
    player: Option<
        Single<(Entity, &GlobalTransform, Has<Seated>, Option<&AimPose>), With<LocalPlayer>>,
    >,
    muzzles: Query<(&Muzzle, &GlobalTransform)>,
    zombies: Query<(&ZombieId, &GlobalTransform)>,
    obstacles: Obstacles,
    mut gun: ResMut<MyGun>,
    mut flights: ResMut<Flights>,
    (mut senders, mut reload_senders): (
        Query<&mut MessageSender<Fire>, With<Client>>,
        Query<&mut MessageSender<Reload>, With<Client>>,
    ),
    (mut slides, parents): (Query<(&mut Slide, &ChildOf)>, Query<&ChildOf>),
    assets: Option<Res<WeaponAssets>>,
    mut commands: Commands,
) {
    let Some((me, body, seated, pose)) = player.map(|p| *p) else {
        return;
    };
    let aiming = pose.is_some_and(|p| p.raised);
    let Some(assets) = assets else { return };
    // Не в меню и не в окне, и клик не тот, которым закрыли паузу.
    if !focus.hands_free() || seated {
        return;
    }
    let Some((stack, def)) = gun_in_hands(&mine, &catalog) else {
        return;
    };
    let b = &settings.bindings;
    let trigger = if def.auto {
        b.pressed(Control::Punch, &keys, &mouse)
    } else {
        b.just_pressed(Control::Punch, &keys, &mouse)
    };
    let now = time.elapsed_secs_f64();
    if !trigger || now < gun.next_allowed || gun.reload_until.is_some() {
        return;
    }
    if gun.loaded(stack) == 0 {
        if b.just_pressed(Control::Punch, &keys, &mouse) {
            // Щелчок пустого оружия, и сразу перезарядка, если есть патроны.
            commands.write_message(PlaySfx::ui(Sfx::DryFire));
            if request_reload(now, &mine, &catalog, &mut gun, &mut reload_senders) {
                commands.write_message(PlaySfx::ui(Sfx::Reload));
            }
        }
        return;
    }

    // Дуло: у модели в руке, иначе у правого плеча.
    let muzzle = muzzles
        .iter()
        .find(|(m, _)| m.owner == me)
        .map(|(_, g)| g.translation())
        .unwrap_or_else(|| {
            body.translation() + Vec3::Y * 1.4 + body.right() * 0.25 + body.forward() * 0.4
        });

    // Точка прицела.
    let (camera, camera_tf) = *camera;
    let ray = match *mode {
        CameraMode::ThirdPerson => {
            let center = camera.logical_viewport_size().map(|s| s / 2.0);
            center.and_then(|c| camera.viewport_to_world(camera_tf, c).ok())
        }
        CameraMode::TopDown => window
            .cursor_position()
            .and_then(|c| camera.viewport_to_world(camera_tf, c).ok()),
    };
    let Some(ray) = ray else { return };
    let grid = ZombieGrid::build(&zombies);
    let along = |t: f32| ray.origin + *ray.direction * t;
    let mut aim_dist = AIM_RANGE;
    if let Some(t) = obstacles.first_hit(ray.origin, along(AIM_RANGE)) {
        aim_dist = t * AIM_RANGE;
    }
    if *mode == CameraMode::ThirdPerson
        && let Some((t, _, _)) = grid.first_hit(ray.origin, along(aim_dist), &[])
    {
        aim_dist *= t;
    }
    let mut aim = along(aim_dist);
    if *mode == CameraMode::TopDown {
        // Сверху: ровно по горизонтали в сторону точки под курсором.
        aim.y = muzzle.y;
    }

    // Разброс: каждая пуля (дробина) со случайным наклоном в конусе. Когда
    // целится, конус вдвое уже.
    let shot = gun.next_shot.wrapping_add(1);
    let pellets = def.pellets.max(1);
    gun.next_shot = shot.wrapping_add(pellets as u16 - 1);
    let mut rng = Rng(((shot as u64) << 32) ^ now.to_bits());
    let forward = (aim - muzzle).normalize_or(*body.forward());
    let cone = def.spread.to_radians() * if aiming { AIM_SPREAD } else { 1.0 };
    let side = forward.any_orthonormal_vector();
    let dirs: Vec<Vec3> = (0..pellets)
        .map(|_| {
            let spread = cone * rng.unit().sqrt();
            let turn = rng.unit() * core::f32::consts::TAU;
            (Quat::from_axis_angle(forward, turn) * Quat::from_axis_angle(side, spread) * forward)
                .normalize()
        })
        .collect();

    let fire = Fire {
        shot,
        origin: muzzle,
        dirs,
    };
    for mut sender in &mut senders {
        sender.send::<WeaponChannel>(fire.clone());
    }
    gun.pending.push_back(fire.last_shot());
    for (i, dir) in fire.dirs.iter().enumerate() {
        let number = shot.wrapping_add(i as u16);
        flights.0.push(Flight::new(muzzle, *dir, def, Some(number)));
    }
    gun.next_allowed = now + 1.0 / def.rate as f64;
    spawn_flash(&mut commands, &assets, muzzle);
    commands.write_message(PlaySfx::at(Sfx::Shot, muzzle));
    // Затвор своего оружия назад.
    for (mut slide, parent) in &mut slides {
        if parents
            .iter_ancestors(parent.parent())
            .chain([parent.parent()])
            .any(|a| a == me)
        {
            slide.kick = SLIDE_SECS;
        }
    }
}

/// Чужие выстрелы: вспышка и пуля (только картинка).
fn receive_shots(
    catalog: Res<ItemCatalog>,
    assets: Option<Res<WeaponAssets>>,
    mut receivers: Query<&mut MessageReceiver<ShotFired>, With<Client>>,
    mut flights: ResMut<Flights>,
    mut commands: Commands,
) {
    let Some(assets) = assets else { return };
    for mut receiver in &mut receivers {
        for shot in receiver.receive() {
            let Some(gun) = catalog.get(shot.item).and_then(|d| d.gun.as_ref()) else {
                continue;
            };
            for dir in &shot.dirs {
                flights.0.push(Flight::new(shot.origin, *dir, gun, None));
            }
            spawn_flash(&mut commands, &assets, shot.origin);
            commands.write_message(PlaySfx::at(Sfx::Shot, shot.origin));
        }
    }
}

