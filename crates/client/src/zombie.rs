//! Пробный зомби: одна модель из `zombies.glb` стоит рядом с местом появления,
//! чтобы посмотреть, как модель выглядит в игре. Только у клиента, без сервера,
//! движения и анимаций (это следующие шаги).
//!
//! `zombies.glb` собирается локально из набора Synty POLYGON City Zombies
//! (`tools/convert_synty_zombies.py`), в репозиторий его не кладём. Нет файла —
//! зомби просто нет.

use bevy::prelude::*;
use bevy::world_serialization::WorldInstanceReady;
use shared::terrain::Terrain;

use crate::net::GameState;

pub const ZOMBIE_MODEL: &str = "characters/zombies.glb";
/// В glb около 50 зомби на одном скелете, показываем один.
const VARIANT: &str = "Zombie_Police_Male_01";
/// Где стоит (X, Z): в нескольких метрах от места появления игрока.
const POSITION: Vec2 = Vec2::new(0.0, -5.0);

#[derive(Component)]
struct TestZombie;

pub struct ZombiePlugin;

impl Plugin for ZombiePlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, spawn_test_zombie.run_if(resource_added::<Terrain>))
            .add_systems(OnEnter(GameState::Menu), despawn_test_zombie);
    }
}

fn model_exists() -> bool {
    let base = std::env::var_os("CARGO_MANIFEST_DIR")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::current_exe().ok()?.parent().map(Into::into))
        .unwrap_or_default();
    base.join(crate::assets_dir()).join(ZOMBIE_MODEL).exists()
}

fn spawn_test_zombie(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    terrain: Res<Terrain>,
    existing: Query<(), With<TestZombie>>,
) {
    if !existing.is_empty() {
        return;
    }
    if !model_exists() {
        warn!("Нет {ZOMBIE_MODEL}, пробного зомби не будет.");
        return;
    }
    let y = terrain.height(POSITION.x, POSITION.y);
    // Модель смотрит в +Z, то есть в сторону места появления игрока.
    commands
        .spawn((
            Name::new("TestZombie"),
            TestZombie,
            WorldAssetRoot(asset_server.load(GltfAssetLabel::Scene(0).from_asset(ZOMBIE_MODEL))),
            Transform::from_xyz(POSITION.x, y, POSITION.y),
        ))
        .observe(show_one_variant);
}

/// Прячем всех зомби, кроме [`VARIANT`].
fn show_one_variant(
    trigger: On<WorldInstanceReady>,
    children: Query<&Children>,
    names: Query<&Name>,
    mut commands: Commands,
) {
    for entity in children.iter_descendants(trigger.entity) {
        let Ok(name) = names.get(entity) else { continue };
        if name.starts_with("Zombie_") && name.as_str() != VARIANT {
            commands.entity(entity).insert(Visibility::Hidden);
        }
    }
}

fn despawn_test_zombie(mut commands: Commands, zombies: Query<Entity, With<TestZombie>>) {
    for entity in &zombies {
        commands.entity(entity).despawn();
    }
}
