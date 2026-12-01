//! Выделенный сервер для игры по сети, без окна.
//!
//! Запуск: `cargo run --release -p server` (порт 5000)
//! или `cargo run --release -p server -- --port 6000`.
//! Мир: `--new-world имя --size 4096 --seed 123` или `--world имя` (см. [`server::world`]).
//! `--dev`: меню разработчика работает у всех игроков (см. [`shared::dev`]).

use bevy::{app::ScheduleRunnerPlugin, log::LogPlugin, prelude::*, state::app::StatesPlugin};
use server::{DedicatedServerPlugin, world};
use shared::{DEFAULT_PORT, TICK_DURATION};

fn main() {
    App::new()
        .add_plugins((
            MinimalPlugins
                .set(ScheduleRunnerPlugin::run_loop(TICK_DURATION))
                .set(shared::server_task_pools()),
            LogPlugin::default(),
            StatesPlugin,
        ))
        .add_plugins(DedicatedServerPlugin {
            port: parse_port().unwrap_or(DEFAULT_PORT),
            world: world::WorldArgs::from_env(),
            dev: std::env::args().any(|a| a == "--dev"),
        })
        .run();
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
