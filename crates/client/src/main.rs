//! Клиент игры: окно, камера, анимации, управление.
//!
//! «Всегда сервер»:
//! - `cargo run --release` — одиночная игра, сервер запускается внутри игры
//!   и в сеть не выходит;
//! - `cargo run --release -- --connect 192.168.1.10:5000` — подключиться к
//!   выделенному серверу (`cargo run --release -p server`) по IP.

mod animation;
mod camera;
mod hud;
mod input;
mod net;
mod player;
mod world;

use bevy::prelude::*;
use shared::SharedPlugin;

fn main() {
    let mode = net::Mode::from_args();

    let mut app = App::new();
    app.add_plugins(
        DefaultPlugins
            .set(WindowPlugin {
                primary_window: Some(Window {
                    title: "ZT".into(),
                    ..default()
                }),
                ..default()
            })
            .set(AssetPlugin {
                file_path: assets_dir(),
                ..default()
            }),
    )
    .insert_resource(ClearColor(Color::srgb(0.55, 0.65, 0.72)));

    // Сеть: плагины lightyear должны стоять раньше SharedPlugin.
    net::add_network(&mut app, &mode);
    app.add_plugins(SharedPlugin);

    app.add_plugins((
        world::WorldPlugin,
        player::PlayerPlugin,
        input::InputPlugin,
        animation::PlayerAnimationPlugin,
        camera::GameCameraPlugin,
        hud::HudPlugin,
    ))
    .run();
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
