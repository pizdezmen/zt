//! Сервер игры. Один и тот же код работает:
//! - внутри игры, когда играешь один (сервер локально, см. `client`);
//! - отдельной программой `dedicated` для сетевой игры.
//!
//! Сервер создаёт персонажа каждому подключившемуся, считает движение по вводу
//! от клиентов и рассылает результат всем.

use core::net::{IpAddr, Ipv4Addr, SocketAddr};

use bevy::prelude::*;
use lightyear::connection::client::Connected;
use lightyear::netcode::NetcodeServer;
use lightyear::prelude::server::*;
use lightyear::prelude::*;
use shared::{PRIVATE_KEY, PROTOCOL_ID, Player, SimPosition};

/// Как часто сервер рассылает состояние мира клиентам.
const SEND_INTERVAL: core::time::Duration = core::time::Duration::from_millis(50);

pub struct GameServerPlugin;

impl Plugin for GameServerPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(ReplicationMetadata::new(SEND_INTERVAL))
            .add_observer(on_new_link)
            .add_observer(on_connected);
    }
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
fn on_new_link(trigger: On<Add<LinkOf>>, mut commands: Commands) {
    commands
        .entity(trigger.entity)
        .insert((ReplicationSender, Name::new("Client")));
}

/// Клиент подключился: создаём ему персонажа.
/// Свой персонаж у клиента предсказывается, чужие интерполируются.
/// Когда клиент отключается, его персонаж удаляется.
fn on_connected(
    trigger: On<Add<Connected>>,
    clients: Query<&RemoteId, With<ClientOf>>,
    players: Query<(), With<Player>>,
    mut commands: Commands,
) {
    let Ok(client_id) = clients.get(trigger.entity) else {
        return;
    };
    let client_id = client_id.0;
    // Ставим рядом друг с другом, а не в одну точку.
    let index = players.iter().count() as f32;
    let position = Vec2::new(index * 1.5, 0.0);
    let entity = commands
        .spawn((
            Name::new("Player"),
            Player,
            SimPosition(position),
            Replicate::to_clients(NetworkTarget::All),
            PredictionTarget::to_clients(NetworkTarget::Single(client_id)),
            InterpolationTarget::to_clients(NetworkTarget::AllExceptSingle(client_id)),
            ControlledBy {
                owner: trigger.entity,
                lifetime: default(),
            },
        ))
        .id();
    info!("Игрок {client_id:?} подключился, персонаж {entity:?}");
}
