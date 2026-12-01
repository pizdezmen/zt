//! Зомби на экране: модели и анимации.
//!
//! Модели и клипы лежат в `zombies.glb` (собирается локально из набора Synty
//! POLYGON City Zombies, см. `tools/convert_synty_zombies.py`, в репозиторий
//! его не кладём). В glb каждый зомби своей сценой, все на одном скелете,
//! клипы `idle`, `walk`, `run`, `attack` перенесены на этот скелет с Mixamo
//! (`attack` = удар рукой игрока). В старом glb без `attack` бьющий зомби
//! просто стоит.
//! Нет файла — зомби не видно (на сервере они всё равно есть).
//!
//! Нагрузочная проверка (F6–F9, всего зомби на карте) живёт в меню
//! разработчика (`dev_menu.rs`). Число зомби видно в замерах (F3).
//!
//! Ещё один пробный зомби стоит в 5 м от места появления и по очереди
//! показывает клипы: стоит, идёт, бежит. Он только у этого клиента.
//!
//! Зомби с сервера берут клип по тому, что делают (стоит, идёт, бежит,
//! см. [`Zombie`]), скорость клипа подстраивается под скорость тела, как у
//! игрока. Ноги встают на землю IK (см. `foot_ik.rs`), у всех зомби, и у
//! пробного тоже. Падающий зомби показывает `idle`: клипа падения у зомби нет.
//!
//! Убитый зомби (труп, см. `zombie_net.rs`) пока без клипа смерти: анимация
//! замирает, и тело заваливается на спину.
//!
//! Анимация по расстоянию ([`ZombieAnimLod`]): кости считаются только у
//! зомби, которых видно на экране; ближние каждый кадр, дальние реже
//! (раз в 2–4 кадра, вразнобой), пропущенное время догоняется. IK ног
//! только у ближних (см. [`IK_DISTANCE`]) и только в кадр, когда кости
//! посчитаны. Невидимые зомби замирают в последней позе.


mod bake;
pub mod far;

use std::time::Duration;

use bevy::mesh::skinning::SkinnedMesh;
use bevy::prelude::*;
use bevy::world_serialization::WorldInstanceReady;
use shared::terrain::{Plan, Terrain};
use shared::{Gait, MoveDir, Stance, move_speed};
use shared::zombie::Zombie;

use crate::camera::GameCamera;
use crate::foot_ik::{FootIkRig, IkLod, Skeleton};
use crate::net::GameState;
use crate::zombie_net::Corpse;

pub const ZOMBIE_MODEL: &str = "characters/zombies.glb";
/// Клипы в `zombies.glb`.
const CLIPS: [&str; 4] = ["idle", "walk", "run", "attack"];
/// Пробный зомби: какая модель и где стоит (X, Z) от места появления игрока.
const TEST_VARIANT: &str = "Zombie_Police_Male_01";
const TEST_POSITION: Vec2 = Vec2::new(0.0, -5.0);
/// Сколько секунд пробный зомби показывает каждый клип.
const TEST_CLIP_SECS: f32 = 4.0;

pub struct ZombiePlugin;

impl Plugin for ZombiePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<ZombieAnimLod>()
            .add_plugins((bake::plugin, far::plugin))
            .add_systems(Startup, load_gltf)
            .add_systems(
                Update,
                (
                    prepare_assets.run_if(not(resource_exists::<ZombieAssets>)),
                    (
                        spawn_test_zombie.run_if(resource_exists::<Terrain>).run_if(resource_exists::<Plan>),
                        add_models,
                    )
                        .run_if(resource_exists::<ZombieAssets>),
                    attach_animations.run_if(resource_exists::<ZombieAssets>),
                    cycle_test_clips.run_if(resource_exists::<ZombieAssets>),
                    (drive_animations, lod_animations)
                        .chain()
                        .run_if(resource_exists::<ZombieAssets>),
                    fall_corpses,
                ),
            )
            .add_systems(OnEnter(GameState::Menu), despawn_test_zombie);
    }
}

#[derive(Resource)]
struct ZombieGltf(Handle<Gltf>);

