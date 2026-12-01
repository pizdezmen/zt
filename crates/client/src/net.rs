//! Запуск и остановка игры.
//!
//! «Всегда сервер»:
//! - одиночная игра: сервер живёт в этом же процессе, игрок подключается к нему
//!   напрямую, без сети («host-client» в lightyear);
//! - сетевая игра: подключаемся к выделенному серверу по UDP через netcode;
//! - игра через Steam: если Steam открыт, одиночная игра принимает и друзей
//!   через сеть Steam, а друг подключается по Steam ID (см. [`crate::steam`]).
//!
//! Плагины сервера и клиента lightyear стоят в игре всегда, а сами сервер и
//! клиент (сущности) создаются, когда игрок выбрал в меню мир или адрес, и
//! удаляются, когда он выходит в главное меню.

use core::net::{IpAddr, Ipv4Addr, SocketAddr};
use core::time::Duration;

use bevy::prelude::*;
use lightyear::netcode::NetcodeClient;
use lightyear::netcode::client_plugin::NetcodeConfig;
use lightyear::prelude::client::*;
use lightyear::prelude::server::{
    ClientOf, ListenTarget, Server, ServerPlugins, Start, SteamEndpoint, Stop,
};
use lightyear::prelude::*;
use ::server::world::WorldArgs;
use ::server::{GameServerPlugin, TerrainFile, insert_terrain, spawn_local_server, world};
use shared::terrain::{Terrain, TerrainDownload};
use shared::vehicle::Vehicle;
use shared::{DEFAULT_PORT, PRIVATE_KEY, PROTOCOL_ID, Player, TICK_DURATION};

use crate::player::LocalPlayer;
use crate::settings::Settings;
use crate::steam::{self, STEAM_PORT, Steam};

/// Сколько ждать подключения к серверу.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Через Steam соединение идёт через его серверы и может собираться дольше.
const STEAM_TIMEOUT: Duration = Duration::from_secs(20);

/// Игра идёт или открыто главное меню.
#[derive(States, Default, Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum GameState {
    #[default]
    Menu,
    InGame,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Mode {
    /// Сервер внутри игры с этим миром.
    Local(world::WorldArgs),
    /// Подключение к серверу по адресу.
    Connect(SocketAddr),
    /// Подключение к игре друга через Steam, по его Steam ID.
    Steam(u64),
}

impl Mode {
    /// Флаги запуска: `--connect IP[:порт]`, `--connect-steam SteamID`,
    /// `--world имя`, `--new-world имя ...`. Без них игра открывает главное меню.
    pub fn from_args() -> Result<Option<Self>, String> {
        let args: Vec<String> = std::env::args().skip(1).collect();
        if let Some(i) = args.iter().position(|a| a == steam::CONNECT_FLAG) {
            return args
                .get(i + 1)
                .and_then(|id| steam::parse_steam_id(id))
                .map(|id| Some(Mode::Steam(id)))
                .ok_or(format!("После {} нужен Steam ID друга", steam::CONNECT_FLAG));
        }
        if let Some(i) = args.iter().position(|a| a == "--connect") {
            let addr = args.get(i + 1).ok_or(
                "После --connect нужен адрес сервера, например 192.168.1.10:5000".to_string(),
            )?;
            return parse_addr(addr).map(|a| Some(Mode::Connect(a)));
        }
        if args.iter().any(|a| a == "--world" || a == "--new-world") {
            return Ok(Some(Mode::Local(world::WorldArgs::parse(args))));
        }
        Ok(None)
    }
}

/// `IP` или `IP:порт`. Без порта берётся 5000.
pub fn parse_addr(text: &str) -> Result<SocketAddr, String> {
    let text = text.trim();
    if let Ok(addr) = text.parse() {
        return Ok(addr);
    }
    if let Ok(ip) = text.parse::<IpAddr>() {
        return Ok(SocketAddr::new(ip, DEFAULT_PORT));
    }
    // Имя компьютера, например localhost:5000.
    use std::net::ToSocketAddrs;
    let with_port = if text.contains(':') {
        text.to_string()
    } else {
        format!("{text}:{DEFAULT_PORT}")
    };
    if !text.is_empty()
        && let Some(addr) = with_port.to_socket_addrs().ok().and_then(|mut a| a.next())
    {
        return Ok(addr);
    }
    Err(format!("Не понял адрес сервера «{text}». Пример: 192.168.1.10:5000"))
}

