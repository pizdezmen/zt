//! Сервер игры. Один и тот же код работает:
//! - внутри игры, когда играешь один (сервер локально, см. `client`);
//! - отдельной программой `dedicated` для сетевой игры.
//!
//! Сервер создаёт или загружает мир ([`world`]), отдаёт рельеф каждому
//! подключившемуся, создаёт ему персонажа, ставит машину, сажает в неё и
//! высаживает, считает движение по вводу от клиентов и рассылает результат всем.

pub mod changes;
pub mod dev;
pub mod inbox;
pub mod inventory;
pub mod melee;
pub mod needs;
pub mod population;
pub mod ron_file;
pub mod saves;
pub mod vehicle_wear;
pub mod weapon;
pub mod world;
pub mod world_cars;
pub mod zombie_brain;
pub mod zombie_damage;
pub mod zombie_nav;
pub mod zombie_net;

use core::net::{IpAddr, Ipv4Addr, SocketAddr};

use std::sync::Arc;

use bevy::prelude::*;
use lightyear::connection::client::Connected;
use lightyear::connection::host::HostClient;
use lightyear::netcode::NetcodeServer;
use lightyear::prelude::server::*;
use lightyear::prelude::*;
use shared::perf::{Part, PerfChannel, PerfReport};
use shared::tick::Tick;
use shared::terrain::{PIECE_SIZE, Plan, Terrain, TerrainChannel, TerrainPiece, pack_world};
use shared::inventory_net::Outfit;
use shared::needs::Stamina;
use shared::vehicle::{self, HandledUse, Vehicle, VehicleKind, VehicleState};
use shared::zombie::{self, ZombieBody};
use shared::{Facing, PRIVATE_KEY, PROTOCOL_ID, Player, SimPosition};

/// Как часто сервер рассылает состояние мира клиентам.
const SEND_INTERVAL: core::time::Duration = core::time::Duration::from_millis(50);
/// Сколько кусков рельефа отправлять одному игроку за тик.
const PIECES_PER_FRAME: usize = 4;

pub struct GameServerPlugin;

impl Plugin for GameServerPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(ReplicationMetadata::new(SEND_INTERVAL))
            .add_plugins((
                zombie_damage::plugin,
                inventory::InventoryPlugin,
                needs::NeedsPlugin,
                weapon::WeaponPlugin,
                melee::MeleePlugin,
                dev::DevPlugin,
                zombie_brain::ZombieBrainPlugin,
                saves::SavesPlugin,
                population::PopulationPlugin,
                world_cars::WorldCarsPlugin,
                vehicle_wear::VehicleWearPlugin,
            ))
            .add_observer(on_new_link)
            .add_observer(on_connected)
            .add_systems(
                FixedUpdate,
                (
                    vehicle::seat_requests.in_set(vehicle::VehicleSystems::Seats),
                    spawn_car.in_set(Tick::Effects),
                    upload_terrain.in_set(Tick::Send),
                ),
            )
            .init_resource::<NextZombieId>()
            .add_plugins(zombie_net::plugin)
            .add_systems(Update, send_perf.run_if(resource_changed::<PerfReport>));
    }
}

/// Персонаж игрока этого подключения. Висит на сущности подключения
/// (`ClientOf`), чтобы по просьбе клиента сразу найти его персонажа, а не
/// перебирать всех игроков.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlayerEntity(pub Entity);

/// Файл мира (рельеф и план), который сервер отдаёт игрокам.
#[derive(Resource, Clone)]
pub struct TerrainFile(pub Arc<Vec<u8>>);

/// Кладёт рельеф и план мира в сервер. Вызывать до запуска.
pub fn insert_terrain(world: &mut World, terrain: Terrain, plan: Plan) {
    world.insert_resource(TerrainFile(Arc::new(pack_world(&terrain, &plan))));
    world.insert_resource(terrain);
    world.insert_resource(plan);
}

/// Игроку ещё отправляется рельеф: следующий кусок.
#[derive(Component)]
struct TerrainUpload {
    next: usize,
}

/// Шлёт рельеф кусками, по несколько за тик, чтобы не забить канал.
fn upload_terrain(
    file: Option<Res<TerrainFile>>,
    mut uploads: Query<(Entity, &mut TerrainUpload, &mut MessageSender<TerrainPiece>)>,
    mut commands: Commands,
) {
    let Some(file) = file else { return };
    let pieces: Vec<&[u8]> = file.0.chunks(PIECE_SIZE).collect();
    let total = pieces.len() as u32;
    for (entity, mut upload, mut sender) in &mut uploads {
        let end = (upload.next + PIECES_PER_FRAME).min(pieces.len());
        for index in upload.next..end {
            sender.send::<TerrainChannel>(TerrainPiece {
                index: index as u32,
                total,
                bytes: pieces[index].to_vec(),
            });
        }
        upload.next = end;
        if end == pieces.len() {
            commands.entity(entity).remove::<TerrainUpload>();
        }
    }
}