/// Модели зомби (по сцене на каждого, по имени) и граф с клипами.
#[derive(Resource)]
pub(crate) struct ZombieAssets {
    /// По имени, по порядку имён: номер модели зомби = место в этом списке
    /// (по модулю длины).
    pub(crate) scenes: Vec<(String, Handle<WorldAsset>)>,
    pub(crate) graph: Handle<AnimationGraph>,
    /// Пустой граф: с ним Bevy не считает кости зомби (кадр пропущен).
    frozen: Handle<AnimationGraph>,
    /// Узлы графа, какие нашлись, в порядке [`CLIPS`].
    pub(crate) clips: Vec<AnimationNodeIndex>,
    /// Узел каждого клипа из [`CLIPS`] по его номеру (`None` = клипа нет).
    pub(crate) by_clip: [Option<AnimationNodeIndex>; CLIPS.len()],
}

/// Номера клипов в [`CLIPS`].
pub(super) const IDLE: usize = 0;
pub(super) const WALK: usize = 1;
pub(super) const RUN: usize = 2;
const ATTACK: usize = 3;

/// Имя дочерней сущности с моделью зомби.
pub(crate) const MODEL_NAME: &str = "ZombieModel";

/// Висит на `AnimationPlayer` модели зомби с сервера.
#[derive(Component)]
struct ZombieAnimator {
    /// Сущность с [`Zombie`].
    owner: Entity,
    /// Какой клип играет (номер в [`CLIPS`]).
    clip: usize,
    /// Меши модели: по ним видно, на экране ли зомби.
    meshes: Vec<Entity>,
    /// Сколько секунд анимация стоит (пропущенные кадры), догоняем при
    /// следующем расчёте.
    skipped: f32,
}

/// Анимация зомби по расстоянию и видимости. `enabled: false` = все зомби
/// каждый кадр, как раньше (для замера).
#[derive(Resource, Debug)]
pub struct ZombieAnimLod {
    pub enabled: bool,
    /// Дальние зомби простой моделью без скелета (см. `zombie_far.rs`).
    pub far_models: bool,
}

impl Default for ZombieAnimLod {
    fn default() -> Self {
        Self { enabled: true, far_models: true }
    }
}

/// Ближе этого (м) кости зомби считаются каждый кадр.
const EVERY_FRAME: f32 = 30.0;
/// До этого через кадр, дальше раз в 3 кадра.
const EVERY_2ND: f32 = 60.0;
/// Дальше этого раз в 4 кадра.
const EVERY_4TH: f32 = 120.0;
/// Ближе этого (м) у зомби IK ног. Меньше [`EVERY_FRAME`], чтобы IK
/// успевал плавно выключиться, пока кости ещё считаются каждый кадр.
pub const IK_DISTANCE: f32 = 25.0;


/// Раз во сколько кадров считать кости зомби на таком расстоянии.
fn update_period(distance: f32) -> u32 {
    if distance < EVERY_FRAME {
        1
    } else if distance < EVERY_2ND {
        2
    } else if distance < EVERY_4TH {
        3
    } else {
        4
    }
}

/// Пробный зомби этого клиента.
#[derive(Component)]
struct TestZombie {
    clip: usize,
    timer: Timer,
}

/// Модель уже добавлена.
#[derive(Component)]
pub(crate) struct HasModel;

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
    let mut by_clip = [None; CLIPS.len()];
    let mut graph = AnimationGraph::new();
    for (i, name) in CLIPS.iter().enumerate() {
        match gltf.named_animations.get(*name) {
            Some(clip) => {
                let node = graph.add_clip(clip.clone(), 1.0, graph.root);
                clips.push(node);
                by_clip[i] = Some(node);
            }
            None => warn!("В {ZOMBIE_MODEL} нет клипа {name}"),
        }
    }
    info!("Зомби: моделей {}, клипов {}", scenes.len(), clips.len());
    commands.insert_resource(ZombieAssets {
        scenes,
        graph: graphs.add(graph),
        frozen: graphs.add(AnimationGraph::new()),
        clips,
        by_clip,
    });
}

fn spawn_test_zombie(
    mut commands: Commands,
    terrain: Res<Terrain>,
    plan: Res<Plan>,
    existing: Query<(), With<TestZombie>>,
) {
    if !existing.is_empty() {
        return;
    }
    let at = Vec2::new(plan.spawn.0, plan.spawn.1) + TEST_POSITION;
    let y = terrain.height(at.x, at.y);
    // Модель смотрит в +Z, то есть в сторону места появления игрока.
    commands.spawn((
        Name::new("TestZombie"),
        TestZombie {
            clip: 0,
            timer: Timer::from_seconds(TEST_CLIP_SECS, TimerMode::Repeating),
        },
        // Только картинка: на сервере его нет, поэтому и толкать он не
        // должен (иначе свой персонаж у клиента упирался бы в него, а на
        // сервере нет, и его бы дёргало назад).
        Transform::from_xyz(at.x, y, at.y),
    ));
}

