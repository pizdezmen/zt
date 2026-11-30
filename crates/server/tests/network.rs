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
    insert_terrain(app.world_mut(), test_terrain(), Default::default());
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

const INVENTORY_PORT: u16 = 5920;

/// Свой инвентарь клиента (то, что прислал сервер).
fn my_inventory(client: &App) -> Option<inventory::Inventory> {
    client.world().resource::<inventory_net::MyInventory>().0.clone()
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
