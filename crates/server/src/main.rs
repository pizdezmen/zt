//! Выделенный сервер для игры по сети, без окна.
//!
//! Запуск: `cargo run --release -p server` (порт 5000)
//! или `cargo run --release -p server -- --port 6000`.
//! Мир: `--new-world имя --size 4096 --seed 123` или `--world имя` (см. [`server::world`]).
//! `--dev`: меню разработчика работает у всех игроков (см. [`shared::dev`]).

use bevy::{app::ScheduleRunnerPlugin, log::LogPlugin, prelude::*, state::app::StatesPlugin};
use lightyear::prelude::server::ServerPlugins;
use server::{GameServerPlugin, insert_terrain, log_perf, spawn_network_server, start_server, world};
use shared::{DEFAULT_PORT, SharedPlugin, TICK_DURATION};

fn main() {
    let port = parse_port().unwrap_or(DEFAULT_PORT);

    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins
            .set(ScheduleRunnerPlugin::run_loop(TICK_DURATION))
            .set(shared::server_task_pools()),
        LogPlugin::default(),
        StatesPlugin,
    ))
    .add_plugins(ServerPlugins {
        tick_duration: TICK_DURATION,
    })
    .add_plugins((SharedPlugin, GameServerPlugin))
    .add_systems(Startup, start_server)
    .add_systems(
        Update,
        log_perf.run_if(resource_changed::<shared::perf::PerfReport>),
    );

    let args = world::WorldArgs::from_env();
    let (terrain, plan) = world::load_or_create(&args);
    app.insert_resource(server::inventory::PlayerSaves::for_world(&args.name));
    insert_terrain(app.world_mut(), terrain, plan);
    if std::env::args().any(|a| a == "--dev") {
        app.insert_resource(shared::dev::DevMode);
        warn!("Режим разработчика (--dev): меню разработчика работает у всех игроков");
    }
    spawn_network_server(app.world_mut(), port);
    info!("Сервер слушает UDP-порт {port}");
    app.run();
}

fn parse_port() -> Option<u16> {
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--port" {
            return args.next()?.parse().ok();
        }
    }
    None
}