/// Новым зомби (с сервера и пробному) добавляем модель: дочернюю сущность,
/// чтобы IK мог опускать её вместе с тазом.
fn add_models(
    mut commands: Commands,
    assets: Res<ZombieAssets>,
    zombies: Query<
        (Entity, Option<&Zombie>),
        (Or<(With<far::WantsFull>, With<TestZombie>)>, Without<HasModel>),
    >,
) {
    if assets.scenes.is_empty() {
        return;
    }
    for (entity, zombie) in &zombies {
        let scene = match zombie {
            Some(z) => &assets.scenes[z.variant as usize % assets.scenes.len()].1,
            None => {
                &assets
                    .scenes
                    .iter()
                    .find(|(name, _)| name == TEST_VARIANT)
                    .unwrap_or(&assets.scenes[0])
                    .1
            }
        };
        let mut e = commands.entity(entity);
        e.remove::<far::WantsFull>();
        e.insert((
            HasModel,
            IkLod::default(),
            Visibility::default(),
            FootIkRig {
                model: MODEL_NAME,
                skeleton: Skeleton::Synty,
            },
        ));
        if let Some(z) = zombie {
            e.insert(view_transform(z));
        }
        let test = zombie.is_none();
        e.with_children(|parent| {
            let mut model = parent.spawn((
                Name::new(MODEL_NAME),
                WorldAssetRoot(scene.clone()),
                Transform::default(),
            ));
            if test {
                model.observe(mark_test_animator);
            }
        });
    }
}

/// Где и как повёрнут зомби (модель смотрит в +Z).
pub(crate) fn view_transform(z: &Zombie) -> Transform {
    Transform::from_translation(z.position).with_rotation(Quat::from_rotation_y(z.yaw))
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
    zombies: Query<Has<Zombie>, Or<(With<Zombie>, With<TestZombie>)>>,
    descendants: Query<&Children>,
    skinned: Query<(), With<SkinnedMesh>>,
) {
    let Some(&idle) = assets.clips.first() else {
        return;
    };
    for (entity, mut player) in &mut players {
        let Some((owner, from_server)) = parents
            .iter_ancestors(entity)
            .find_map(|a| zombies.get(a).ok().map(|s| (a, s)))
        else {
            continue;
        };
        let offset = (entity.index_u32() % 97) as f32 * 0.1;
        let mut transitions = AnimationTransitions::new();
        transitions.play(&mut player, idle, Duration::ZERO).repeat().seek_to(offset);
        let mut e = commands.entity(entity);
        e.insert((AnimationGraphHandle(assets.graph.clone()), transitions));
        if from_server {
            let meshes = descendants
                .iter_descendants(owner)
                .filter(|d| skinned.contains(*d))
                .collect();
            e.insert(ZombieAnimator {
                owner,
                clip: IDLE,
                meshes,
                skipped: 0.0,
            });
        }
    }
}

/// Зомби с сервера: клип по тому, что он делает, скорость клипа по скорости
/// тела, чтобы ноги не скользили.
fn drive_animations(
    assets: Res<ZombieAssets>,
    zombies: Query<&Zombie, Without<Corpse>>,
    mut animators: Query<(&mut ZombieAnimator, &mut AnimationPlayer, &mut AnimationTransitions)>,
) {
    for (mut animator, mut player, mut transitions) in &mut animators {
        let Ok(zombie) = zombies.get(animator.owner) else {
            continue;
        };
        let (mut clip, rate) = clip_and_rate(zombie);
        // Удар: клип с начала, один раз (между ударами зомби стоит, так что
        // следующий удар снова начнётся с начала).
        if zombie.attacking && assets.by_clip[ATTACK].is_some() {
            clip = ATTACK;
        }
        let Some(node) = assets.by_clip[clip] else {
            continue;
        };
        if clip != animator.clip {
            let active = transitions.play(&mut player, node, Duration::from_millis(150));
            if clip == ATTACK {
                active.replay();
            } else {
                active.repeat();
            }
            animator.clip = clip;
        }
        if clip == ATTACK {
            continue;
        }
        if let Some(active) = player.animation_mut(node) {
            active.set_speed(rate);
        }
    }
}

