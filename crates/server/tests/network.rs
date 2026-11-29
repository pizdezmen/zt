//! Сервер и клиент по настоящему UDP на этом компьютере, без окна.
//! Клиент подключается, получает своего персонажа, жмёт «вперёд» и прыжок,
//! а сервер двигает персонажа и запускает прыжок ровно один раз.
//! Рельеф с сервера доходит до клиента целиком. Замеры сервера доходят до клиента.
//! Зомби доходят до клиента своим каналом.

use core::net::{IpAddr, Ipv4Addr, SocketAddr};
use core::time::Duration;

use bevy::{prelude::*, state::app::StatesPlugin};
use lightyear::netcode::NetcodeClient;
use lightyear::netcode::client_plugin::NetcodeConfig;
use lightyear::prelude::client::*;
use lightyear::prelude::input::client::InputSystems;
use lightyear::prelude::input::native::{ActionState, InputMarker};
use lightyear::prelude::server::ServerPlugins;
use lightyear::prelude::*;
use ::server::{GameServerPlugin, insert_terrain, spawn_network_server, start_server};
use shared::perf::{Part, PerfReport};
use shared::zombie::{SpawnZombies, ZombieBody, ZombieChannel};
use shared::zombie_net::{ZombieState, ZombieUpdate, read_entries};
use shared::terrain::{Terrain, TerrainSettings, generate};
use shared::*;

const PORT: u16 = 5917;
const ZOMBIE_PORT: u16 = 5918;

/// Мир 2 км: файл рельефа больше одного куска.
fn test_terrain() -> Terrain {
    Terrain::new(generate(&TerrainSettings::new(31337, 2048)))
}

fn server_app() -> App {
    server_app_on(PORT)
}

fn server_app_on(port: u16) -> App {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, StatesPlugin))
        .add_plugins(ServerPlugins {
            tick_duration: TICK_DURATION,
        })
        .add_plugins((SharedPlugin, GameServerPlugin))
        .add_systems(Startup, start_server);
    insert_terrain(app.world_mut(), test_terrain());
    spawn_network_server(app.world_mut(), port);
    app.finish();
    app.cleanup();
    app
}

#[derive(Resource, Default)]
struct TestInput(PlayerInput);

/// Последние замеры, присланные сервером.
#[derive(Resource, Default)]
struct ServerPerf(Option<PerfReport>);

fn client_app() -> App {
    client_app_on(PORT)
}

fn client_app_on(port: u16) -> App {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, StatesPlugin))
        .add_plugins(ClientPlugins {
            tick_duration: TICK_DURATION,
        })
        .add_plugins(SharedPlugin)
        .init_resource::<TestInput>()
        .init_resource::<ServerPerf>()
        .add_systems(
            PreUpdate,
            (|mut q: Query<&mut MessageReceiver<PerfReport>>, mut got: ResMut<ServerPerf>| {
                for mut receiver in &mut q {
                    for report in receiver.receive() {
                        got.0 = Some(report);
                    }
                }
            })
            .after(MessageSystems::Receive),
        )
        .add_observer(
            |trigger: On<Add<(Player, Controlled)>>,
             q: Query<(), (With<Player>, With<Controlled>)>,
             mut commands: Commands| {
                if q.contains(trigger.entity) {
                    commands
                        .entity(trigger.entity)
                        .insert(InputMarker::<PlayerInput>::default());
                }
            },
        )
        .add_systems(
            FixedPreUpdate,
            (|input: Res<TestInput>,
              mut q: Query<&mut ActionState<PlayerInput>, With<InputMarker<PlayerInput>>>| {
                for mut state in &mut q {
                    state.0 = input.0.clone();
                }
            })
            .in_set(InputSystems::WriteClientInputs),
        )
        .add_systems(
            Startup,
            |mut commands: Commands, client: Single<Entity, With<Client>>| {
                commands.trigger(Connect {
                    entity: client.into_inner(),
                });
            },
        );

    let server_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
    app.world_mut().insert_resource(PredictionManager::default());
    let netcode = NetcodeClient::new(
        Authentication::Manual {
            server_addr,
            client_id: 42,
            private_key: PRIVATE_KEY,
            protocol_id: PROTOCOL_ID,
        },
        NetcodeConfig {
            client_timeout_secs: 3,
            token_expire_secs: -1,
            ..default()
        },
    )
    .unwrap();
    app.world_mut().spawn((
        Client,
        ReplicationReceiver,
        Link::default(),
        LocalAddr(SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0)),
        PeerAddr(server_addr),
        netcode,
        UdpIo::default(),
    ));
    app.finish();
    app.cleanup();
    app
}

