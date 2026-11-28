//! Появление персонажа игрока.

use std::f32::consts::PI;

use bevy::prelude::*;
use shared::{Facing, Player, PreviousSim, SimPosition, facing_rotation, to_xz};

pub const PLAYER_MODEL: &str = "characters/player.glb";

/// Персонаж, которым управляет этот клиент.
#[derive(Component)]
pub struct LocalPlayer;

pub struct PlayerPlugin;

impl Plugin for PlayerPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, spawn_player).add_systems(
            RunFixedMainLoop,
            interpolate_transforms.in_set(RunFixedMainLoopSystems::AfterFixedMainLoop),
        );
    }
}

fn spawn_player(mut commands: Commands, asset_server: Res<AssetServer>) {
    let base = std::env::var_os("CARGO_MANIFEST_DIR")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::current_exe().ok()?.parent().map(Into::into))
        .unwrap_or_default();
    let model_path = base.join(crate::assets_dir()).join(PLAYER_MODEL);
    if !model_path.exists() {
        error!(
            "Нет файла {}. Положи player.glb в assets/characters/ (см. README).",
            model_path.display()
        );
    }

    commands
        .spawn((
            Name::new("Player"),
            Player,
            LocalPlayer,
            Transform::from_xyz(0.0, 0.0, 0.0),
            Visibility::default(),
        ))
        .with_children(|parent| {
            // Модель Mixamo смотрит в +Z, а «вперёд» в Bevy это -Z: разворачиваем.
            parent.spawn((
                Name::new("PlayerModel"),
                WorldAssetRoot(
                    asset_server.load(GltfAssetLabel::Scene(0).from_asset(PLAYER_MODEL)),
                ),
                Transform::from_rotation(Quat::from_rotation_y(PI)),
            ));
        });
}

/// Симуляция идёт тиками (64 в секунду), а кадров больше: рисуем персонажа
/// между прошлым и текущим тиком, чтобы движение было плавным.
fn interpolate_transforms(
    fixed_time: Res<Time<Fixed>>,
    mut players: Query<(&mut Transform, &SimPosition, &PreviousSim, &Facing), With<Player>>,
) {
    let alpha = fixed_time.overstep_fraction();
    for (mut transform, position, previous, facing) in &mut players {
        transform.translation = to_xz(previous.position.lerp(position.0, alpha));
        transform.rotation =
            facing_rotation(previous.facing).slerp(facing_rotation(facing.0), alpha);
    }
}