/// Раз в секунду шлёт игрокам свои замеры (у них на экране по F3).
/// Своему игроку в одиночной игре не нужно: он видит те же цифры напрямую.
fn send_perf(
    report: Res<PerfReport>,
    mut senders: Query<&mut MessageSender<PerfReport>, (With<ClientOf>, Without<HostClient>)>,
) {
    for mut sender in &mut senders {
        sender.send::<PerfChannel>(report.clone());
    }
}

/// Как часто сервер пишет замеры в лог, секунд.
const LOG_EVERY: u32 = 5;

/// Пишет замеры в лог раз в [`LOG_EVERY`] секунд (выделенный сервер; в
/// одиночной игре те же цифры на экране по F3). Самый долгий тик берётся
/// за все эти секунды, а не за последнюю.
pub fn log_perf(report: Res<PerfReport>, mut count: Local<u32>, mut worst: Local<f32>) {
    *worst = worst.max(report.work.max_ms);
    *count += 1;
    if *count < LOG_EVERY {
        return;
    }
    *count = 0;
    let budget = shared::TICK_DURATION.as_secs_f32() * 1000.0;
    let parts: Vec<String> = Part::ALL
        .iter()
        .map(|&part| format!("{} {:.2}", part.label(), report.part(part).avg_ms))
        .collect();
    let memory = report.memory_mb.map_or("?".into(), |m| format!("{m:.0} МБ"));
    let cpu = report.cpu_percent.map_or("?".into(), |c| format!("{c:.0}%"));
    info!(
        "Замеры: тик {:.2} мс (макс {:.2}) из {budget:.1}, нагрузка {:.0}%, тиков {:.1}/с | мс: {} | игроков {}, зомби {}, сущностей {} | сеть: отправлено {:.1} КБ/с, принято {:.1} КБ/с | память {memory}, процессор {cpu}",
        report.work.avg_ms,
        *worst,
        report.work.avg_ms / budget * 100.0,
        report.ticks_per_sec,
        parts.join(", "),
        report.players,
        report.zombies,
        report.entities,
        report.sent_bytes_per_sec / 1024.0,
        report.received_bytes_per_sec / 1024.0,
    );
    *worst = 0.0;
}

/// Сервер для игры по сети: слушает UDP-порт на всех адресах компьютера.
pub fn spawn_network_server(world: &mut World, port: u16) -> Entity {
    spawn_udp_server(world, SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), port))
}

/// Сервер внутри игры для одиночной игры. Слушает только этот компьютер
/// (127.0.0.1, свободный порт), из сети к нему не подключиться.
/// Свой игрок подключается к нему напрямую, без пакетов.
pub fn spawn_local_server(world: &mut World) -> Entity {
    spawn_udp_server(world, SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0))
}

fn spawn_udp_server(world: &mut World, addr: SocketAddr) -> Entity {
    world
        .spawn((
            Name::new("Server"),
            NetcodeServer::new(NetcodeConfig {
                protocol_id: PROTOCOL_ID,
                private_key: PRIVATE_KEY,
                ..default()
            }),
            LocalAddr(addr),
            ServerUdpIo,
        ))
        .id()
}

/// Запуск сервера. Вызывать в `Startup`.
pub fn start_server(mut commands: Commands, server: Single<Entity, With<Server>>) {
    commands.trigger(Start {
        entity: server.into_inner(),
    });
}

/// Новый клиент стучится: готовим отправку ему состояния мира.
///
/// Сетевому клиенту ставим потолок трафика [`shared::LINK_BYTES_PER_SEC`]:
/// если всё не влезает, lightyear шлёт сначала важное (по приоритету
/// каналов), а устаревшие пакеты зомби выбрасывает (см.
/// `shared::zombie_net::register`), вместо того чтобы копить очередь.
/// Свой клиент в одиночной игре (в том же процессе) без потолка.
fn on_new_link(trigger: On<Add<LinkOf>>, local: Query<(), With<Client>>, mut commands: Commands) {
    let mut link = commands.entity(trigger.entity);
    link.insert((ReplicationSender, Name::new("Client")));
    if !local.contains(trigger.entity) {
        // Заменяем целиком (убрать и поставить заново): так lightyear
        // заново заводит каналы и размер кусков под это соединение.
        link.remove::<Transport>().insert(Transport::new(shared::link_budget()));
    }
}