/// Идущая игра: какие сущности сервера и клиента мы создали.
#[derive(Resource)]
pub struct Session {
    pub mode: Mode,
    server: Option<Entity>,
    client: Entity,
    started: std::time::Instant,
    pub connected: bool,
    /// Своя игра открыта для друзей через Steam.
    pub steam_host: bool,
}

/// Открыть свою игру через Steam не вышло: до перезапуска игры одиночная
/// игра идёт без Steam, как раньше.
#[derive(Resource)]
struct SteamHostFailed;

/// Чем закончилась последняя попытка начать игру или почему игра прервалась.
/// Меню показывает это игроку.
#[derive(Resource, Default)]
pub struct SessionError(pub Option<String>);

pub struct NetPlugin;

impl Plugin for NetPlugin {
    fn build(&self, app: &mut App) {
        // Сеть: плагины lightyear должны стоять раньше SharedPlugin.
        app.add_plugins((
            ServerPlugins {
                tick_duration: TICK_DURATION,
            },
            ClientPlugins {
                tick_duration: TICK_DURATION,
            },
            GameServerPlugin,
        ))
        .init_state::<GameState>()
        .init_resource::<SessionError>()
        .add_message::<steam::InviteAccepted>()
        .add_message::<SessionEnded>()
        .add_systems(Update, (join_invited, watch_connection.run_if(in_state(GameState::InGame))));
    }
}

/// Игра остановлена (вышли в меню или переключились на другую): механики
/// забывают своё про прошлый мир.
#[derive(Message, Clone, Copy, Debug)]
pub struct SessionEnded;

/// Принял приглашение друга в Steam: подключаюсь к нему.
fn join_invited(mut accepted: MessageReader<steam::InviteAccepted>, mut commands: Commands) {
    if let Some(invite) = accepted.read().last() {
        commands.queue(StartGame(Mode::Steam(invite.host)));
    }
}

/// Начать игру (выполняется командой, чтобы её можно было вызвать из меню).
pub struct StartGame(pub Mode);

impl Command for StartGame {
    type Out = ();

    fn apply(self, world: &mut World) {
        if world.contains_resource::<Session>() {
            leave(world);
        }
        world.resource_mut::<SessionError>().0 = None;
        let result = match &self.0 {
            Mode::Local(args) => start_local(world, args),
            Mode::Connect(addr) => {
                start_connect(world, *addr);
                Ok(())
            }
            Mode::Steam(host) => start_steam(world, *host),
        };
        match result {
            Ok(()) => world
                .resource_mut::<NextState<GameState>>()
                .set(GameState::InGame),
            Err(e) => {
                error!("{e}");
                world.resource_mut::<SessionError>().0 = Some(e);
            }
        }
    }
}

/// Выйти из игры в главное меню.
pub struct LeaveGame;

impl Command for LeaveGame {
    type Out = ();

    fn apply(self, world: &mut World) {
        leave(world);
    }
}

fn start_local(world: &mut World, args: &world::WorldArgs) -> Result<(), String> {
    let (terrain, plan) = world::try_load_or_create(args)?;
    insert_terrain(world, terrain, plan);
    ::server::saves::insert_saves(world, &args.name);
    // Steam открыт: друзья тоже могут подключиться (через сеть Steam).
    // Иначе сервер слушает только этот компьютер.
    let steam_host = world.get_resource::<Steam>().map(|s| s.my_id);
    let steam_host = steam_host.filter(|_| !world.contains_resource::<SteamHostFailed>());
    let server = match steam_host {
        Some(_) => world
            .spawn((
                Name::new("Server"),
                Server::default(),
                SteamEndpoint {
                    target: ListenTarget::Peer {
                        virtual_port: STEAM_PORT,
                    },
                    config: steam_session(),
                },
            ))
            .id(),
        None => spawn_local_server(world),
    };
    let client = world
        .spawn((Client, Name::new("LocalClient"), LinkOf { endpoint: server }))
        .id();
    // Сначала запускаем сервер, потом подключаемся к нему.
    world.trigger(Start { entity: server });
    // Сервер должен успеть стать запущенным до запроса на подключение.
    world.flush();
    world.trigger(Connect { entity: client });
    world.flush();
    world.insert_resource(Session {
        mode: Mode::Local(args.clone()),
        server: Some(server),
        client,
        started: std::time::Instant::now(),
        connected: false,
        steam_host: steam_host.is_some(),
    });
    if let Some(sockets) = world.get_resource::<SteamworksSockets>() {
        steam::set_hosting(sockets, steam_host);
    }
    let mut settings = world.resource_mut::<Settings>();
    if settings.last_world.as_deref() != Some(args.name.as_str()) {
        settings.last_world = Some(args.name.clone());
    }
    info!("Одиночная игра, мир «{}»", args.name);
    Ok(())
}

