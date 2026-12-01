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
use shared::dev::{DevChannel, DevMode, DevRequest};
use shared::zombie::ZombieBody;
use shared::zombie_net::{ZombieState, ZombieUpdate, read_entries};
use shared::terrain::{Terrain, TerrainSettings, generate};
use shared::*;

const PORT: u16 = 5917;
const WORLD_ZOMBIES_PORT: u16 = 5940;
const ZOMBIE_PORT: u16 = 5918;

/// Мир 2 км: файл рельефа больше одного куска.
fn test_terrain() -> Terrain {
    Terrain::new(generate(&TerrainSettings::new(31337, 2048)))
}

fn server_app() -> App {
    server_app_on(PORT)
}

fn server_app_on(port: u16) -> App {
    server_app_with(port, test_terrain(), Default::default())
}

fn server_app_with(port: u16, terrain: Terrain, plan: shared::terrain::Plan) -> App {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, StatesPlugin))
        .add_plugins(ServerPlugins {
            tick_duration: TICK_DURATION,
        })
        .add_plugins((SharedPlugin, GameServerPlugin))
        .add_systems(Startup, start_server);
    insert_terrain(app.world_mut(), terrain, plan);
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
        .init_resource::<MyInventory>()
        .add_systems(PreUpdate, receive_inventory.after(MessageSystems::Receive))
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
    insert_terrain(app.world_mut(), test_terrain(), Default::default());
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