/// Клип по тому, что зомби делает (`IDLE`, `WALK`, `RUN`, без удара), и
/// скорость клипа по скорости тела, чтобы ноги не скользили. Общее у полной
/// и простой модели.
pub(super) fn clip_and_rate(zombie: &Zombie) -> (usize, f32) {
    match zombie.gait.filter(|_| !zombie.airborne) {
        None => (IDLE, 1.0),
        Some(gait) => {
            // Бег и спринт на одном клипе бега. Клипы зомби перенесены с
            // клипов игрока, скорость шага у них та же.
            let (clip, gait) = match gait {
                Gait::Walk => (WALK, Gait::Walk),
                Gait::Run | Gait::Sprint => (RUN, Gait::Run),
            };
            let nominal = move_speed(Stance::Standing, gait, MoveDir::Forward);
            (clip, (zombie.speed / nominal).clamp(0.5, 1.4))
        }
    }
}

/// Какие зомби считают кости в этом кадре: только видимые, дальние реже.
/// В пропущенный кадр подставляем пустой граф (Bevy тогда не трогает их
/// кости), в кадр расчёта догоняем пропущенное время.
fn lod_animations(
    time: Res<Time>,
    mut frame: Local<u32>,
    lod: Res<ZombieAnimLod>,
    assets: Res<ZombieAssets>,
    cameras: Query<&GlobalTransform, With<GameCamera>>,
    roots: Query<&GlobalTransform>,
    visibility: Query<&ViewVisibility>,
    mut animators: Query<(
        Entity,
        &mut ZombieAnimator,
        &mut AnimationPlayer,
        &mut AnimationGraphHandle,
    )>,
    mut lods: Query<&mut IkLod>,
) {
    *frame = frame.wrapping_add(1);
    let dt = time.delta_secs();
    let eye = cameras.iter().next().map(|c| c.translation());
    for (entity, mut animator, mut player, mut graph) in &mut animators {
        let distance = match (eye, roots.get(animator.owner)) {
            (Some(eye), Ok(root)) => eye.distance(root.translation()),
            _ => 0.0,
        };
        let on_screen = animator.meshes.is_empty()
            || animator
                .meshes
                .iter()
                .any(|m| visibility.get(*m).is_ok_and(|v| v.get()));
        let animate = !lod.enabled
            || (on_screen
                && (*frame).wrapping_add(entity.index_u32()) % update_period(distance) == 0);
        if animate {
            if graph.0 != assets.graph {
                graph.0 = assets.graph.clone();
            }
            // Догоняем время, которое анимация стояла (клип сам
            // заворачивается по длине при следующем шаге).
            let skipped = core::mem::take(&mut animator.skipped);
            if skipped > 0.0 {
                for (_, active) in player.playing_animations_mut() {
                    if !active.is_paused() {
                        let t = active.seek_time() + skipped * active.speed();
                        active.seek_to(t);
                    }
                }
            }
        } else {
            if graph.0 != assets.frozen {
                graph.0 = assets.frozen.clone();
            }
            animator.skipped += dt;
        }
        if let Ok(mut zombie_lod) = lods.get_mut(animator.owner) {
            let wanted = IkLod {
                animated: animate,
                ik: !lod.enabled || distance < IK_DISTANCE,
            };
            if zombie_lod.animated != wanted.animated || zombie_lod.ik != wanted.ik {
                *zombie_lod = wanted;
            }
        }
    }
}

/// Сколько секунд труп заваливается.
const FALL_SECS: f32 = 0.6;

/// Труп: анимация замирает, ноги больше не ставятся IK, тело
/// заваливается назад вокруг ступней.
fn fall_corpses(
    new: Query<Entity, Added<Corpse>>,
    mut corpses: Query<(&Corpse, &Zombie, &mut Transform)>,
    mut animators: Query<(&ZombieAnimator, &mut AnimationPlayer)>,
    mut commands: Commands,
) {
    for entity in &new {
        commands.entity(entity).remove::<FootIkRig>();
    }
    if !new.is_empty() {
        for (animator, mut player) in &mut animators {
            if new.contains(animator.owner) {
                player.pause_all();
            }
        }
    }
    for (corpse, zombie, mut transform) in &mut corpses {
        if corpse.age > FALL_SECS + 0.1 {
            continue;
        }
        let k = (corpse.age / FALL_SECS).min(1.0);
        // Быстрее к концу, как падение.
        let angle = k * k * core::f32::consts::FRAC_PI_2;
        transform.rotation = Quat::from_rotation_y(zombie.yaw) * Quat::from_rotation_x(-angle);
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
fn despawn_test_zombie(mut commands: Commands, zombies: Query<Entity, With<TestZombie>>) {
    for entity in &zombies {
        commands.entity(entity).despawn();
    }
}

#[cfg(test)]
mod bench;
