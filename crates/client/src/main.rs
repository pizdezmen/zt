//! Клиент игры. Сейчас: один персонаж, анимации, управление и камера сверху.
//!
//! «Всегда сервер»: логика движения живёт в крейте `shared` и крутится в
//! `FixedUpdate`. Пока сети нет, она работает прямо в клиенте.

mod animation;
mod camera;
mod hud;
mod input;
mod player;
mod world;

use bevy::prelude::*;
use shared::SharedPlugin;

fn main() {
    App::new()
        .add_plugins(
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
        .insert_resource(ClearColor(Color::srgb(0.55, 0.65, 0.72)))
        .add_plugins((
            SharedPlugin,
            world::WorldPlugin,
            player::PlayerPlugin,
            input::InputPlugin,
            animation::PlayerAnimationPlugin,
            camera::TopDownCameraPlugin,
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
