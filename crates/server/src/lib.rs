//! Сервер игры. Один и тот же код работает:
//! - внутри игры, когда играешь один (сервер локально, см. `client`);
//! - отдельной программой `dedicated` для сетевой игры.
//!
//! Сервер создаёт или загружает мир ([`world`]), отдаёт рельеф каждому
//! подключившемуся, создаёт ему персонажа, ставит машину, сажает в неё и
//! высаживает, считает движение по вводу от клиентов и рассылает результат всем.

pub mod changes;
pub mod dev;
pub mod inbox;
pub mod injuries;
pub mod inventory;
pub mod melee;
pub mod needs;
pub mod net;
pub mod perf;
pub mod player_damage;
pub mod players;
pub mod population;
pub mod ron_file;
pub mod saves;
pub mod terrain_upload;
pub mod vehicle_wear;
pub mod vehicles;
pub mod weapon;
pub mod world;
pub mod world_cars;
pub mod zombie_brain;
pub mod zombie_damage;
pub mod zombie_nav;
pub mod zombie_net;
pub mod zombie_spawn;

use bevy::prelude::*;

pub use net::{spawn_local_server, spawn_network_server, start_server};
pub use perf::log_perf;
pub use players::PlayerEntity;
pub use terrain_upload::{TerrainFile, insert_terrain};
pub use vehicles::{place_vehicle, place_vehicle_at};
pub use zombie_spawn::{NextZombieId, place_zombies};

/// Сборка сервера: какие механики включены. Порядок их систем задают фазы
/// тика (`shared::tick::Tick`), здесь только подключение.
pub struct GameServerPlugin;

impl Plugin for GameServerPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins((
            net::plugin,
            players::plugin,
            terrain_upload::plugin,
            perf::plugin,
            zombie_damage::plugin,
            player_damage::plugin,
            injuries::plugin,
            zombie_spawn::plugin,
            zombie_net::plugin,
            inventory::InventoryPlugin,
            needs::NeedsPlugin,
            weapon::WeaponPlugin,
            melee::MeleePlugin,
            dev::DevPlugin,
        ))
        .add_plugins((
            zombie_brain::ZombieBrainPlugin,
            saves::SavesPlugin,
            population::PopulationPlugin,
            world_cars::WorldCarsPlugin,
            vehicles::plugin,
            vehicle_wear::VehicleWearPlugin,
        ));
    }
}
