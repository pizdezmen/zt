//! Анимации персонажа: по `MotionState` выбираем клип и плавно переключаемся.
//!
//! Все клипы лежат в одном `player.glb` и называются по исходным FBX:
//! "Crouched Walking.fbx" -> "crouched_walking" (см. tools/convert_mixamo.py).

use std::time::Duration;

use bevy::{animation::RepeatAnimation, platform::collections::HashMap, prelude::*};
use shared::seat::Seated;
use shared::{Action, Gait, MotionState, MoveDir, Player, Stance, move_speed};

use crate::player::PLAYER_MODEL;

pub struct PlayerAnimationPlugin;

impl Plugin for PlayerAnimationPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, load_gltf).add_systems(
            Update,
            (
                build_graph.run_if(not(resource_exists::<PlayerAnimations>)),
                (attach_animator, drive_animations)
                    .chain()
                    .run_if(resource_exists::<PlayerAnimations>),
            ),
        );
    }
}

#[derive(Resource)]
struct PlayerGltf(Handle<Gltf>);

/// Граф анимаций игрока и номер узла для каждого клипа по имени.
#[derive(Resource)]
pub struct PlayerAnimations {
    graph: Handle<AnimationGraph>,
    nodes: HashMap<String, AnimationNodeIndex>,
}

