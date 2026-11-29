//! Зомби на экране: модели и анимации.
//!
//! Модели и клипы лежат в `zombies.glb` (собирается локально из набора Synty
//! POLYGON City Zombies, см. `tools/convert_synty_zombies.py`, в репозиторий
//! его не кладём). В glb каждый зомби своей сценой, все на одном скелете,
//! клипы `idle`, `walk`, `run` перенесены на этот скелет с Mixamo.
//! Нет файла — зомби не видно (на сервере они всё равно есть).
//!
//! Нагрузочная проверка: F6, F7, F8, F9 просят сервер поставить
//! 1 000, 5 000, 10 000, 50 000 зомби вокруг игрока (см. `shared::zombie`).
//! Число зомби видно в замерах (F3).
//!
//! Ещё один пробный зомби стоит в 5 м от места появления и по очереди
//! показывает клипы: стоит, идёт, бежит. Он только у этого клиента.

use std::time::Duration;

use bevy::prelude::*;
use bevy::world_serialization::WorldInstanceReady;
use lightyear::prelude::{Client, MessageSender};
use shared::terrain::Terrain;
use shared::zombie::{SPAWN_COUNTS, SpawnZombies, Zombie, ZombieChannel};

use crate::net::GameState;

pub const ZOMBIE_MODEL: &str = "characters/zombies.glb";
/// Клипы в `zombies.glb`.
const CLIPS: [&str; 3] = ["idle", "walk", "run"];
/// Пробный зомби: какая модель и где стоит (X, Z).
const TEST_VARIANT: &str = "Zombie_Police_Male_01";
const TEST_POSITION: Vec2 = Vec2::new(0.0, -5.0);
/// Сколько секунд пробный зомби показывает каждый клип.
const TEST_CLIP_SECS: f32 = 4.0;
/// Клавиши нагрузочной проверки, по порядку [`SPAWN_COUNTS`].
const SPAWN_KEYS: [KeyCode; 4] = [KeyCode::F6, KeyCode::F7, KeyCode::F8, KeyCode::F9];

pub struct ZombiePlugin;

impl Plugin for ZombiePlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, load_gltf)
            .add_systems(
                Update,
                (
                    prepare_assets.run_if(not(resource_exists::<ZombieAssets>)),
                    (spawn_test_zombie.run_if(resource_exists::<Terrain>), add_models)
                        .run_if(resource_exists::<ZombieAssets>),
                    attach_animations.run_if(resource_exists::<ZombieAssets>),
                    cycle_test_clips.run_if(resource_exists::<ZombieAssets>),
                    request_zombies.run_if(in_state(GameState::InGame)),
                ),
            )
            .add_systems(OnEnter(GameState::Menu), despawn_test_zombie);
    }
}

#[derive(Resource)]
struct ZombieGltf(Handle<Gltf>);

/// Модели зомби (по сцене на каждого, по имени) и граф с клипами.
#[derive(Resource)]
struct ZombieAssets {
    scenes: Vec<(String, Handle<WorldAsset>)>,
    graph: Handle<AnimationGraph>,
    /// Узлы графа в порядке [`CLIPS`].
    clips: Vec<AnimationNodeIndex>,
}

/// Пробный зомби этого клиента.
#[derive(Component)]
struct TestZombie {
    clip: usize,
    timer: Timer,
}

/// Модель уже добавлена.
#[derive(Component)]
struct HasModel;

/// Висит на `AnimationPlayer` внутри модели пробного зомби.
#[derive(Component)]
struct TestAnimator;

fn model_exists() -> bool {
    let base = std::env::var_os("CARGO_MANIFEST_DIR")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::current_exe().ok()?.parent().map(Into::into))
        .unwrap_or_default();
    base.join(crate::assets_dir()).join(ZOMBIE_MODEL).exists()
}

fn load_gltf(mut commands: Commands, asset_server: Res<AssetServer>) {
    if model_exists() {
        commands.insert_resource(ZombieGltf(asset_server.load(ZOMBIE_MODEL)));
    } else {
        warn!("Нет {ZOMBIE_MODEL}, зомби не будет видно (см. tools/convert_synty_zombies.py).");
    }
}

fn prepare_assets(
    mut commands: Commands,
    handle: Option<Res<ZombieGltf>>,
    gltfs: Res<Assets<Gltf>>,
    mut graphs: ResMut<Assets<AnimationGraph>>,
) {
    let Some(gltf) = handle.and_then(|h| gltfs.get(&h.0)) else {
        return;
    };
    let mut scenes: Vec<(String, Handle<WorldAsset>)> = gltf
        .named_scenes
        .iter()
        .map(|(name, scene)| (name.to_string(), scene.clone()))
        .collect();
    scenes.sort_by(|a, b| a.0.cmp(&b.0));
    let mut clips = Vec::new();
    let mut graph = AnimationGraph::new();
    for name in CLIPS {
        match gltf.named_animations.get(name) {
            Some(clip) => clips.push(graph.add_clip(clip.clone(), 1.0, graph.root)),
            None => warn!("В {ZOMBIE_MODEL} нет клипа {name}"),
        }
    }
    info!("Зомби: моделей {}, клипов {}", scenes.len(), clips.len());
    commands.insert_resource(ZombieAssets {
        scenes,
        graph: graphs.add(graph),
        clips,
    });
}

