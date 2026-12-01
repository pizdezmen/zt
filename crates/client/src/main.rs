//! Клиент игры: окно, меню, камера, анимации, управление.
//!
//! «Всегда сервер»: одиночная игра запускает сервер внутри игры (в сеть он не
//! выходит), сетевая подключается к выделенному серверу
//! (`cargo run --release -p server`) по IP или к другу через Steam
//! (см. [`steam`]). И то и другое выбирается в главном
//! меню (см. [`ui`]), миры лежат в папке `saves/` (см. `server::world`).
//!
//! Флаги запуска, чтобы сразу попасть в игру без меню:
//! - `--connect 192.168.1.10:5000` — подключиться к серверу;
//! - `--connect-steam 76561198000000000` — подключиться к другу через Steam;
//! - `--new-world имя --size 4096 --seed 123` — создать мир и играть;
//! - `--world имя` — играть в готовый мир.
//!
//! Для разработчика: `--dump-schedules` пишет схему порядка систем и выходит
//! (см. [`schedule_dump`]); `--features tracy` включает замеры для Tracy
//! (см. docs/profiling.md).

mod animation;
mod camera;
mod correction;
mod focus;
mod forest;
mod foot_ik;
mod health_bar;
mod houses;
mod hud;
mod interior;
mod loot;
mod input;
mod dev_menu;
mod inventory;
mod item_icons;
mod minimap;
mod net;
mod perf_overlay;
mod player;
mod schedule_dump;
mod settings;
mod sound;
mod steam;
mod terrain;
mod vitals;
mod ui;
mod vehicle;
mod vehicle_panel;
mod weapon;
mod world;
mod world_map;
mod world_plan;
mod zombie;
mod zombie_far;
mod zombie_net;

use bevy::{
    prelude::*,
    window::{MonitorSelection, PresentMode, WindowMode, WindowResolution},
};
use shared::SharedPlugin;

fn main() {
    let start = net::Mode::from_args().unwrap_or_else(|e| panic!("{e}"));
    let settings = settings::load();

    let mut app = App::new();
    app.add_plugins(
        DefaultPlugins
            .set(WindowPlugin {
                primary_window: Some(Window {
                    title: "ZT".into(),
                    resolution: WindowResolution::new(settings.resolution.0, settings.resolution.1),
                    mode: if settings.fullscreen {
                        WindowMode::BorderlessFullscreen(MonitorSelection::Current)
                    } else {
                        WindowMode::Windowed
                    },
                    present_mode: if settings.vsync {
                        PresentMode::AutoVsync
                    } else {
                        PresentMode::AutoNoVsync
                    },
                    ..default()
                }),
                ..default()
            })
            .set(AssetPlugin {
                file_path: assets_dir(),
                ..default()
            }),
    )
    .insert_resource(ClearColor(Color::srgb(0.55, 0.65, 0.72)))
    .insert_resource(settings);

    // Steam (если открыт) подключается раньше сети.
    steam::init(&mut app);
    // Сеть: плагины lightyear должны стоять раньше SharedPlugin.
    app.add_plugins(net::NetPlugin);
    app.add_plugins(SharedPlugin);

    app.add_plugins((
        settings::SettingsPlugin,
        ui::UiPlugin,
        world::WorldPlugin,
        terrain::TerrainPlugin,
        player::PlayerPlugin,
        input::InputPlugin,
        animation::PlayerAnimationPlugin,
        foot_ik::FootIkPlugin,
        camera::GameCameraPlugin,
        hud::HudPlugin,
        perf_overlay::PerfOverlayPlugin,
        zombie::ZombiePlugin,
        zombie_net::ZombieNetPlugin,
        vehicle::VehiclePlugin,
        inventory::InventoryUiPlugin,
    ));
    app.add_plugins(correction::CorrectionPlugin);
    app.add_plugins(focus::FocusPlugin);
    app.add_plugins(world_plan::WorldPlanPlugin);
    app.add_plugins(forest::ForestPlugin);
    app.add_plugins(minimap::MinimapPlugin);
    app.add_plugins(item_icons::ItemIconsPlugin);
    app.add_plugins(world_map::WorldMapPlugin);
    app.add_plugins(vitals::VitalsPlugin);
    app.add_plugins(houses::HousesPlugin);
    app.add_plugins(interior::InteriorPlugin);
    app.add_plugins(loot::LootPlugin);
    app.add_plugins(dev_menu::DevMenuPlugin);
    app.add_plugins(weapon::WeaponPlugin);
    app.add_plugins(sound::SoundPlugin);
    app.add_plugins(health_bar::HealthBarPlugin);
    app.add_plugins(vehicle_panel::VehiclePanelPlugin);

    if let Some(dir) = schedule_dump::requested() {
        schedule_dump::write(&mut app, &dir);
        return;
    }
    if let Some(mode) = start {
        app.add_systems(Startup, move |mut commands: Commands| {
            commands.queue(net::StartGame(mode.clone()));
        });
    }
    app.run();
}

/// Папка `assets` лежит в корне репозитория. При `cargo run` Bevy считает пути
/// от `crates/client`, а у собранной игры от папки с exe.
pub fn assets_dir() -> String {
    if std::env::var_os("CARGO_MANIFEST_DIR").is_some() {
        "../../assets".into()
    } else {
        "assets".into()
    }
}
