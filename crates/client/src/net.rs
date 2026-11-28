//! Подключение к серверу.
//!
//! Одиночная игра: сервер живёт в этом же процессе, игрок подключается к нему
//! напрямую, без сети («host-client» в lightyear).
//! Сетевая игра: подключаемся к выделенному серверу по UDP через netcode.

use core::net::{IpAddr, Ipv4Addr, SocketAddr};

use bevy::prelude::*;
use lightyear::netcode::NetcodeClient;
use lightyear::netcode::client_plugin::NetcodeConfig;
use lightyear::prelude::client::*;
use lightyear::prelude::server::ServerPlugins;
use lightyear::prelude::*;
use ::server::{GameServerPlugin, insert_terrain, spawn_local_server, start_server, world};
use shared::{DEFAULT_PORT, PRIVATE_KEY, PROTOCOL_ID, TICK_DURATION};

pub enum Mode {
    /// Сервер внутри игры.
    Local,
    /// Подключение к серверу по адресу.
    Connect(SocketAddr),
}

impl Mode {
    /// `--connect IP[:порт]`, без него одиночная игра.
    pub fn from_args() -> Self {
        let mut args = std::env::args().skip(1);
        while let Some(arg) = args.next() {
            if arg == "--connect" {
                let Some(addr) = args.next() else {
                    panic!("После --connect нужен адрес сервера, например 192.168.1.10:5000");
                };
                return Mode::Connect(parse_addr(&addr));
            }
        }
        Mode::Local
    }
}

fn parse_addr(text: &str) -> SocketAddr {
    if let Ok(addr) = text.parse() {
        return addr;
    }
    if let Ok(ip) = text.parse::<IpAddr>() {
        return SocketAddr::new(ip, DEFAULT_PORT);
    }
    panic!("Не понял адрес сервера «{text}». Пример: 192.168.1.10:5000");
}

pub fn add_network(app: &mut App, mode: &Mode) {
    match *mode {
        Mode::Local => {
            app.add_plugins((
                ServerPlugins {
                    tick_duration: TICK_DURATION,
                },
                ClientPlugins {
                    tick_duration: TICK_DURATION,
                },
                GameServerPlugin,
            ));
            let terrain = world::load_or_create(&world::WorldArgs::from_env());
            insert_terrain(app.world_mut(), terrain);
            let server = spawn_local_server(app.world_mut());
            app.world_mut()
                .spawn((Client, Name::new("LocalClient"), LinkOf { endpoint: server }));
            // Сначала запускаем сервер, потом подключаемся к нему.
            app.add_systems(Startup, (start_server, connect).chain());
        }
        Mode::Connect(server_addr) => {
            app.add_plugins(ClientPlugins {
                tick_duration: TICK_DURATION,
            });
            spawn_network_client(app.world_mut(), server_addr);
            info!("Подключаюсь к {server_addr}");
            app.add_systems(Startup, connect);
        }
    }
}

fn spawn_network_client(world: &mut World, server_addr: SocketAddr) {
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
    world.spawn((
        Name::new("Client"),
        Client,
        ReplicationReceiver,
        Link::default(),
        LocalAddr(SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0)),
        PeerAddr(server_addr),
        netcode,
        UdpIo::default(),
    ));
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

fn connect(mut commands: Commands, client: Single<Entity, With<Client>>) {
    commands.trigger(Connect {
        entity: client.into_inner(),
    });
}