/// Клиент подключился: отправляем ему рельеф и создаём персонажа.
/// Свой персонаж у клиента предсказывается, чужие интерполируются.
/// Когда клиент отключается, его персонаж удаляется.
fn on_connected(
    trigger: On<Add<Connected>>,
    clients: Query<(&RemoteId, Has<HostClient>), With<ClientOf>>,
    players: Query<(), With<Player>>,
    terrain: Option<Res<Terrain>>,
    plan: Option<Res<Plan>>,
    saves: Option<Res<saves::SaveDir>>,
    mut commands: Commands,
) {
    let Ok((client_id, is_host)) = clients.get(trigger.entity) else {
        return;
    };
    let client_id = client_id.0;
    // Одиночная игра: клиент живёт в одном процессе с сервером, рельеф у него
    // уже есть. Остальным отправляем.
    if !is_host {
        commands.entity(trigger.entity).insert(TerrainUpload { next: 0 });
    }
    commands.entity(trigger.entity).insert(zombie_net::ZombieSync::default());
    let save_key = saves::SaveKey::of(client_id, is_host);
    let saved = saves::starting_player(saves.as_deref(), &save_key);
    let inv = saved.inventory;
    // Здоровье, сытость, вода и травмы: как ушёл. Нет в файле: всё полное.
    let vitals = saved.vitals.unwrap_or_default();
    let (position, facing) = match saved.place {
        // Был здесь раньше: туда же, где ушёл (не ниже земли и не за краем).
        Some(place) => {
            let mut p = place.position;
            if let Some(t) = terrain.as_ref() {
                let xz = t.clamp_to_map(p.xz());
                p = Vec3::new(xz.x, p.y.max(t.height(xz.x, xz.y)), xz.y);
            }
            (p, Facing(place.facing.normalize_or(Facing::default().0)))
        }
        None => {
            // Ставим рядом друг с другом, а не в одну точку.
            let index = players.iter().count() as f32;
            let spawn = plan.as_ref().map_or((0.0, 0.0), |p| p.spawn);
            let (x, z) = (spawn.0 + index * 1.5, spawn.1);
            // Ставим на землю.
            let y = terrain.as_ref().map_or(0.0, |t| t.height(x, z));
            (Vec3::new(x, y, z), Facing::default())
        }
    };
    // Интерполировать персонажа у всех, кроме его хозяина и кроме хозяина
    // своей игры: тот живёт в одном процессе с сервером, и lightyear пометил
    // бы персонажа `Interpolated` прямо на сервере. Тогда сервер перестал бы
    // его считать (друг по Steam стоял на месте, хотя машина ездила).
    let mut skip = vec![client_id];
    skip.extend(clients.iter().filter(|(_, host)| *host).map(|(id, _)| id.0));
    let interpolate = NetworkTarget::AllExcept(skip.into_iter().collect());
    let entity = commands
        .spawn((
            Name::new("Player"),
            Player,
            SimPosition(position),
            facing,
            HandledUse::default(),
            (Stamina::default(), vitals.needs(), vitals.health(), vitals.injuries),
            Outfit::of(&inv),
            inv,
            save_key,
            Replicate::to_clients(NetworkTarget::All),
            PredictionTarget::to_clients(NetworkTarget::Single(client_id)),
            InterpolationTarget::to_clients(interpolate),
            ControlledBy {
                owner: trigger.entity,
                lifetime: default(),
            },
        ))
        .id();
    commands.entity(trigger.entity).insert(PlayerEntity(entity));
    info!("Игрок {client_id:?} подключился, персонаж {entity:?}");
}

/// Номер следующего зомби (общий для всех, кто ставит зомби).
#[derive(Resource, Default)]
pub struct NextZombieId(pub u32);

