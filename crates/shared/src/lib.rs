//! Общая логика игры: то, что считает сервер (и клиент для своего персонажа).
//!
//! Здесь нет графики и анимаций, этот крейт собирается и в выделенный сервер.
//! Клиент каждый тик кладёт ввод в `ActionState<PlayerInput>` (см. [`input`]),
//! lightyear шлёт его на сервер, а [`simulate_characters`] в `FixedUpdate` двигает
//! персонажа и выставляет [`MotionState`]. Клиент по `MotionState` выбирает анимацию.

use core::net::{IpAddr, Ipv4Addr, SocketAddr};
use core::time::Duration;
use std::path::PathBuf;

use bevy::prelude::*;

pub mod crowd;
pub mod dev;
pub mod ground;
pub mod houses;
pub mod injuries;
pub mod input;
pub mod inventory;
pub mod inventory_net;
pub mod loot;
pub mod melee;
pub mod movement;
pub mod needs;
pub mod obstacle;
pub mod perf;
pub mod physics;
pub mod player_health;
pub mod protocol;
pub mod seat;
pub mod sound;
pub mod terrain;
pub mod tick;
pub mod vehicle;
pub mod water;
pub mod weapon;
pub mod zombie;
pub mod zombie_net;

pub use input::*;
pub use movement::*;

/// Папка, где игра хранит миры (`saves/`) и настройки (`settings.ron`).
///
/// При `cargo run` это текущая папка (корень проекта). У собранной игры
/// это папка с exe, поэтому папку с игрой можно переносить на другой
/// компьютер целиком, вместе с мирами и настройками.
pub fn data_dir() -> PathBuf {
    if std::env::var_os("CARGO_MANIFEST_DIR").is_some() {
        return PathBuf::new();
    }
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Into::into))
        .unwrap_or_default()
}

/// Тиков симуляции в секунду.
pub const TICK_HZ: f64 = 30.0;
pub const TICK_DURATION: Duration = Duration::from_nanos((1e9 / TICK_HZ) as u64);

/// Потолок трафика с сервера одному игроку, байт/с. Steam-соединение
/// настроено с запасом выше (см. клиентский `net.rs`).
pub const LINK_BYTES_PER_SEC: u32 = 1024 * 1024;

/// Ограничитель трафика lightyear для соединения: [`LINK_BYTES_PER_SEC`] в
/// секунду, всплеск не больше десятой доли секунды.
pub fn link_budget() -> lightyear::prelude::PriorityConfig {
    lightyear::prelude::PriorityConfig::new(LINK_BYTES_PER_SEC).with_burst_size(LINK_BYTES_PER_SEC / 10)
}

/// Порт выделенного сервера по умолчанию (UDP).
pub const DEFAULT_PORT: u16 = 5000;

/// Номер версии протокола: клиент и сервер с разными номерами не соединятся.
/// 9: у машины есть вид (PR 41).
/// 11: травмы игрока (`injuries`).
/// 12: мопед и мотоциклы (новые виды машин).
/// 13: персонаж плывёт (`MotionState::swimming`).
/// 14: ближний бой (удары Swing, Chop, Stab).
/// 15: топливо и прочность машины (`VehicleWear`).
pub const PROTOCOL_ID: u64 = 15;
/// Ключ для netcode. Пока подключение по IP без авторизации, ключ общий.
/// Steam и настоящая авторизация будут позже.
pub const PRIVATE_KEY: [u8; 32] = [0; 32];

/// Адрес выделенного сервера на этом же компьютере.
pub fn local_server_addr(port: u16) -> SocketAddr {
    SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port)
}

/// Потоки выделенного сервера: все ядра на расчёт.
///
/// По умолчанию Bevy отдаёт четверть ядер под чтение файлов и сеть (IO) и
/// ещё четверть под фоновые задачи, а на расчёт остаётся половина: на 4 ядрах
/// всего 2. Серверу эти два пула почти не нужны (по одному потоку, которые
/// спят), а движение персонажей идёт по всем потокам расчёта
/// ([`simulate_characters`]). Поэтому расчёту отдаём все ядра.
pub fn server_task_pools() -> TaskPoolPlugin {
    use bevy::app::{TaskPoolOptions, TaskPoolThreadAssignmentPolicy};
    use bevy::tasks::available_parallelism;
    let cores = available_parallelism();
    let one = TaskPoolThreadAssignmentPolicy {
        min_threads: 1,
        max_threads: 1,
        percent: 0.0,
        on_thread_spawn: None,
        on_thread_destroy: None,
    };
    TaskPoolPlugin {
        task_pool_options: TaskPoolOptions {
            // Ядра + по потоку на IO и фоновые задачи: на расчёт остаются все ядра.
            min_total_threads: cores + 2,
            max_total_threads: cores + 2,
            io: one.clone(),
            async_compute: one,
            ..default()
        },
    }
}

/// Добавлять после `ClientPlugins` / `ServerPlugins` из lightyear.
pub struct SharedPlugin;

impl Plugin for SharedPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins((
            tick::plugin,
            protocol::ProtocolPlugin,
            physics::WorldPhysicsPlugin,
            perf::PerfPlugin,
            vehicle::VehiclePlugin,
        ))
            .init_resource::<terrain::TerrainDownload>()
            .init_resource::<inventory::ItemCatalog>()
            .init_resource::<inventory_net::MyInventory>()
            .init_resource::<weapon::MyWeaponStatus>()
            .init_resource::<needs::MyNeeds>()
            .add_systems(
                PreUpdate,
                (
                    terrain::receive_terrain,
                    inventory_net::receive_inventory,
                    weapon::receive_status,
                    needs::receive_status,
                )
                    .after(lightyear::prelude::MessageSystems::Receive),
            )
            .add_systems(
                FixedUpdate,
                (simulate_characters, crowd::push_bodies, weapon::update_aim_pose)
                    .chain()
                    .after(vehicle::VehicleSystems::Drive)
                    .in_set(tick::Tick::Move),
            );
    }
}