fn start_connect(world: &mut World, server_addr: SocketAddr) {
    world.insert_resource(PredictionManager::default());
    let auth = Authentication::Manual {
        server_addr,
        client_id: random_client_id(),
        private_key: PRIVATE_KEY,
        protocol_id: PROTOCOL_ID,
    };
    let netcode = NetcodeClient::new(
        auth,
        NetcodeConfig {
            // Сервер быстрее замечает, что клиент пропал.
            client_timeout_secs: 3,
            token_expire_secs: -1,
            ..default()
        },
    )
    .expect("netcode-клиент");
    let client = world
        .spawn((
            Name::new("Client"),
            Client,
            ReplicationReceiver,
            Link::default(),
            LocalAddr(SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0)),
            PeerAddr(server_addr),
            netcode,
            UdpIo::default(),
        ))
        .id();
    world.trigger(Connect { entity: client });
    world.flush();
    world.insert_resource(Session {
        mode: Mode::Connect(server_addr),
        server: None,
        client,
        started: std::time::Instant::now(),
        connected: false,
        steam_host: false,
    });
    info!("Подключаюсь к {server_addr}");
}

/// Подключение к игре друга через сеть Steam.
fn start_steam(world: &mut World, host: u64) -> Result<(), String> {
    if !world.contains_resource::<Steam>() {
        return Err("Steam не открыт. Открой Steam и перезапусти игру.".into());
    }
    if world.resource::<Steam>().my_id == host {
        return Err("Это твой собственный Steam ID.".into());
    }
    world.insert_resource(PredictionManager::default());
    let client = world
        .spawn((
            Name::new("Client"),
            Client,
            ReplicationReceiver,
            SteamClientIo {
                target: ConnectTarget::Peer {
                    steam_id: SteamId::from_raw(host),
                    virtual_port: STEAM_PORT,
                },
                config: steam_session(),
            },
        ))
        .id();
    world.trigger(Connect { entity: client });
    world.flush();
    world.insert_resource(Session {
        mode: Mode::Steam(host),
        server: None,
        client,
        started: std::time::Instant::now(),
        connected: false,
        steam_host: false,
    });
    info!("Подключаюсь через Steam к {host}");
    Ok(())
}

/// Останавливает сервер и клиент, убирает всё, что относится к миру.
fn leave(world: &mut World) {
    // Своя игра: сохранить мир, пока персонажи и машины на месте.
    ::server::saves::save_all(world);
    ::server::population::forget(world);
    if let Some(session) = world.remove_resource::<Session>() {
        if world.get_entity(session.client).is_ok() {
            world.trigger(Disconnect {
                entity: session.client,
            });
        }
        if let Some(server) = session.server
            && world.get_entity(server).is_ok()
        {
            world.trigger(Stop { entity: server });
        }
        world.flush();
        // Персонажи, машины и подключённые к нашему серверу клиенты.
        let mut doomed: Vec<Entity> = world
            .query_filtered::<Entity, Or<(With<Player>, With<Vehicle>, With<ClientOf>)>>()
            .iter(world)
            .collect();
        doomed.push(session.client);
        doomed.extend(session.server);
        for entity in doomed {
            if let Ok(e) = world.get_entity_mut(entity) {
                e.despawn();
            }
        }
        if session.steam_host
            && let Some(sockets) = world.get_resource::<SteamworksSockets>()
        {
            steam::set_hosting(sockets, None);
        }
        info!("Игра остановлена");
    }
    world.remove_resource::<Terrain>();
    world.remove_resource::<shared::terrain::Plan>();
    world.remove_resource::<TerrainFile>();
    world.remove_resource::<PredictionManager>();
    world.insert_resource(TerrainDownload::default());
    world.write_message(SessionEnded);
    world
        .resource_mut::<NextState<GameState>>()
        .set(GameState::Menu);
}