/// Своя игра, открытая для друга (как по приглашению Steam): хозяин играет
/// в том же процессе, что и сервер, друг подключается по сети. Сервер должен
/// двигать персонажа друга. Раньше персонаж друга у хозяина помечался
/// «интерполируемым» (как чужой для хозяина), и сервер его не считал: друг
/// стоял на месте, хотя ввод доходил (машина ездила).
#[test]
fn friend_moves_in_hosted_game() {
    const HOSTED_PORT: u16 = 5941;
    let mut host = App::new();
    host.add_plugins((MinimalPlugins, StatesPlugin))
        .add_plugins((
            ServerPlugins {
                tick_duration: TICK_DURATION,
            },
            ClientPlugins {
                tick_duration: TICK_DURATION,
            },
        ))
        .add_plugins((SharedPlugin, GameServerPlugin));
    insert_terrain(host.world_mut(), test_terrain(), Default::default());
    let server = spawn_network_server(host.world_mut(), HOSTED_PORT);
    host.world_mut()
        .spawn((Client, LinkOf { endpoint: server }));
    host.add_systems(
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
    host.finish();
    host.cleanup();
    // Хозяин успевает зайти первым.
    for _ in 0..20 {
        host.update();
        std::thread::sleep(Duration::from_millis(4));
    }

    let mut friend = client_app_on(HOSTED_PORT);
    run_both(&mut host, &mut friend, Duration::from_secs(2));
    let players = host
        .world_mut()
        .query_filtered::<(), With<Player>>()
        .iter(host.world())
        .count();
    assert_eq!(players, 2, "друг не зашёл");

    // Друг идёт вперёд (-Z), хозяин стоит.
    friend.world_mut().resource_mut::<TestInput>().0 = PlayerInput {
        move_dir: Vec2::new(0.0, -1.0),
        aim: Some(Vec2::new(0.0, -1.0)),
        ..default()
    };
    run_both(&mut host, &mut friend, Duration::from_millis(800));
    let positions: Vec<_> = host
        .world_mut()
        .query_filtered::<&SimPosition, With<Player>>()
        .iter(host.world())
        .copied()
        .collect();
    assert!(
        positions.iter().any(|p| p.0.z < -0.3),
        "сервер не двигает персонажа друга: {positions:?}"
    );
}

/// Что клиент узнал о зомби из своего канала.
#[derive(Resource, Default)]
struct GotZombies {
    known: bevy::platform::collections::HashMap<u32, ZombieState>,
    bytes: usize,
    /// Номер последней пришедшей рассылки и сколько разных пришло.
    last_seq: u32,
    sends: usize,
}

fn receive_zombies(mut q: Query<&mut MessageReceiver<ZombieUpdate>>, mut got: ResMut<GotZombies>) {
    for mut receiver in &mut q {
        for update in receiver.receive() {
            got.bytes += update.entries.len() + update.left.len() * 4;
            if update.seq != got.last_seq {
                got.last_seq = update.seq;
                got.sends += 1;
            }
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
            .query_filtered::<&mut MessageSender<DevRequest>, With<Client>>()
            .single_mut(client.world_mut())
            .unwrap()
            .send::<DevChannel>(DevRequest::SetZombieCount { count });
    };
    let zombies_on_server = |server: &mut App| {
        server
            .world_mut()
            .query::<&ZombieBody>()
            .iter(server.world())
            .count()
    };

    // Клиент по сети не хозяин: без --dev сервер отказывает.
    ask(&mut client, 300);
    run_both(&mut server, &mut client, Duration::from_secs(1));
    assert_eq!(zombies_on_server(&mut server), 0, "просьба без --dev выполнена");

    // Здесь проверяем стоящих зомби: без здоровья игрок им не цель (мозг
    // зомби бьёт только тех, у кого есть здоровье), и толпа не двинется.
    let players: Vec<Entity> = server
        .world_mut()
        .query_filtered::<Entity, With<Player>>()
        .iter(server.world())
        .collect();
    for player in players {
        server
            .world_mut()
            .entity_mut(player)
            .remove::<shared::player_health::PlayerHealth>();
    }
    server.world_mut().insert_resource(DevMode);
    ask(&mut client, 300);
    run_both(&mut server, &mut client, Duration::from_secs(1));
    let bodies: Vec<(u32, Vec3)> = server
        .world_mut()
        .query::<(&ZombieBody, &SimPosition)>()
        .iter(server.world())
        .map(|(b, p)| (b.id.0, p.0))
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

const CAR_PORT: u16 = 5919;

/// Как у настоящего клиента: сел за руль = машина предсказывается, вышел =
/// интерполируется (в игре это `client::vehicle`).
fn predict_own_car(
    local: Query<Option<&seat::Seated>, (With<Player>, With<Controlled>)>,
    cars: Query<(Entity, Has<Predicted>, Has<Interpolated>, Has<SwitchBlend>), With<vehicle::Vehicle>>,
    mut commands: Commands,
) {
    let driving = local.iter().flatten().find(|s| s.is_driver()).map(|s| s.vehicle);
    for (car, predicted, interpolated, blending) in &cars {
        if blending {
            continue;
        }
        if driving == Some(car) && interpolated {
            commands.entity(car).insert(TimelineSwitch::to_predicted());
        } else if driving != Some(car) && predicted {
            commands.entity(car).insert(TimelineSwitch::to_interpolated());
        }
    }
}

fn car_state<F: bevy::ecs::query::QueryFilter>(app: &mut App) -> vehicle::VehicleState {
    *app.world_mut()
        .query_filtered::<&vehicle::VehicleState, (With<vehicle::Vehicle>, F)>()
        .single(app.world())
        .unwrap()
}

/// Машина по сети: клиент видит её, подходит, садится за руль, машина у него
/// становится предсказанной и едет по его кнопкам вместе с сервером. Выходит:
/// машина снова интерполируется, игрок стоит рядом с ней.
#[test]
fn client_drives_car() {
    let mut server = server_app_on(CAR_PORT);
    let mut client = client_app_on(CAR_PORT);
    client.add_systems(Update, predict_own_car);
    run_both(&mut server, &mut client, Duration::from_secs(2));

    let start = car_state::<With<Interpolated>>(&mut client);

    // Подходим к машине (она в 8 м впереди, в -Z) и жмём «сесть».
    let mut input = PlayerInput {
        move_dir: Vec2::new(0.0, -1.0),
        aim: Some(Vec2::new(0.0, -1.0)),
        ..default()
    };
    client.world_mut().resource_mut::<TestInput>().0 = input.clone();
    run_both(&mut server, &mut client, Duration::from_millis(1500));
    input.move_dir = Vec2::ZERO;
    input.presses.press_use_vehicle();
    client.world_mut().resource_mut::<TestInput>().0 = input.clone();
    run_both(&mut server, &mut client, Duration::from_millis(1500));

    let seated = server
        .world_mut()
        .query_filtered::<&seat::Seated, With<Player>>()
        .single(server.world())
        .copied()
        .expect("сервер не посадил игрока");
    assert!(seated.is_driver());
    let mine = client
        .world_mut()
        .query_filtered::<&seat::Seated, (With<Player>, With<Controlled>)>()
        .single(client.world())
        .copied()
        .expect("клиент не знает, что сидит");
    let car = client
        .world_mut()
        .query_filtered::<Entity, With<vehicle::Vehicle>>()
        .single(client.world())
        .unwrap();
    assert_eq!(mine.vehicle, car, "место указывает не на ту машину");
    assert!(client.world().get::<Predicted>(car).is_some(), "машина не стала предсказанной");

    // Газ: машина едет вперёд (у неё перёд в +X) и у клиента, и на сервере.
    input.drive = Vec2::new(0.0, 1.0);
    client.world_mut().resource_mut::<TestInput>().0 = input.clone();
    run_both(&mut server, &mut client, Duration::from_millis(2500));
    let on_server = car_state::<()>(&mut server);
    let on_client = car_state::<With<Predicted>>(&mut client);
    assert!(on_server.position.x - start.position.x > 5.0, "сервер: {}", on_server.position);
    assert!(on_client.position.x - start.position.x > 5.0, "клиент: {}", on_client.position);
    // Клиент впереди сервера на задержку сети, не больше.
    let gap = on_client.position.distance(on_server.position);
    assert!(gap < 3.0, "клиент и сервер разошлись на {gap} м");

    // Тормозим, выходим.
    input.drive = Vec2::new(0.0, -1.0);
    client.world_mut().resource_mut::<TestInput>().0 = input.clone();
    run_both(&mut server, &mut client, Duration::from_millis(2500));
    input.drive = Vec2::ZERO;
    input.presses.press_use_vehicle();
    client.world_mut().resource_mut::<TestInput>().0 = input.clone();
    run_both(&mut server, &mut client, Duration::from_millis(2000));
    assert_eq!(
        server
            .world_mut()
            .query_filtered::<(), (With<Player>, With<seat::Seated>)>()
            .iter(server.world())
            .count(),
        0,
        "сервер не высадил игрока"
    );
    assert!(client.world().get::<Interpolated>(car).is_some(), "машина не вернулась к интерполяции");
    let car_now = car_state::<()>(&mut server);
    let feet = server
        .world_mut()
        .query_filtered::<&SimPosition, With<Player>>()
        .single(server.world())
        .unwrap()
        .0;
    let d = feet.xz().distance(car_now.position.xz());
    assert!(d > 1.0 && d < 4.0, "вышел в {d} м от центра машины");
    let on_client = client
        .world_mut()
        .query_filtered::<&SimPosition, (With<Player>, With<Predicted>)>()
        .single(client.world())
        .unwrap()
        .0;
    assert!(on_client.distance(feet) < 0.5, "у клиента игрок не там: {on_client} / {feet}");
}

const CAR_LAG_PORT: u16 = 5929;

/// Сколько раз клиент откатывался и сколько тиков пересчитал заново.
#[derive(Resource, Default, Debug)]
struct Rollbacks {
    started: u32,
    replayed_ticks: u32,
    in_rollback: bool,
}

/// Машина при пинге: клиент рулит (газ, повороты, тормоз) при задержке
/// пакетов от сервера 60 ± 15 мс, а сервер считает машину чуть иначе, чем
/// клиент (миллиметры). Такие расхождения не стоят пересчёта
/// (`shared::vehicle::vehicle_needs_rollback`): откатов почти нет, а
/// предсказание не уходит от сервера. Печатает, сколько было откатов, для
/// замера.
#[test]
fn car_rollbacks_with_lag() {
    use lightyear::core::timeline::Rollback;
    use lightyear::link::RecvLinkConditioner as LinkConditioner;
    use lightyear::link::prelude::LinkConditionerConfig;

    let mut server = server_app_on(CAR_LAG_PORT);
    // На сервере машина чуть-чуть отличается от предсказания (как на
    // настоящем сервере: ввод пришёл на тик позже, зомби задел, другое
    // железо): каждый тик сдвиг на несколько миллиметров туда-сюда.
    server.add_systems(
        FixedUpdate,
        (|mut cars: Query<&mut vehicle::VehicleState>, mut n: Local<u32>| {
            *n += 1;
            let wobble = if *n % 2 == 0 { 0.003 } else { -0.003 };
            for mut car in &mut cars {
                if !car.asleep {
                    car.position.x += wobble;
                }
            }
        })
        .after(vehicle::VehicleSystems::Drive),
    );
    let mut client = client_app_on(CAR_LAG_PORT);
    let link = client
        .world_mut()
        .query_filtered::<Entity, With<Client>>()
        .single(client.world())
        .unwrap();
    let conditioner = LinkConditioner::new(LinkConditionerConfig {
        incoming_latency: Duration::from_millis(60),
        incoming_jitter: Duration::from_millis(15),
        ..default()
    });
    let mut link_component = client.world_mut().get_mut::<Link>(link).unwrap();
    *link_component = std::mem::take(&mut *link_component).with_conditioner(conditioner);
    client
        .init_resource::<Rollbacks>()
        .add_systems(Update, predict_own_car)
        .add_systems(
            FixedPreUpdate,
            |rollback: Option<Res<Rollback>>, mut count: ResMut<Rollbacks>| {
                let now = rollback.is_some();
                if now {
                    count.replayed_ticks += 1;
                    if !count.in_rollback {
                        count.started += 1;
                    }
                }
                count.in_rollback = now;
            },
        );
    run_both(&mut server, &mut client, Duration::from_secs(2));

    // К машине и за руль.
    let mut input = PlayerInput {
        move_dir: Vec2::new(0.0, -1.0),
        aim: Some(Vec2::new(0.0, -1.0)),
        ..default()
    };
    client.world_mut().resource_mut::<TestInput>().0 = input.clone();
    run_both(&mut server, &mut client, Duration::from_millis(1500));
    input.move_dir = Vec2::ZERO;
    input.presses.press_use_vehicle();
    client.world_mut().resource_mut::<TestInput>().0 = input.clone();
    run_both(&mut server, &mut client, Duration::from_millis(2000));
    let car = client
        .world_mut()
        .query_filtered::<Entity, With<vehicle::Vehicle>>()
        .single(client.world())
        .unwrap();
    assert!(client.world().get::<Predicted>(car).is_some(), "машина не стала предсказанной");

    // Едем: газ, влево, вправо, тормоз.
    *client.world_mut().resource_mut::<Rollbacks>() = Rollbacks::default();
    let started = std::time::Instant::now();
    for drive in [
        Vec2::new(0.0, 1.0),
        Vec2::new(-1.0, 1.0),
        Vec2::new(1.0, 1.0),
        Vec2::new(0.0, 1.0),
        Vec2::new(0.0, -1.0),
    ] {
        input.drive = drive;
        client.world_mut().resource_mut::<TestInput>().0 = input.clone();
        run_both(&mut server, &mut client, Duration::from_millis(1200));
    }
    let secs = started.elapsed().as_secs_f32();
    let count = client.world().resource::<Rollbacks>();
    eprintln!(
        "За {secs:.1} с езды при пинге: откатов {}, пересчитано тиков {}",
        count.started, count.replayed_ticks
    );
    // Без порога было больше сотни откатов за эти 6 с (каждый пакет).
    assert!(count.started < 10, "слишком много откатов: {count:?}");
    let on_server = car_state::<()>(&mut server);
    let on_client = car_state::<With<Predicted>>(&mut client);
    let gap = on_client.position.distance(on_server.position);
    assert!(gap < 3.0, "клиент и сервер разошлись на {gap} м");
}

const INVENTORY_PORT: u16 = 5920;

/// Свой инвентарь клиента (то, что прислал сервер).
fn my_inventory(client: &App) -> Option<inventory::Inventory> {
    client.world().resource::<MyInventory>().0.clone()
}

/// Свой инвентарь у пробного клиента (у игры такой же в `client::inventory`).
#[derive(Resource, Default)]
struct MyInventory(Option<inventory::Inventory>);

fn receive_inventory(
    mut receivers: Query<&mut MessageReceiver<inventory_net::InventorySync>>,
    mut mine: ResMut<MyInventory>,
) {
    for mut receiver in &mut receivers {
        for inventory_net::InventorySync(inv) in receiver.receive() {
            mine.0 = Some(inv);
        }
    }
}

fn server_inventory(server: &mut App) -> inventory::Inventory {
    server
        .world_mut()
        .query_filtered::<&inventory::Inventory, With<Player>>()
        .single(server.world())
        .unwrap()
        .clone()
}

#[test]
fn inventory_goes_through_server() {
    use inventory::{Bags, EquipSlot, ItemCatalog, ItemStack, Section, SlotRef};
    use inventory_net::{InventoryChannel, InventoryRequest, Outfit};

    let mut server = server_app_on(INVENTORY_PORT);
    let mut client = client_app_on(INVENTORY_PORT);
    run_both(&mut server, &mut client, Duration::from_secs(2));

    // Вход: пустой инвентарь уже у клиента.
    assert_eq!(my_inventory(&client), Some(inventory::Inventory::default()));

    // Сервер выдаёт рюкзак, бинты и ботинки.
    let c = ItemCatalog::builtin();
    let bandage = c.by_key("bandage").unwrap().id;
    let boots = c.by_key("boots").unwrap();
    {
        let mut q = server
            .world_mut()
            .query_filtered::<&mut inventory::Inventory, With<Player>>();
        let mut inv = q.single_mut(server.world_mut()).unwrap();
        inv.equipment[EquipSlot::Back.index()] =
            Some(ItemStack::new(c.by_key("backpack_hiking").unwrap(), 1));
        inv.hotbar[0] = Some(ItemStack::new(boots, 1));
        Bags::new(&mut inv, None).add(&c, bandage, 7).unwrap();
    }
    run_both(&mut server, &mut client, Duration::from_millis(500));
    assert_eq!(my_inventory(&client).as_ref(), Some(&server_inventory(&mut server)));

    // Клиент просит: 3 бинта в быстрый слот 2, ботинки на ноги, ботинки на
    // голову (сервер откажет) и выбрать слот 2.
    let requests = [
        InventoryRequest::Move {
            from: SlotRef::new(Section::Backpack, 0),
            to: SlotRef::new(Section::Hotbar, 2),
            count: 3,
        },
        InventoryRequest::Move {
            from: SlotRef::new(Section::Hotbar, 0),
            to: SlotRef::new(Section::Equipment, EquipSlot::Feet as u16),
            count: 1,
        },
        InventoryRequest::Move {
            from: SlotRef::new(Section::Equipment, EquipSlot::Feet as u16),
            to: SlotRef::new(Section::Equipment, EquipSlot::Head as u16),
            count: 1,
        },
        InventoryRequest::Select(2),
    ];
    {
        let mut q = client
            .world_mut()
            .query_filtered::<&mut MessageSender<InventoryRequest>, With<Client>>();
        let mut sender = q.single_mut(client.world_mut()).unwrap();
        for r in requests {
            sender.send::<InventoryChannel>(r);
        }
    }
    run_both(&mut server, &mut client, Duration::from_millis(500));

    let inv = server_inventory(&mut server);
    assert_eq!(inv.backpack()[0].as_ref().unwrap().count, 4);
    assert_eq!(inv.hotbar[2].as_ref().unwrap().count, 3);
    assert_eq!(inv.equipped(EquipSlot::Feet).unwrap().item, boots.id);
    assert!(inv.equipped(EquipSlot::Head).is_none());
    assert_eq!(inv.selected, 2);
    assert_eq!(my_inventory(&client), Some(inv));

    // Остальные видят одежду и вещь в руках (у клиента это его персонаж).
    let outfit = client
        .world_mut()
        .query_filtered::<&Outfit, With<Player>>()
        .iter(client.world())
        .next()
        .cloned()
        .expect("одежда не дошла до клиента");
    assert_eq!(outfit.worn(EquipSlot::Feet), Some(boots.id));
    assert_eq!(outfit.in_hands, Some(bandage));
}

const ATTACK_PORT: u16 = 5931;

fn server_health(server: &mut App) -> shared::player_health::PlayerHealth {
    *server
        .world_mut()
        .query_filtered::<&shared::player_health::PlayerHealth, With<Player>>()
        .single(server.world())
        .unwrap()
}

/// Зомби замечает игрока, подходит и бьёт; здоровье доходит до клиента; на
/// нуле игрок появляется заново с полным здоровьем.
#[test]
fn zombie_attacks_player() {
    let mut server = server_app_on(ATTACK_PORT);
    let mut client = client_app_on(ATTACK_PORT);
    run_both(&mut server, &mut client, Duration::from_secs(2));
    assert_eq!(server_health(&mut server).current, 100.0);

    // Один зомби встаёт в 6 м перед игроком.
    server.world_mut().insert_resource(DevMode);
    client
        .world_mut()
        .query_filtered::<&mut MessageSender<DevRequest>, With<Client>>()
        .single_mut(client.world_mut())
        .unwrap()
        .send::<DevChannel>(DevRequest::SpawnZombies { variant: None, count: 1 });
    run_both(&mut server, &mut client, Duration::from_secs(5));

    let health = server_health(&mut server);
    assert!(health.current < 100.0, "зомби не ударил: {health:?}");
    let on_client: Vec<shared::player_health::PlayerHealth> = client
        .world_mut()
        .query_filtered::<&shared::player_health::PlayerHealth, With<Player>>()
        .iter(client.world())
        .copied()
        .collect();
    assert_eq!(on_client.len(), 1, "здоровье не дошло до клиента");
    assert!(on_client[0].current < 100.0, "у клиента здоровье не убавилось: {on_client:?}");

    // Почти мёртв: следующий удар убивает, игрок появляется заново.
    server
        .world_mut()
        .query_filtered::<&mut shared::player_health::PlayerHealth, With<Player>>()
        .single_mut(server.world_mut())
        .unwrap()
        .current = 1.0;
    run_both(&mut server, &mut client, Duration::from_secs(3));
    let health = server_health(&mut server);
    assert_eq!(health.deaths, 1, "{health:?}");
    assert!(health.current > 80.0, "{health:?}");
}

const MELEE_PORT: u16 = 5932;

fn zombie_health(server: &mut App) -> Vec<f32> {
    server
        .world_mut()
        .query_filtered::<&shared::zombie::Health, With<ZombieBody>>()
        .iter(server.world())
        .map(|h| h.0)
        .collect()
}

/// Игрок с битой в руках бьёт подошедшего зомби: здоровье убывает, удар
/// тратит выносливость, третий удар убивает.
#[test]
fn bat_hits_zombie() {
    use inventory::{ItemCatalog, ItemStack};

    let mut server = server_app_on(MELEE_PORT);
    let mut client = client_app_on(MELEE_PORT);
    run_both(&mut server, &mut client, Duration::from_secs(2));

    // Бита в первом слоте, он выбран.
    let c = ItemCatalog::builtin();
    {
        let mut q = server
            .world_mut()
            .query_filtered::<&mut inventory::Inventory, With<Player>>();
        let mut inv = q.single_mut(server.world_mut()).unwrap();
        inv.hotbar[0] = Some(ItemStack::new(c.by_key("bat_01").unwrap(), 1));
        inv.selected = 0;
    }
    // Один зомби в 6 м перед игроком: подходит вплотную.
    server.world_mut().insert_resource(DevMode);
    client
        .world_mut()
        .query_filtered::<&mut MessageSender<DevRequest>, With<Client>>()
        .single_mut(client.world_mut())
        .unwrap()
        .send::<DevChannel>(DevRequest::SpawnZombies { variant: None, count: 1 });
    run_both(&mut server, &mut client, Duration::from_secs(3));
    assert_eq!(zombie_health(&mut server), vec![100.0]);

    // Смотрим на зомби и бьём.
    let me = server
        .world_mut()
        .query_filtered::<&SimPosition, With<Player>>()
        .single(server.world())
        .unwrap()
        .0;
    let zombie = server
        .world_mut()
        .query_filtered::<&SimPosition, With<ZombieBody>>()
        .single(server.world())
        .unwrap()
        .0;
    let mut input = PlayerInput {
        aim: Some((zombie - me).xz().normalize()),
        ..default()
    };
    input.presses.press_action(Action::Swing);
    client.world_mut().resource_mut::<TestInput>().0 = input.clone();
    run_both(&mut server, &mut client, Duration::from_millis(1000));
    let hp = zombie_health(&mut server);
    assert_eq!(hp, vec![55.0], "бита не попала");
    let stamina = *server
        .world_mut()
        .query_filtered::<&shared::needs::Stamina, With<Player>>()
        .single(server.world())
        .unwrap();
    assert!(stamina.value < 100.0, "удар не потратил сил: {stamina:?}");

    for _ in 0..2 {
        input.presses.press_action(Action::Swing);
        client.world_mut().resource_mut::<TestInput>().0 = input.clone();
        run_both(&mut server, &mut client, Duration::from_millis(1000));
    }
    assert!(zombie_health(&mut server).is_empty(), "зомби не умер");
}

/// Удар без оружия в руках (или не тем ударом) зомби не ранит.
#[test]
fn swing_without_bat_does_nothing() {
    let mut server = server_app_on(MELEE_PORT + 1);
    let mut client = client_app_on(MELEE_PORT + 1);
    run_both(&mut server, &mut client, Duration::from_secs(2));
    server.world_mut().insert_resource(DevMode);
    client
        .world_mut()
        .query_filtered::<&mut MessageSender<DevRequest>, With<Client>>()
        .single_mut(client.world_mut())
        .unwrap()
        .send::<DevChannel>(DevRequest::SpawnZombies { variant: None, count: 1 });
    run_both(&mut server, &mut client, Duration::from_secs(3));
    let me = server
        .world_mut()
        .query_filtered::<&SimPosition, With<Player>>()
        .single(server.world())
        .unwrap()
        .0;
    let zombie = server
        .world_mut()
        .query_filtered::<&SimPosition, With<ZombieBody>>()
        .single(server.world())
        .unwrap()
        .0;
    let mut input = PlayerInput {
        aim: Some((zombie - me).xz().normalize()),
        ..default()
    };
    input.presses.press_action(Action::Swing);
    client.world_mut().resource_mut::<TestInput>().0 = input;
    run_both(&mut server, &mut client, Duration::from_millis(1000));
    assert_eq!(zombie_health(&mut server), vec![100.0]);
}

/// Мир с поселениями и сохранением: зомби мира стоят записями, рядом с
/// игроком становятся телами, издали видны стоящими, убитый пропадает
/// насовсем, ушёл игрок = снова записи.
#[test]
fn world_zombies_wake_near_player() {
    use ::server::changes::{Change, Thing, WorldChanges};
    use ::server::population::{Population, RESIDENT_ID_BASE, Resident, SLEEP_RADIUS, WAKE_RADIUS};
    use ::server::zombie_damage::DamageZombie;

    let (terrain, plan) = worldgen::plan::build_world(42, 2048);
    let plan = shared::terrain::Plan::new(plan, &terrain);
    let mut server = server_app_with(WORLD_ZOMBIES_PORT, Terrain::new(terrain), plan);
    server.world_mut().insert_resource(WorldChanges::in_memory());
    let mut client = client_app_on(WORLD_ZOMBIES_PORT);
    client
        .init_resource::<GotZombies>()
        .add_systems(PreUpdate, receive_zombies.after(MessageSystems::Receive));
    run_both(&mut server, &mut client, Duration::from_secs(3));

    let player = server
        .world_mut()
        .query_filtered::<(Entity, &SimPosition), With<Player>>()
        .single(server.world())
        .map(|(e, p)| (e, p.0))
        .unwrap();
    // Здесь проверяем, кто где стоит: пусть мозг зомби не трогает игрока.
    server
        .world_mut()
        .entity_mut(player.0)
        .remove::<shared::player_health::PlayerHealth>();
    let bodies = |server: &mut App| -> Vec<(u32, Vec3)> {
        server
            .world_mut()
            .query_filtered::<(&ZombieBody, &SimPosition), With<Resident>>()
            .iter(server.world())
            .map(|(b, p)| (b.id.0, p.0))
            .collect()
    };
    let awake = bodies(&mut server);
    let (records, awake_count) = server.world().resource::<Population>().counts();
    assert!(!awake.is_empty(), "у игрока никого: записей {records}");
    assert_eq!(awake.len(), awake_count);
    for (id, p) in &awake {
        assert!(*id >= RESIDENT_ID_BASE);
        assert!(p.xz().distance(player.1.xz()) <= SLEEP_RADIUS + 5.0, "{id} далеко: {p}");
    }
    // Клиент видит и тела, и записи до дальности видимости.
    let got = client.world().resource::<GotZombies>();
    assert!(got.known.len() > awake.len(), "записей не видно: {} / {}", got.known.len(), awake.len());
    for (id, _) in &awake {
        assert!(got.known.contains_key(id), "тела {id} нет у клиента");
    }

    // Убили одного: его нет ни телом, ни записью, и это записано в мир.
    let victim = awake[0].0;
    let (entity, home) = server
        .world_mut()
        .query::<(Entity, &ZombieBody, &Resident)>()
        .iter(server.world())
        .find(|(_, b, _)| b.id.0 == victim)
        .map(|(e, _, r)| (e, r.home))
        .unwrap();
    server.world_mut().write_message(DamageZombie {
        id: shared::zombie::ZombieId(victim),
        amount: 1000.0,
    });
    run_both(&mut server, &mut client, Duration::from_millis(500));
    assert!(server.world().get_entity(entity).is_err(), "тело не убрано");
    assert!(server.world().resource::<Population>().record(shared::zombie::ZombieId(victim)).is_none());
    assert_eq!(server.world().resource::<Population>().killed, 1);
    let saved = server
        .world_mut()
        .resource_mut::<WorldChanges>()
        .get(home, &Thing::Zombie((victim - RESIDENT_ID_BASE) as u64))
        .cloned();
    assert_eq!(saved, Some(Change::Gone), "убитый не записан в мир");

    // Игрок ушёл далеко: тела снова записи (и убитый не вернулся).
    let far = Vec3::new(player.1.x + 2.0 * SLEEP_RADIUS + WAKE_RADIUS, player.1.y, player.1.z);
    server.world_mut().get_mut::<SimPosition>(player.0).unwrap().0 = far;
    run_both(&mut server, &mut client, Duration::from_millis(600));
    let now = bodies(&mut server);
    assert!(now.iter().all(|(_, p)| p.xz().distance(far.xz()) <= SLEEP_RADIUS + 5.0));
    assert!(now.iter().all(|(id, _)| awake.iter().all(|(old, _)| old != id)), "старые тела не уснули");
    let pop = server.world().resource::<Population>();
    assert!(pop.record(shared::zombie::ZombieId(victim)).is_none(), "убитый вернулся");
    for (id, _) in awake.iter().skip(1) {
        assert!(pop.record(shared::zombie::ZombieId(*id)).is_some(), "{id} пропал");
    }
}

const LOAD_PORT: u16 = 5941;

/// Замер для отчёта: мир 8192 м (зерно 42), игрок стоит в самом густом месте.
/// `cargo test --release -p server --test network world_zombies_load -- --ignored --nocapture`
#[test]
#[ignore]
fn world_zombies_load() {
    use ::server::changes::WorldChanges;
    use ::server::population::{Population, WAKE_RADIUS};
    use shared::zombie_net::ZOMBIE_VIEW_DISTANCE;

    let (terrain, plan) = worldgen::plan::build_world(42, 8192);
    let all = worldgen::population::populate(42, &terrain, &plan);
    let around = |x: f32, z: f32, r: f32| {
        all.iter().filter(|z0| (z0.x - x).powi(2) + (z0.z - z).powi(2) <= r * r).count()
    };
    let (densest, _) = plan
        .houses
        .iter()
        .map(|h| h.center())
        .map(|(x, z)| ((x, z), around(x, z, WAKE_RADIUS)))
        .max_by_key(|(_, n)| *n)
        .unwrap();
    let wild = (-1000.0f32, 1500.0f32);
    for (name, (x, z)) in [("место появления", plan.spawn), ("самое густое", densest), ("вне поселений", wild)] {
        println!(
            "{name}: телами (до {WAKE_RADIUS} м) {}, видно (до {ZOMBIE_VIEW_DISTANCE} м) {}",
            around(x, z, WAKE_RADIUS),
            around(x, z, ZOMBIE_VIEW_DISTANCE)
        );
    }
    println!("всего зомби {}, запись {} байт", all.len(), core::mem::size_of::<::server::population::Record>());

    let ground = terrain.height(densest.0, densest.1);
    let plan = shared::terrain::Plan::new(plan, &terrain);
    let mut server = server_app_with(LOAD_PORT, Terrain::new(terrain), plan);
    server.world_mut().insert_resource(WorldChanges::in_memory());
    let mut client = client_app_on(LOAD_PORT);
    client
        .init_resource::<GotZombies>()
        .add_systems(PreUpdate, receive_zombies.after(MessageSystems::Receive));
    run_both(&mut server, &mut client, Duration::from_secs(2));
    let player = server
        .world_mut()
        .query_filtered::<Entity, With<Player>>()
        .single(server.world())
        .unwrap();
    server.world_mut().get_mut::<SimPosition>(player).unwrap().0 = Vec3::new(densest.0, ground + 0.5, densest.1);
    run_both(&mut server, &mut client, Duration::from_secs(4));
    let before = client.world().resource::<GotZombies>().bytes;
    run_both(&mut server, &mut client, Duration::from_secs(4));
    let per_sec = (client.world().resource::<GotZombies>().bytes - before) / 4;
    let report = server.world().resource::<PerfReport>().clone();
    let (records, awake) = server.world().resource::<Population>().counts();
    println!(
        "в самом густом месте: тик {:.2} мс (макс {:.2}), движение {:.2}, физика {:.2}; телами {awake}, записями {records}; у клиента {} зомби, {:.1} КБ/с",
        report.work.avg_ms,
        report.work.max_ms,
        report.part(Part::Movement).avg_ms,
        report.part(Part::Physics).avg_ms,
        client.world().resource::<GotZombies>().known.len(),
        per_sec as f32 / 1024.0
    );
}

const TRAFFIC_PORT: u16 = 5942;

/// Замер трафика зомби: 3000 идущих зомби вокруг игрока (300 ближе 100 м,
/// 700 от 100 до 300 м, 2000 от 300 до 1000 м), все идут шагом по кругу.
/// `cargo test --release -p server --test network zombie_traffic -- --ignored --nocapture`
#[test]
#[ignore]
fn zombie_traffic() {
    let mut server = server_app_on(TRAFFIC_PORT);
    let mut client = client_app_on(TRAFFIC_PORT);
    client
        .init_resource::<GotZombies>()
        .add_systems(PreUpdate, receive_zombies.after(MessageSystems::Receive));
    run_both(&mut server, &mut client, Duration::from_secs(2));
    let (_player, center) = server
        .world_mut()
        .query_filtered::<(Entity, &SimPosition), With<Player>>()
        .single(server.world())
        .map(|(e, p)| (e, p.0))
        .unwrap();
        let terrain = server.world().resource::<Terrain>().clone();
    let mut rng = zombie::Rng(7);
    let mut id = 1_000_000u32;
    for (count, inner, outer) in [(300, 5.0f32, 100.0f32), (700, 100.0, 300.0), (2000, 300.0, 1000.0)] {
        for _ in 0..count {
            let angle = rng.unit() * core::f32::consts::TAU;
            let r = (inner * inner + rng.unit() * (outer * outer - inner * inner)).sqrt();
            let p = center.xz() + Vec2::from_angle(angle) * r;
            let p = terrain.clamp_to_map(p);
            id += 1;
            server.world_mut().spawn((
                ZombieBody { id: shared::zombie::ZombieId(id), variant: 0 },
                SimPosition(Vec3::new(p.x, terrain.height(p.x, p.y), p.y)),
                Facing(zombie::facing_of(angle)),
            ));
        }
    }
    // Без мозга: каждый тик идут шагом по кругу вокруг игрока (всё время
    // в движении и понемногу поворачивают, как толпа).
    server.add_systems(
        FixedUpdate,
        (move |mut q: Query<(&SimPosition, &mut BotInput), With<ZombieBody>>| {
            for (p, mut input) in &mut q {
                let around = (p.0.xz() - center.xz()).normalize_or(Vec2::X).perp();
                input.0 = PlayerInput {
                    move_dir: around,
                    aim: Some(around),
                    walk: true,
                    ..default()
                };
            }
        })
        .before(simulate_characters),
    );
    run_both(&mut server, &mut client, Duration::from_secs(2));
    let moving = server
        .world_mut()
        .query::<(&ZombieBody, &MotionState)>()
        .iter(server.world())
        .filter(|(_, m)| m.moving.is_some())
        .count();
    let before = client.world().resource::<GotZombies>().bytes;
    let sends_before = client.world().resource::<GotZombies>().sends;
    let secs = 4;
    run_both(&mut server, &mut client, Duration::from_secs(secs));
    let per_sec = (client.world().resource::<GotZombies>().bytes - before) / secs as usize;
    // Счётчик сервера (как в F3): всё, что ушло по сети за последнюю секунду.
    let report = server.world().resource::<PerfReport>().clone();
    let sent = report.sent_bytes_per_sec;
    let sends = (client.world().resource::<GotZombies>().sends - sends_before) as f32 / secs as f32;
    // Здесь сервер и клиент в одном потоке и не успевают 20 рассылок в
    // секунду, поэтому пересчитываем на настоящие 20 в секунду.
    let scale = 20.0 / sends.max(0.1);
    println!(
        "зомби: идут {moving} из 3000, у клиента {}; рассылок {sends:.1}/с (тиков сервера {:.1}/с)",
        client.world().resource::<GotZombies>().known.len(),
        report.ticks_per_sec,
    );
    println!(
        "на 20 рассылок в секунду: канал зомби {:.1} КБ/с, всё от сервера {:.1} КБ/с",
        per_sec as f32 * scale / 1024.0,
        sent * scale / 1024.0
    );
}
