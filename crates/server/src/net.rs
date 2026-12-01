//! Сеть сервера: сам сервер (UDP), новые подключения и как часто слать
//! состояние мира.

use core::net::{IpAddr, Ipv4Addr, SocketAddr};

use bevy::prelude::*;
use lightyear::netcode::NetcodeServer;
use lightyear::prelude::server::*;
use lightyear::prelude::*;
use shared::{PRIVATE_KEY, PROTOCOL_ID};

/// Как часто сервер рассылает состояние мира клиентам.
const SEND_INTERVAL: core::time::Duration = core::time::Duration::from_millis(50);

pub fn plugin(app: &mut App) {
    app.insert_resource(ReplicationMetadata::new(SEND_INTERVAL))
        .add_observer(on_new_link);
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