/// Сетевая игра: подключились, не подключились или связь пропала.
fn watch_connection(
    mut session: ResMut<Session>,
    clients: Query<(Has<Connected>, Has<Disconnected>), With<Client>>,
    local_player: Query<(), With<LocalPlayer>>,
    mut error: ResMut<SessionError>,
    mut commands: Commands,
) {
    let Ok((connected, disconnected)) = clients.get(session.client) else {
        return;
    };
    // Подключились, когда сервер выдал нам персонажа.
    if connected && !local_player.is_empty() && !session.connected {
        session.connected = true;
    }
    let (timeout, target) = match &session.mode {
        Mode::Connect(addr) => (CONNECT_TIMEOUT, addr.to_string()),
        Mode::Steam(_) => (STEAM_TIMEOUT, "другу через Steam".to_string()),
        Mode::Local(args) => {
            // Своя игра через Steam не открылась: играем без Steam.
            if session.steam_host
                && !session.connected
                && session.started.elapsed() > STEAM_TIMEOUT
            {
                warn!("Не удалось открыть игру через Steam, играю без друзей");
                commands.insert_resource(SteamHostFailed);
                commands.queue(StartGame(Mode::Local(WorldArgs {
                    create: false,
                    ..args.clone()
                })));
            }
            return;
        }
    };
    let failed = if session.connected {
        disconnected.then(|| "Связь с сервером потеряна.".to_string())
    } else if disconnected || session.started.elapsed() > timeout {
        Some(format!("Не удалось подключиться к {target}."))
    } else {
        None
    };
    if let Some(text) = failed {
        warn!("{text}");
        error.0 = Some(text);
        commands.queue(LeaveGame);
    }
}

/// Номер клиента на сервере. Пока без аккаунтов: случайный, чтобы два игрока
/// не совпали.
fn random_client_id() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos(),
    );
    hasher.write_u32(std::process::id());
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_addresses() {
        assert_eq!(
            parse_addr("192.168.1.10").unwrap(),
            "192.168.1.10:5000".parse().unwrap()
        );
        assert_eq!(
            parse_addr(" 10.0.0.2:6000 ").unwrap(),
            "10.0.0.2:6000".parse().unwrap()
        );
        assert!(parse_addr("").is_err());
        assert!(parse_addr("не адрес").is_err());
    }
}

/// Игра из меню без окна: одиночная игра запускается, останавливается и
/// запускается снова; потом та же игра подключается к выделенному серверу.
#[cfg(test)]
mod session_tests {
    use super::*;
    use bevy::state::app::StatesPlugin;
    use lightyear::prelude::server::ServerPlugins;
    use shared::SharedPlugin;

