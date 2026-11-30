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

use std::collections::VecDeque;

use avian3d::prelude::*;
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use lightyear::prelude::{Client, MessageReceiver, MessageSender};
use shared::inventory::{ItemCatalog, ItemStack};
use shared::inventory_net::{MyInventory, Outfit};
use shared::physics::GameLayer;
use shared::seat::Seated;
use shared::terrain::Terrain;
use shared::weapon::{
    BULLET_MAX_TIME, Fire, GunDef, HitClaim, HitZone, MyWeaponStatus, Reload, ShotFired,
    WeaponChannel, bullet_at, bullet_velocity, segment_hits_body, shot_newer,
};
use shared::zombie::{Rng, ZombieId};
use shared::{Player, STANDING_HEIGHT};

use crate::camera::{CameraMode, GameCamera};
use crate::net::GameState;
use crate::player::LocalPlayer;
use crate::settings::{Control, Settings};
use crate::ui::{Screen, UiFont};

/// Дальше этого прицел не ищет, м.
const AIM_RANGE: f32 = 300.0;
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

impl Plugin for WeaponPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<MyGun>()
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
                    update_ammo_text,
                ),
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
}

fn weapon_file(model: &str) -> String {
    format!("weapons/{model}.glb")
}

fn model_exists(model: &str) -> bool {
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
    commands.insert_resource(WeaponAssets {
        tracer,
        flash,
        blood,
        dust,
        placeholder,
    });
}

// ------------------------------------------------------------ оружие в руке

/// Висит на персонаже: какое оружие у него в руке и сущность модели.
#[derive(Component)]
struct Held {
    item: Option<u16>,
    model: Option<Entity>,
}

/// Модель оружия в руке.
#[derive(Component)]
struct GunModel;

/// Точка дула (дочерняя к модели оружия).
#[derive(Component)]
struct Muzzle {
    owner: Entity,
}

/// Затвор: где стоит и сколько ещё откатываться.
#[derive(Component)]
struct Slide {
    rest: Vec3,
    kick: f32,
}