/// Поставить `count` зомби в круг радиуса `radius` вокруг `center`, не
/// вплотную к центру. `variant`: модель, `None` = случайные.
#[allow(clippy::too_many_arguments)]
pub fn place_zombies(
    commands: &mut Commands,
    rng: &mut zombie::Rng,
    next_id: &mut NextZombieId,
    terrain: Option<&Terrain>,
    center: Vec2,
    radius: f32,
    count: usize,
    variant: Option<u8>,
) {
    for _ in 0..count {
        let mut p = zombie::random_in_circle(rng, center, radius);
        // Не вплотную к игроку.
        if p.distance(center) < 3.0 {
            p = center + (p - center).normalize_or(Vec2::X) * 3.0;
        }
        if let Some(t) = terrain {
            p = t.clamp_to_map(p);
        }
        let y = terrain.map_or(0.0, |t| t.height(p.x, p.y));
        let position = Vec3::new(p.x, y, p.y);
        let yaw = rng.unit() * core::f32::consts::TAU;
        next_id.0 = next_id.0.wrapping_add(1);
        commands.spawn((
            Name::new("Zombie"),
            ZombieBody {
                id: next_id.0,
                variant: variant.unwrap_or((rng.next_u64() % 256) as u8),
            },
            SimPosition(position),
            Facing(zombie::facing_of(yaw)),
            zombie_brain::ZombieMind::default(),
        ));
    }
}

/// Где стоит первая машина: перед местом появления игроков, боком к ним.
const CAR_SPOT: Vec2 = world_cars::FIRST_CAR_SPOT;

/// Первая машина. Ставится, когда подключился первый игрок (в одиночной игре
/// свой игрок подключён к серверу напрямую и получает её как есть, без сети).
fn spawn_car(
    vehicles: Query<(), (With<Vehicle>, Without<world_cars::WorldCar>)>,
    saved: Option<Res<saves::Vehicles>>,
    clients: Query<(&RemoteId, Has<HostClient>), (With<ClientOf>, With<Connected>)>,
    terrain: Option<Res<Terrain>>,
    plan: Option<Res<Plan>>,
    mut commands: Commands,
) {
    if !vehicles.is_empty() || clients.is_empty() {
        return;
    }
    let Some(terrain) = terrain else { return };
    // Своему игроку в одиночной игре интерполяция не нужна: он видит машину
    // сервера напрямую.
    let interpolate = match clients.iter().find(|(_, host)| *host) {
        Some((host, _)) => NetworkTarget::AllExceptSingle(host.0),
        None => NetworkTarget::All,
    };
    // Мир уже сохранялся: машины там, где их оставили.
    if let Some(saved) = saved.filter(|s| !s.0.is_empty()) {
        for car in &saved.0 {
            let entity = place_vehicle_at(&mut commands, interpolate.clone(), car.kind, car.position, car.rotation);
            if let Some(wear) = car.wear {
                commands.entity(entity).insert(wear);
            }
        }
        return;
    }
    let spawn = plan.as_ref().map_or(Vec2::ZERO, |p| Vec2::new(p.spawn.0, p.spawn.1));
    // Перёд машины смотрит в +X.
    place_vehicle(
        &mut commands,
        &terrain,
        interpolate,
        VehicleKind::CarMedium,
        spawn + CAR_SPOT,
        -core::f32::consts::FRAC_PI_2,
    );
}

/// Поставить машину вида `kind` в точку (X, Z) на земле, повернув на `yaw` вокруг
/// вертикали (при `yaw` = 0 перёд машины смотрит в −Z). `interpolate`: кому машину интерполировать (всем, кроме хозяина
/// одиночной игры, который видит машину сервера напрямую).
pub fn place_vehicle(
    commands: &mut Commands,
    terrain: &Terrain,
    interpolate: NetworkTarget,
    kind: VehicleKind,
    spot: Vec2,
    yaw: f32,
) -> Entity {
    let spot = terrain.clamp_to_map(spot);
    // Чуть выше, чем стоит на колёсах: падает на подвеску.
    let lift = kind.spec().ride_height() + 0.2;
    let position = Vec3::new(spot.x, terrain.height(spot.x, spot.y) + lift, spot.y);
    place_vehicle_at(commands, interpolate, kind, position, Quat::from_rotation_y(yaw))
}

/// Поставить машину вида `kind` ровно сюда (центр кузова) и так повёрнутой.
/// Например, там, где её оставили в прошлый раз.
pub fn place_vehicle_at(
    commands: &mut Commands,
    interpolate: NetworkTarget,
    kind: VehicleKind,
    position: Vec3,
    rotation: Quat,
) -> Entity {
    let entity = commands
        .spawn((
            Name::new("Vehicle"),
            Vehicle::new(kind),
            VehicleState::parked(position, rotation),
            Replicate::to_clients(NetworkTarget::All),
            InterpolationTarget::to_clients(interpolate),
        ))
        .id();
    info!("Машина {entity:?} ({}) стоит в {position}", kind.spec().name);
    entity
}