    fn game_app() -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, StatesPlugin))
            .insert_resource(Settings::default())
            .add_plugins(NetPlugin)
            .add_plugins(SharedPlugin);
        app.finish();
        app.cleanup();
        app
    }

    fn run(apps: &mut [&mut App], duration: Duration) {
        let start = std::time::Instant::now();
        while start.elapsed() < duration {
            for app in apps.iter_mut() {
                app.update();
            }
            std::thread::sleep(Duration::from_millis(4));
        }
    }

    fn players(app: &mut App) -> usize {
        app.world_mut()
            .query_filtered::<(), With<Player>>()
            .iter(app.world())
            .count()
    }

    fn state(app: &App) -> GameState {
        *app.world().resource::<State<GameState>>().get()
    }

    #[test]
    fn start_leave_start_and_connect() {
        let dir = std::env::temp_dir().join(format!("zt-session-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_current_dir(&dir).unwrap();

        let mut app = game_app();
        let new_world = world::WorldArgs {
            name: "тест".into(),
            create: true,
            size: Some(512),
            seed: Some(7),
        };
        app.world_mut()
            .commands()
            .queue(StartGame(Mode::Local(new_world.clone())));
        run(&mut [&mut app], Duration::from_millis(500));
        assert_eq!(state(&app), GameState::InGame);
        assert_eq!(players(&mut app), 1);
        assert!(app.world().contains_resource::<Terrain>());
        assert_eq!(
            app.world().resource::<Settings>().last_world.as_deref(),
            Some("тест")
        );

        // Тот же мир второй раз не создать.
        app.world_mut()
            .commands()
            .queue(StartGame(Mode::Local(new_world)));
        run(&mut [&mut app], Duration::from_millis(100));
        assert!(app.world().resource::<SessionError>().0.is_some());

        app.world_mut().commands().queue(LeaveGame);
        run(&mut [&mut app], Duration::from_millis(200));
        assert_eq!(state(&app), GameState::Menu);
        assert_eq!(players(&mut app), 0);
        assert!(!app.world().contains_resource::<Terrain>());

        // Снова в тот же мир.
        let load = world::WorldArgs {
            name: "тест".into(),
            create: false,
            size: None,
            seed: None,
        };
        app.world_mut()
            .commands()
            .queue(StartGame(Mode::Local(load)));
        run(&mut [&mut app], Duration::from_millis(500));
        assert_eq!(state(&app), GameState::InGame);
        assert_eq!(players(&mut app), 1);
        app.world_mut().commands().queue(LeaveGame);
        run(&mut [&mut app], Duration::from_millis(200));
        assert_eq!(players(&mut app), 0);

        // Выделенный сервер и подключение к нему из той же игры.
        const PORT: u16 = 5931;
        let mut server = App::new();
        server
            .add_plugins((MinimalPlugins, StatesPlugin))
            .add_plugins(ServerPlugins {
                tick_duration: TICK_DURATION,
            })
            .add_plugins((SharedPlugin, GameServerPlugin))
            .add_systems(Startup, ::server::start_server);
        insert_terrain(
            server.world_mut(),
            Terrain::new(shared::terrain::generate(
                &shared::terrain::TerrainSettings::new(3, 1024),
            )),
            Default::default(),
        );
        ::server::spawn_network_server(server.world_mut(), PORT);
        server.finish();
        server.cleanup();

        let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), PORT);
        app.world_mut()
            .commands()
            .queue(StartGame(Mode::Connect(addr)));
        run(&mut [&mut server, &mut app], Duration::from_secs(2));
        assert_eq!(state(&app), GameState::InGame);
        assert!(app.world().contains_resource::<Terrain>(), "рельеф не дошёл");
        assert_eq!(players(&mut server), 1);
        assert_eq!(players(&mut app), 1);

        app.world_mut().commands().queue(LeaveGame);
        run(&mut [&mut server, &mut app], Duration::from_secs(4));
        assert_eq!(players(&mut app), 0);
        assert_eq!(players(&mut server), 0, "сервер не убрал ушедшего игрока");

        // Сервер не отвечает: через время ошибка и возврат в меню.
        let dead = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), PORT + 1);
        app.world_mut()
            .commands()
            .queue(StartGame(Mode::Connect(dead)));
        run(&mut [&mut app], CONNECT_TIMEOUT + Duration::from_secs(1));
        assert_eq!(state(&app), GameState::Menu);
        assert!(app.world().resource::<SessionError>().0.is_some());

        std::fs::remove_dir_all(dir).ok();
    }
}

/// Настройки Steam-соединения. По умолчанию Steam шлёт не больше 256 КБ/с на
/// соединение, а сервер может слать игроку до [`shared::LINK_BYTES_PER_SEC`]
/// (толпа зомби рядом): поднимаем с запасом на заголовки пакетов.
fn steam_session() -> SessionConfig {
    let rate = shared::LINK_BYTES_PER_SEC as usize * 3 / 2;
    SessionConfig {
        send_rate_min: rate,
        send_rate_max: rate,
        send_buffer_size: rate,
        ..default()
    }
}