fn run_both(server: &mut App, client: &mut App, duration: Duration) {
    let start = std::time::Instant::now();
    while start.elapsed() < duration {
        server.update();
        client.update();
        std::thread::sleep(Duration::from_millis(4));
    }
}

#[test]
fn client_moves_player_on_server() {
    let mut server = server_app();
    let mut client = client_app();

    run_both(&mut server, &mut client, Duration::from_secs(2));

    // Рельеф дошёл целиком и совпадает с серверным.
    let terrain = client
        .world()
        .get_resource::<Terrain>()
        .expect("рельеф не дошёл до клиента");
    assert_eq!(*terrain.0, *test_terrain().0);

    // У клиента появился свой предсказанный персонаж.
    let predicted = client
        .world_mut()
        .query_filtered::<Entity, (With<Player>, With<Predicted>, With<Controlled>)>()
        .iter(client.world())
        .count();
    assert_eq!(predicted, 1, "у клиента нет своего персонажа");

    // Идём вперёд (-Z).
    let mut input = PlayerInput {
        move_dir: Vec2::new(0.0, -1.0),
        aim: Some(Vec2::new(0.0, -1.0)),
        ..default()
    };
    client.world_mut().resource_mut::<TestInput>().0 = input.clone();
    run_both(&mut server, &mut client, Duration::from_millis(600));
    let pos = *server
        .world_mut()
        .query_filtered::<&SimPosition, With<Player>>()
        .single(server.world())
        .unwrap();
    assert!(pos.0.z < -0.3, "сервер не сдвинул персонажа: {pos:?}");

    // Один раз жмём прыжок. Снимок ввода с этим нажатием повторяется много
    // тиков подряд, но прыжок должен сработать один раз.
    input.presses.press_action(Action::Jump);
    client.world_mut().resource_mut::<TestInput>().0 = input;
    run_both(&mut server, &mut client, Duration::from_millis(600));
    let state = server
        .world_mut()
        .query_filtered::<&MotionState, With<Player>>()
        .single(server.world())
        .unwrap()
        .clone();
    assert_eq!(state.action_seq, 1, "прыжок должен сработать один раз");

    // Предсказание клиента совпадает с сервером (с точностью до задержки).
    run_both(&mut server, &mut client, Duration::from_millis(1500));
    let client_seq = client
        .world_mut()
        .query_filtered::<&MotionState, (With<Player>, With<Predicted>)>()
        .single(client.world())
        .unwrap()
        .action_seq;
    assert_eq!(client_seq, 1);

    // Замеры: сервер считал тики, движение и сеть и прислал их клиенту.
    let report = server.world().resource::<PerfReport>().clone();
    assert_eq!(report.players, 1);
    assert!(report.ticks_per_sec > 10.0, "{report:?}");
    assert!(report.sent_bytes_per_sec > 0.0, "{report:?}");
    assert!(report.received_bytes_per_sec > 0.0, "{report:?}");
    assert!(report.part(Part::Movement).avg_ms > 0.0, "{report:?}");
    assert!(report.part(Part::Physics).avg_ms > 0.0, "{report:?}");
    let got = client.world().resource::<ServerPerf>().0.clone();
    let got = got.expect("замеры сервера не дошли до клиента");
    assert_eq!(got.players, 1);
}