fn spawn_test_zombie(
    mut commands: Commands,
    terrain: Res<Terrain>,
    existing: Query<(), With<TestZombie>>,
) {
    if !existing.is_empty() {
        return;
    }
    let y = terrain.height(TEST_POSITION.x, TEST_POSITION.y);
    // Модель смотрит в +Z, то есть в сторону места появления игрока.
    commands.spawn((
        Name::new("TestZombie"),
        TestZombie {
            clip: 0,
            timer: Timer::from_seconds(TEST_CLIP_SECS, TimerMode::Repeating),
        },
        Transform::from_xyz(TEST_POSITION.x, y, TEST_POSITION.y),
    ));
}

/// Новым зомби (с сервера и пробному) добавляем модель.
fn add_models(
    mut commands: Commands,
    assets: Res<ZombieAssets>,
    zombies: Query<(Entity, Option<&Zombie>), (Or<(With<Zombie>, With<TestZombie>)>, Without<HasModel>)>,
) {
    if assets.scenes.is_empty() {
        return;
    }
    for (entity, zombie) in &zombies {
        let (scene, transform) = match zombie {
            Some(z) => (
                &assets.scenes[z.variant as usize % assets.scenes.len()].1,
                Some(
                    Transform::from_translation(z.position)
                        .with_rotation(Quat::from_rotation_y(z.yaw)),
                ),
            ),
            None => (
                &assets
                    .scenes
                    .iter()
                    .find(|(name, _)| name == TEST_VARIANT)
                    .unwrap_or(&assets.scenes[0])
                    .1,
                None,
            ),
        };
        let mut e = commands.entity(entity);
        e.insert((HasModel, WorldAssetRoot(scene.clone())));
        if let Some(t) = transform {
            e.insert(t);
        }
        if zombie.is_none() {
            e.observe(mark_test_animator);
        }
    }
}

/// Пробному зомби помечаем `AnimationPlayer`, чтобы переключать его клипы.
fn mark_test_animator(
    trigger: On<WorldInstanceReady>,
    children: Query<&Children>,
    players: Query<(), With<AnimationPlayer>>,
    mut commands: Commands,
) {
    for entity in children.iter_descendants(trigger.entity) {
        if players.contains(entity) {
            commands.entity(entity).insert(TestAnimator);
        }
    }
}

/// Каждой модели подключаем граф и включаем `idle`, с разного места клипа,
/// чтобы толпа не дышала в такт.
fn attach_animations(
    mut commands: Commands,
    assets: Res<ZombieAssets>,
    mut players: Query<(Entity, &mut AnimationPlayer), Added<AnimationPlayer>>,
    parents: Query<&ChildOf>,
    zombies: Query<(), Or<(With<Zombie>, With<TestZombie>)>>,
) {
    let Some(&idle) = assets.clips.first() else {
        return;
    };
    for (entity, mut player) in &mut players {
        if !parents.iter_ancestors(entity).any(|a| zombies.contains(a)) {
            continue;
        }
        let offset = (entity.index_u32() % 97) as f32 * 0.1;
        player.play(idle).repeat().seek_to(offset);
        commands.entity(entity).insert((
            AnimationGraphHandle(assets.graph.clone()),
            AnimationTransitions::new(),
        ));
    }
}

/// Пробный зомби по очереди: стоит, идёт, бежит.
fn cycle_test_clips(
    time: Res<Time>,
    assets: Res<ZombieAssets>,
    mut tests: Query<&mut TestZombie>,
    mut animators: Query<(&mut AnimationPlayer, &mut AnimationTransitions), With<TestAnimator>>,
) {
    let Ok(mut test) = tests.single_mut() else {
        return;
    };
    if assets.clips.is_empty() || !test.timer.tick(time.delta()).just_finished() {
        return;
    }
    test.clip = (test.clip + 1) % assets.clips.len();
    for (mut player, mut transitions) in &mut animators {
        transitions
            .play(&mut player, assets.clips[test.clip], Duration::from_millis(300))
            .repeat();
    }
}

/// F6–F9: попросить сервер поставить 1 000 / 5 000 / 10 000 / 50 000 зомби.
fn request_zombies(
    keys: Res<ButtonInput<KeyCode>>,
    mut senders: Query<&mut MessageSender<SpawnZombies>, With<Client>>,
) {
    for (key, count) in SPAWN_KEYS.iter().zip(SPAWN_COUNTS) {
        if keys.just_pressed(*key) {
            info!("Прошу у сервера зомби: {count}");
            for mut sender in &mut senders {
                sender.send::<ZombieChannel>(SpawnZombies { count });
            }
        }
    }
}

fn despawn_test_zombie(mut commands: Commands, zombies: Query<Entity, With<TestZombie>>) {
    for entity in &zombies {
        commands.entity(entity).despawn();
    }
}