/// Каждому персонажу: в правую руку модель того, что у него в руках
/// (только оружие; остальные вещи в руке пока не видны).
fn hold_guns(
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
        let gun = outfit
            .in_hands
            .and_then(|id| Some((id, catalog.get(id)?.gun.as_ref()?)));
        let want = gun.map(|(id, _)| id);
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
        if let (Some((_, gun)), Some(hand)) = (gun, hand) {
            // Кость может быть в масштабе модели (Mixamo в сантиметрах):
            // оружие в метрах, масштаб убираем.
            let scale = globals
                .get(hand)
                .map_or(1.0, |g| g.compute_transform().scale.x.max(1e-4));
            let transform = Transform {
                translation: GRIP_OFFSET / scale,
                // Ствол (-Z модели) вдоль пальцев (+Y кости), верх (+Y) к большому пальцу.
                rotation: Quat::from_rotation_x(core::f32::consts::FRAC_PI_2)
                    * Quat::from_rotation_y(core::f32::consts::PI),
                scale: Vec3::splat(1.0 / scale),
            };
            let entity = commands
                .spawn((
                    Name::new("GunModel"),
                    GunModel,
                    transform,
                    Visibility::default(),
                    ChildOf(hand),
                ))
                .id();
            if model_exists(&gun.model) {
                commands.entity(entity).insert(WorldAssetRoot(
                    asset_server.load(GltfAssetLabel::Scene(0).from_asset(weapon_file(&gun.model))),
                ));
            } else {
                commands.entity(entity).with_child((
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
            model = Some(entity);
        }
        commands.entity(player).insert(Held { item: want, model });
    }
}

/// Модель оружия загрузилась: находим затвор, чтобы двигать его при выстреле.
fn attach_muzzles(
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

/// Можно ли сейчас стрелять и перезаряжаться (не в меню, не в машине,
/// инвентарь закрыт).
fn hands_free(
    screen: &Screen,
    inventory: &crate::inventory::InventoryOpen,
    dev_menu: &crate::dev_menu::DevMenuOpen,
    seated: bool,
) -> bool {
    *screen == Screen::None && !inventory.0 && !dev_menu.0 && !seated
}

fn reload(
    time: Res<Time<Real>>,
    keys: Res<ButtonInput<KeyCode>>,
    mouse: Res<ButtonInput<MouseButton>>,
    settings: Res<Settings>,
    screen: Res<Screen>,
    inventory: Res<crate::inventory::InventoryOpen>,
    dev_menu: Res<crate::dev_menu::DevMenuOpen>,
    mine: Res<MyInventory>,
    catalog: Res<ItemCatalog>,
    player: Option<Single<Has<Seated>, With<LocalPlayer>>>,
    mut gun: ResMut<MyGun>,
    mut senders: Query<&mut MessageSender<Reload>, With<Client>>,
) {
    let Some(seated) = player.map(|p| *p) else {
        return;
    };
    if !hands_free(&screen, &inventory, &dev_menu, seated)
        || !settings
            .bindings
            .just_pressed(Control::Reload, &keys, &mouse)
    {
        return;
    }
    request_reload(
        time.elapsed_secs_f64(),
        &mine,
        &catalog,
        &mut gun,
        &mut senders,
    );
}

/// Просим сервер перезарядить, если есть что и чем.
fn request_reload(
    now: f64,
    mine: &MyInventory,
    catalog: &ItemCatalog,
    gun: &mut MyGun,
    senders: &mut Query<&mut MessageSender<Reload>, With<Client>>,
) {
    let Some((stack, def)) = gun_in_hands(mine, catalog) else {
        return;
    };
    let has_ammo = catalog
        .by_key(&def.ammo)
        .zip(mine.0.as_ref())
        .is_some_and(|(ammo, inv)| inv.count_item(ammo.id) > 0);
    if gun.reload_until.is_some() || gun.loaded(stack) >= def.capacity || !has_ammo {
        return;
    }
    gun.reload_until = Some(now + def.reload as f64);
    for mut sender in senders.iter_mut() {
        sender.send::<WeaponChannel>(Reload);
    }
}

/// Нажал «выстрел» с оружием в руках: пуля вылетает сразу, серверу
/// уходит [`Fire`]. Пусто: перезарядка.
#[allow(clippy::too_many_arguments)]
#[allow(clippy::type_complexity)]
fn fire(
    (time, keys, mouse, settings, screen, inventory, dev_menu, mine, catalog, mode): (
        Res<Time<Real>>,
        Res<ButtonInput<KeyCode>>,
        Res<ButtonInput<MouseButton>>,
        Res<Settings>,
        Res<Screen>,
        Res<crate::inventory::InventoryOpen>,
        Res<crate::dev_menu::DevMenuOpen>,
        Res<MyInventory>,
        Res<ItemCatalog>,
        Res<CameraMode>,
    ),
    window: Single<&Window>,
    camera: Single<(&Camera, &GlobalTransform), With<GameCamera>>,
    player: Option<Single<(Entity, &GlobalTransform, Has<Seated>), With<LocalPlayer>>>,
    muzzles: Query<(&Muzzle, &GlobalTransform)>,
    zombies: Query<(&ZombieId, &GlobalTransform)>,
    (terrain, spatial): (Option<Res<Terrain>>, SpatialQuery),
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
    let Some((me, body, seated)) = player.map(|p| *p) else {
        return;
    };
    let Some(assets) = assets else { return };
    if !hands_free(&screen, &inventory, &dev_menu, seated) {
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
            request_reload(now, &mine, &catalog, &mut gun, &mut reload_senders);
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
    if let Some(t) = first_obstacle(ray.origin, along(AIM_RANGE), terrain.as_deref(), &spatial) {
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

    // Разброс: случайный наклон в конусе.
    gun.next_shot = gun.next_shot.wrapping_add(1);
    let shot = gun.next_shot;
    let mut rng = Rng(((shot as u64) << 32) ^ now.to_bits());
    let forward = (aim - muzzle).normalize_or(*body.forward());
    let spread = def.spread.to_radians() * rng.unit().sqrt();
    let turn = rng.unit() * core::f32::consts::TAU;
    let side = forward.any_orthonormal_vector();
    let dir =
        (Quat::from_axis_angle(forward, turn) * Quat::from_axis_angle(side, spread) * forward)
            .normalize();

    for mut sender in &mut senders {
        sender.send::<WeaponChannel>(Fire {
            shot,
            origin: muzzle,
            dir,
        });
    }
    gun.pending.push_back(shot);
    gun.next_allowed = now + 1.0 / def.rate as f64;
    flights.0.push(Flight::new(muzzle, dir, def, Some(shot)));
    spawn_flash(&mut commands, &assets, muzzle);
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
            flights
                .0
                .push(Flight::new(shot.origin, shot.dir, gun, None));
            spawn_flash(&mut commands, &assets, shot.origin);
        }
    }
}

// ------------------------------------------------------------- пули в полёте

/// Пуля в полёте.
struct Flight {
    origin: Vec3,
    velocity: Vec3,
    drag: f32,
    /// Сколько уже летит, с.
    t: f32,
    /// Свой выстрел: номер (о попаданиях пишем серверу). Чужой: `None`.
    shot: Option<u16>,
    /// Сколько тел ещё пробьёт.
    pierce: u8,
    /// В кого уже попала.
    hit: Vec<u32>,
    /// Светящийся след.
    tracer: Option<Entity>,
}

impl Flight {
    fn new(origin: Vec3, dir: Vec3, gun: &GunDef, shot: Option<u16>) -> Self {
        Self {
            origin,
            velocity: dir * gun.speed,
            drag: gun.drag,
            t: 0.0,
            shot,
            pierce: gun.pierce,
            hit: Vec::new(),
            tracer: None,
        }
    }

    fn at(&self, t: f32) -> Vec3 {
        bullet_at(self.origin, self.velocity, self.drag, t)
    }
}

#[derive(Resource, Default)]
struct Flights(Vec<Flight>);

/// Зомби по клеткам [`CELL`] м: где стоят (как нарисованы).
struct ZombieGrid(HashMap<IVec2, Vec<(u32, Vec3)>>);

impl ZombieGrid {
    fn build(zombies: &Query<(&ZombieId, &GlobalTransform)>) -> Self {
        let mut map: HashMap<IVec2, Vec<(u32, Vec3)>> = HashMap::default();
        for (id, tf) in zombies {
            let p = tf.translation();
            map.entry(cell_of(p)).or_default().push((id.0, p));
        }
        Self(map)
    }

    /// Первый зомби на отрезке (кроме `skip`): доля пути, номер, ступни.
    fn first_hit(&self, a: Vec3, b: Vec3, skip: &[u32]) -> Option<(f32, u32, Vec3)> {
        if self.0.is_empty() {
            return None;
        }
        let mut best: Option<(f32, u32, Vec3)> = None;
        // Клетки вдоль отрезка шагами в полклетки, с соседями.
        let steps = ((b - a).xz().length() / (CELL * 0.5)).ceil().max(1.0) as i32;
        let mut seen: Vec<IVec2> = Vec::new();
        for i in 0..=steps {
            let p = a.lerp(b, i as f32 / steps as f32);
            let c = cell_of(p);
            for dz in -1..=1 {
                for dx in -1..=1 {
                    let cell = c + IVec2::new(dx, dz);
                    if seen.contains(&cell) {
                        continue;
                    }
                    seen.push(cell);
                    for &(id, feet) in self.0.get(&cell).into_iter().flatten() {
                        if skip.contains(&id) {
                            continue;
                        }
                        if let Some(t) = segment_hits_body(a, b, feet)
                            && best.is_none_or(|(bt, _, _)| t < bt)
                        {
                            best = Some((t, id, feet));
                        }
                    }
                }
            }
        }
        best
    }
}

fn cell_of(p: Vec3) -> IVec2 {
    IVec2::new((p.x / CELL).floor() as i32, (p.z / CELL).floor() as i32)
}

/// Первое препятствие на отрезке: земля (по рельефу, шагами в метр) или
/// что-то в физике (машина, куски земли). Доля пути от `a`.
fn first_obstacle(
    a: Vec3,
    b: Vec3,
    terrain: Option<&Terrain>,
    spatial: &SpatialQuery,
) -> Option<f32> {
    let len = a.distance(b);
    let mut best: Option<f32> = None;
    if let Some(terrain) = terrain {
        let steps = len.ceil().max(1.0) as usize;
        let mut prev = 0.0;
        for i in 1..=steps {
            let k = i as f32 / steps as f32;
            let p = a.lerp(b, k);
            if p.y < terrain.height(p.x, p.z) {
                // Уточняем между прошлым шагом и этим.
                let (mut lo, mut hi) = (prev, k);
                for _ in 0..8 {
                    let mid = 0.5 * (lo + hi);
                    let q = a.lerp(b, mid);
                    if q.y < terrain.height(q.x, q.z) {
                        hi = mid;
                    } else {
                        lo = mid;
                    }
                }
                best = Some(hi);
                break;
            }
            prev = k;
        }
    }
    if let Ok(dir) = Dir3::new(b - a) {
        let filter = SpatialQueryFilter::from_mask(GameLayer::World);
        if let Some(hit) = spatial.cast_ray(a, dir, len, true, &filter) {
            let k = hit.distance / len.max(1e-6);
            best = Some(best.map_or(k, |b| b.min(k)));
        }
    }
    best
}

/// Ведём пули: каждый кадр отрезок пути, что он задел.
#[allow(clippy::too_many_arguments)]
fn fly_bullets(
    time: Res<Time>,
    terrain: Option<Res<Terrain>>,
    spatial: SpatialQuery,
    zombies: Query<(&ZombieId, &GlobalTransform)>,
    assets: Option<Res<WeaponAssets>>,
    mut flights: ResMut<Flights>,
    mut tracers: Query<&mut Transform>,
    mut senders: Query<&mut MessageSender<HitClaim>, With<Client>>,
    mut commands: Commands,
) {
    let Some(assets) = assets else { return };
    if flights.0.is_empty() {
        return;
    }
    let dt = time.delta_secs();
    let grid = ZombieGrid::build(&zombies);
    let mut seed = Rng(time.elapsed().as_nanos() as u64);
    flights.0.retain_mut(|f| {
        let t0 = f.t;
        let t1 = (f.t + dt).min(BULLET_MAX_TIME);
        let (a, b) = (f.at(t0), f.at(t1));
        f.t = t1;
        // Где пуля остановится на этом отрезке.
        let mut stop = first_obstacle(a, b, terrain.as_deref(), &spatial);
        let mut end = 1.0f32;
        // Зомби по очереди вдоль отрезка, пока пробивает.
        let mut from = 0.0f32;
        while f.pierce > 0 {
            let limit = stop.unwrap_or(1.0);
            let start = a.lerp(b, from);
            let Some((k, id, feet)) = grid.first_hit(start, a.lerp(b, limit), &f.hit) else {
                break;
            };
            let k = from + k * (limit - from);
            let point = a.lerp(b, k);
            f.hit.push(id);
            f.pierce -= 1;
            spawn_burst(
                &mut commands,
                &assets.blood,
                point,
                -f.velocity.normalize_or_zero(),
                8,
                &mut seed,
            );
            if let Some(shot) = f.shot {
                let zone = HitZone::at_height((point.y - feet.y).clamp(0.0, STANDING_HEIGHT));
                for mut sender in &mut senders {
                    sender.send::<WeaponChannel>(HitClaim {
                        shot,
                        zombie: id,
                        point,
                        zone,
                    });
                }
            }
            if f.pierce == 0 {
                stop = Some(k);
            }
            from = k;
        }
        let done = match stop {
            Some(k) => {
                end = k;
                // В землю или машину: пыль. (В зомби кровь уже есть.)
                if f.pierce > 0 || k < 1.0 {
                    let point = a.lerp(b, k);
                    if f.pierce > 0 {
                        spawn_burst(&mut commands, &assets.dust, point, Vec3::Y, 6, &mut seed);
                    }
                }
                true
            }
            None => t1 >= BULLET_MAX_TIME,
        };
        // След: от точки пули назад вдоль полёта.
        let head = a.lerp(b, end);
        let dir = bullet_velocity(f.velocity, f.drag, t1).normalize_or(Vec3::NEG_Z);
        let travelled = f.origin.distance(head);
        let length = TRACER_LENGTH.min(travelled);
        let center = head - dir * (length * 0.5);
        let transform = Transform::from_translation(center)
            .looking_to(dir, Vec3::Y)
            .with_scale(Vec3::new(1.0, 1.0, length / TRACER_LENGTH));
        match f.tracer.and_then(|e| tracers.get_mut(e).ok()) {
            Some(mut tf) => *tf = transform,
            None => {
                f.tracer = Some(
                    commands
                        .spawn((
                            Name::new("Tracer"),
                            Mesh3d(assets.tracer.0.clone()),
                            MeshMaterial3d(assets.tracer.1.clone()),
                            transform,
                        ))
                        .id(),
                );
            }
        }
        if done && let Some(e) = f.tracer.take() {
            commands.entity(e).despawn();
        }
        !done
    });
}

fn clear_flights(mut flights: ResMut<Flights>, mut commands: Commands) {
    for f in flights.0.drain(..) {
        if let Some(e) = f.tracer {
            commands.entity(e).despawn();
        }
    }
}

// ----------------------------------------------------------------- эффекты

/// Вспышка у дула: светящийся шарик и свет на пару кадров.
#[derive(Component)]
struct Flash(f32);

fn spawn_flash(commands: &mut Commands, assets: &WeaponAssets, at: Vec3) {
    commands.spawn((
        Name::new("MuzzleFlash"),
        Flash(FLASH_SECS),
        Mesh3d(assets.flash.0.clone()),
        MeshMaterial3d(assets.flash.1.clone()),
        Transform::from_translation(at),
        PointLight {
            color: Color::srgb(1.0, 0.8, 0.5),
            intensity: 60_000.0,
            range: 8.0,
            shadow_maps_enabled: false,
            ..default()
        },
    ));
}

fn fade_flashes(time: Res<Time>, mut flashes: Query<(Entity, &mut Flash)>, mut commands: Commands) {
    for (entity, mut flash) in &mut flashes {
        flash.0 -= time.delta_secs();
        if flash.0 <= 0.0 {
            commands.entity(entity).despawn();
        }
    }
}

/// Затвор отскакивает назад (+Z модели) и возвращается.
fn kick_slides(time: Res<Time>, mut slides: Query<(&mut Slide, &mut Transform)>) {
    for (mut slide, mut transform) in &mut slides {
        if slide.kick <= 0.0 {
            continue;
        }
        slide.kick = (slide.kick - time.delta_secs()).max(0.0);
        let k = slide.kick / SLIDE_SECS;
        transform.translation = slide.rest + Vec3::Z * SLIDE_KICK * k;
    }
}

/// Кусочки крови или пыли: летят, падают, пропадают.
#[derive(Component)]
struct Particle {
    velocity: Vec3,
    life: f32,
}

fn spawn_burst(
    commands: &mut Commands,
    look: &(Handle<Mesh>, Handle<StandardMaterial>),
    at: Vec3,
    toward: Vec3,
    count: usize,
    rng: &mut Rng,
) {
    for _ in 0..count {
        let r = Vec3::new(rng.unit() - 0.5, rng.unit() - 0.5, rng.unit() - 0.5) * 2.0;
        let velocity = (toward * 1.5 + r) * 1.8 + Vec3::Y * 1.0;
        commands.spawn((
            Particle {
                velocity,
                life: 0.4 + rng.unit() * 0.4,
            },
            Mesh3d(look.0.clone()),
            MeshMaterial3d(look.1.clone()),
            Transform::from_translation(at).with_scale(Vec3::splat(0.6 + rng.unit() * 0.8)),
        ));
    }
}

fn move_particles(
    time: Res<Time>,
    mut particles: Query<(Entity, &mut Particle, &mut Transform)>,
    mut commands: Commands,
) {
    let dt = time.delta_secs();
    for (entity, mut p, mut transform) in &mut particles {
        p.life -= dt;
        if p.life <= 0.0 {
            commands.entity(entity).despawn();
            continue;
        }
        p.velocity.y -= shared::GRAVITY * dt;
        transform.translation += p.velocity * dt;
    }
}

// ---------------------------------------------------------- патроны на экране

#[derive(Component)]
struct AmmoText;

fn spawn_ammo_text(mut commands: Commands, font: Res<UiFont>) {
    commands.spawn((
        AmmoText,
        Text::new(""),
        font.text(26.0),
        TextColor(Color::srgba(1.0, 1.0, 1.0, 0.92)),
        TextShadow::default(),
        Node {
            position_type: PositionType::Absolute,
            right: px(28),
            bottom: px(24),
            ..default()
        },
        Visibility::Hidden,
    ));
}

/// «12 / 30»: в оружии / с собой. Во время перезарядки «Перезарядка».
fn update_ammo_text(
    time: Res<Time<Real>>,
    settings: Res<Settings>,
    screen: Res<Screen>,
    state: Res<State<GameState>>,
    mine: Res<MyInventory>,
    catalog: Res<ItemCatalog>,
    gun: Res<MyGun>,
    text: Single<(&mut Text, &mut Visibility), With<AmmoText>>,
) {
    let (mut text, mut visibility) = text.into_inner();
    let in_game = *screen == Screen::None && *state.get() == GameState::InGame && settings.show_hud;
    let shown = gun_in_hands(&mine, &catalog).filter(|_| in_game);
    let wanted = if shown.is_some() {
        Visibility::Inherited
    } else {
        Visibility::Hidden
    };
    if *visibility != wanted {
        *visibility = wanted;
    }
    let Some((stack, def)) = shown else { return };
    let carried = catalog
        .by_key(&def.ammo)
        .zip(mine.0.as_ref())
        .map_or(0, |(ammo, inv)| inv.count_item(ammo.id));
    let reloading = gun
        .reload_until
        .is_some_and(|t| t > time.elapsed_secs_f64());
    let line = if reloading {
        format!("Перезарядка… / {carried}")
    } else {
        format!("{} / {carried}", gun.loaded(stack))
    };
    if text.0 != line {
        text.0 = line;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_finds_nearest_zombie_on_path() {
        let mut map: HashMap<IVec2, Vec<(u32, Vec3)>> = HashMap::default();
        for (id, p) in [
            (1, Vec3::new(0.0, 0.0, -10.0)),
            (2, Vec3::new(0.0, 0.0, -5.0)),
            (3, Vec3::new(3.0, 0.0, -7.0)),
        ] {
            map.entry(cell_of(p)).or_default().push((id, p));
        }
        let grid = ZombieGrid(map);
        let (a, b) = (Vec3::new(0.0, 1.4, 0.0), Vec3::new(0.0, 1.4, -20.0));
        let (t, id, _) = grid.first_hit(a, b, &[]).unwrap();
        assert_eq!(id, 2);
        assert!((a.lerp(b, t).z - (-5.0 + 0.3)).abs() < 1e-3);
        // Первого уже пробили: следующий.
        assert_eq!(grid.first_hit(a, b, &[2]).unwrap().1, 1);
        // Отрезок до них не доходит.
        assert!(grid.first_hit(a, Vec3::new(0.0, 1.4, -3.0), &[]).is_none());
    }
}