/// Одиночная игра: сервер и игрок в одном процессе, без сети.
#[test]
fn local_game_moves_player() {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, StatesPlugin))
        .add_plugins((
            ServerPlugins {
                tick_duration: TICK_DURATION,
            },
            ClientPlugins {
                tick_duration: TICK_DURATION,
            },
        ))
        .add_plugins((SharedPlugin, GameServerPlugin))
        .insert_resource(TestInput(PlayerInput {
            move_dir: Vec2::new(1.0, 0.0),
            ..default()
        }))
        .add_observer(
            |trigger: On<Add<(Player, Controlled)>>,
             q: Query<(), (With<Player>, With<Controlled>)>,
             mut commands: Commands| {
                if q.contains(trigger.entity) {
                    commands
                        .entity(trigger.entity)
                        .insert(InputMarker::<PlayerInput>::default());
                }
            },
        )
        .add_systems(
            FixedPreUpdate,
            (|input: Res<TestInput>,
              mut q: Query<&mut ActionState<PlayerInput>, With<InputMarker<PlayerInput>>>| {
                for mut state in &mut q {
                    state.0 = input.0.clone();
                }
            })
            .in_set(InputSystems::WriteClientInputs),
        );
    insert_terrain(app.world_mut(), test_terrain());
    let server = ::server::spawn_local_server(app.world_mut());
    app.world_mut()
        .spawn((Client, LinkOf { endpoint: server }));
    app.add_systems(
        Startup,
        (
            start_server,
            |mut commands: Commands, client: Single<Entity, With<Client>>| {
                commands.trigger(Connect {
                    entity: client.into_inner(),
                });
            },
        )
            .chain(),
    );
    app.finish();
    app.cleanup();

    let start = std::time::Instant::now();
    while start.elapsed() < Duration::from_secs(1) {
        app.update();
        std::thread::sleep(Duration::from_millis(4));
    }
    let positions: Vec<_> = app
        .world_mut()
        .query_filtered::<&SimPosition, (With<Player>, With<Controlled>)>()
        .iter(app.world())
        .copied()
        .collect();
    assert_eq!(positions.len(), 1, "нет своего персонажа");
    assert!(positions[0].0.x > 0.5, "персонаж не двигается: {positions:?}");
}

/// Что клиент узнал о зомби из своего канала.
#[derive(Resource, Default)]
struct GotZombies {
    known: bevy::platform::collections::HashMap<u32, ZombieState>,
    bytes: usize,
}

fn receive_zombies(mut q: Query<&mut MessageReceiver<ZombieUpdate>>, mut got: ResMut<GotZombies>) {
    for mut receiver in &mut q {
        for update in receiver.receive() {
            got.bytes += update.entries.len() + update.left.len() * 4;
            for (id, state) in read_entries(update.origin, &update.entries) {
                got.known.insert(id, state);
            }
            for id in &update.left {
                got.known.remove(id);
            }
        }
    }
}

#[test]
fn zombies_reach_client() {
    let mut server = server_app_on(ZOMBIE_PORT);
    let mut client = client_app_on(ZOMBIE_PORT);
    client
        .init_resource::<GotZombies>()
        .add_systems(PreUpdate, receive_zombies.after(MessageSystems::Receive));
    run_both(&mut server, &mut client, Duration::from_secs(2));

    let ask = |client: &mut App, count: u32| {
        client
            .world_mut()
            .query_filtered::<&mut MessageSender<SpawnZombies>, With<Client>>()
            .single_mut(client.world_mut())
            .unwrap()
            .send::<ZombieChannel>(SpawnZombies { count });
    };

    ask(&mut client, 300);
    run_both(&mut server, &mut client, Duration::from_secs(1));
    let bodies: Vec<(u32, Vec3)> = server
        .world_mut()
        .query::<(&ZombieBody, &SimPosition)>()
        .iter(server.world())
        .map(|(b, p)| (b.id, p.0))
        .collect();
    assert_eq!(bodies.len(), 300);
    let got = client.world().resource::<GotZombies>();
    assert_eq!(got.known.len(), 300, "до клиента дошли не все зомби");
    for (id, p) in &bodies {
        let state = got.known.get(id).expect("нет зомби у клиента");
        assert!(state.position().distance(*p) < 0.05, "{id}: {} против {p}", state.position());
    }

    // Стоящие зомби по сети почти ничего не стоят: за секунду меньше, чем
    // по разу каждого.
    let before = client.world().resource::<GotZombies>().bytes;
    run_both(&mut server, &mut client, Duration::from_secs(1));
    let per_sec = client.world().resource::<GotZombies>().bytes - before;
    assert!(per_sec < 300 * 14, "стоящие зомби: {per_sec} байт за секунду");

    // Лишних убрали: клиент узнаёт, что они ушли.
    ask(&mut client, 100);
    run_both(&mut server, &mut client, Duration::from_secs(1));
    assert_eq!(client.world().resource::<GotZombies>().known.len(), 100);
}