/// Висит на сущности с `AnimationPlayer` внутри модели.
#[derive(Component)]
struct Animator {
    /// Сущность `Player`, которой принадлежит модель.
    owner: Entity,
    current: Option<Choice>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct Choice {
    clip: &'static str,
    looped: bool,
    /// Обычная скорость движения для этого клипа (м/с), 0 = не подстраивать.
    nominal_speed: f32,
    reversed: bool,
    seq: u32,
}

fn load_gltf(mut commands: Commands, asset_server: Res<AssetServer>) {
    commands.insert_resource(PlayerGltf(asset_server.load(PLAYER_MODEL)));
}

fn build_graph(
    mut commands: Commands,
    handle: Res<PlayerGltf>,
    gltfs: Res<Assets<Gltf>>,
    mut graphs: ResMut<Assets<AnimationGraph>>,
) {
    let Some(gltf) = gltfs.get(&handle.0) else {
        return;
    };
    let mut names: Vec<_> = gltf.named_animations.keys().cloned().collect();
    names.sort();
    let (graph, indices) =
        AnimationGraph::from_clips(names.iter().map(|name| gltf.named_animations[name].clone()));
    let nodes = names
        .iter()
        .map(|name| name.to_string())
        .zip(indices)
        .collect::<HashMap<_, _>>();
    info!("Загружено анимаций: {}", nodes.len());
    commands.insert_resource(PlayerAnimations {
        graph: graphs.add(graph),
        nodes,
    });
}

/// Когда модель появилась, находим её `AnimationPlayer` и подключаем граф.
fn attach_animator(
    mut commands: Commands,
    animations: Res<PlayerAnimations>,
    new_players: Query<Entity, (With<AnimationPlayer>, Without<Animator>)>,
    parents: Query<&ChildOf>,
    owners: Query<(), With<Player>>,
) {
    for entity in &new_players {
        let Some(owner) = parents
            .iter_ancestors(entity)
            .find(|ancestor| owners.contains(*ancestor))
        else {
            continue;
        };
        commands.entity(entity).insert((
            AnimationGraphHandle(animations.graph.clone()),
            AnimationTransitions::new(),
            Animator {
                owner,
                current: None,
            },
        ));
    }
}

fn drive_animations(
    animations: Res<PlayerAnimations>,
    states: Query<(&MotionState, Has<Seated>)>,
    mut animators: Query<(
        &mut Animator,
        &mut AnimationPlayer,
        &mut AnimationTransitions,
    )>,
    mut warned: Local<bevy::platform::collections::HashSet<&'static str>>,
) {
    for (mut animator, mut player, mut transitions) in &mut animators {
        let Ok((state, seated)) = states.get(animator.owner) else {
            continue;
        };
        let choice = if seated {
            // В машине сидит (и водитель, и пассажиры).
            Choice {
                clip: "driving",
                looped: true,
                nominal_speed: 0.0,
                reversed: false,
                seq: 0,
            }
        } else {
            choose(state)
        };

        let changed = animator.current.is_none_or(|current| {
            current.clip != choice.clip
                || current.reversed != choice.reversed
                || (!choice.looped && current.seq != choice.seq)
        });

        if changed {
            let Some(&node) = animations.nodes.get(choice.clip) else {
                if warned.insert(choice.clip) {
                    warn!("Нет анимации «{}» в {}", choice.clip, PLAYER_MODEL);
                }
                continue;
            };
            let fade = if choice.looped { 0.25 } else { 0.15 };
            let active = transitions.play(&mut player, node, Duration::from_secs_f32(fade));
            if choice.looped {
                active.repeat();
            } else {
                active.set_repeat(RepeatAnimation::Never).replay();
            }
            animator.current = Some(choice);
        }

        // Скорость клипа подстраиваем под реальную скорость, чтобы ноги не скользили.
        let mut rate = 1.0;
        if choice.nominal_speed > 0.0 {
            rate = (state.speed / choice.nominal_speed).clamp(0.5, 1.4);
        }
        if choice.reversed {
            rate = -rate;
        }
        if let Some(node) = transitions.get_main_animation()
            && let Some(active) = player.animation_mut(node)
        {
            active.set_speed(rate);
        }
    }
}

fn choose(state: &MotionState) -> Choice {
    let mut choice = Choice {
        clip: "breathing_idle",
        looped: true,
        nominal_speed: 0.0,
        reversed: false,
        seq: 0,
    };

    if let Some(active) = state.action {
        choice.clip = match active.action {
            Action::Jump => "jumping",
            Action::RunningJump => "running_jump",
            Action::Roll => "sprinting_forward_roll",
            Action::Slide => "running_slide",
            Action::Punch => "punching",
            Action::Kick => "kicking",
            Action::Throw => "throw",
            Action::Wave => "waving",
            Action::ThumbsUp => "standing_thumbs_up",
            Action::Point => "pointing",
            Action::Drink => "drinking",
            // Клипов ударов оружием нет: тело как при ударе рукой, правую
            // руку с оружием ведёт код (`weapon::melee`).
            Action::Swing | Action::Chop | Action::Stab => "punching",
        };
        choice.looped = false;
        choice.seq = active.seq;
        return choice;
    }

    // Падаем не в прыжке (сошли с обрыва и т.п.). Короткие подлёты на кочках
    // не считаем, чтобы анимация не дёргалась.
    if state.air_time > 0.25 {
        choice.clip = "falling_idle";
        return choice;
    }

    let Some((gait, dir)) = state.moving else {
        choice.clip = match state.stance {
            Stance::Standing => "breathing_idle",
            Stance::Crouching => "crouching_idle",
            Stance::Prone => "prone_idle",
        };
        return choice;
    };

    use MoveDir::*;
    choice.clip = match (state.stance, gait, dir) {
        (Stance::Prone, _, _) => "crawling",
        (Stance::Crouching, _, Forward) => "crouched_walking",
        (Stance::Crouching, _, Backward) => {
            choice.reversed = true;
            "crouched_walking"
        }
        (Stance::Crouching, _, Left) => "crouched_sneaking_left",
        (Stance::Crouching, _, Right) => "crouched_sneaking_right",
        (Stance::Standing, Gait::Sprint, _) => "fast_run",
        (Stance::Standing, Gait::Walk, Forward) => "walking",
        (Stance::Standing, Gait::Walk, Backward) => "walking_backwards",
        (Stance::Standing, Gait::Walk, Left) => "left_strafe_walking",
        (Stance::Standing, Gait::Walk, Right) => "right_strafe_walking",
        (Stance::Standing, Gait::Run, Forward) => "running",
        (Stance::Standing, Gait::Run, Backward) => "running_backward",
        (Stance::Standing, Gait::Run, Left) => "left_strafe",
        (Stance::Standing, Gait::Run, Right) => "right_strafe",
    };
    choice.nominal_speed = move_speed(state.stance, gait, dir);
    choice
}
