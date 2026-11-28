//! Движение персонажа игрока.
//!
//! Позиция персонажа на карте двумерная (X, Z). Высота берётся из рельефа
//! ([`Terrain::height`](crate::terrain::Terrain)), прыжок и кувырок «рисует» анимация.
//! Все скорости и длительности в одном месте, чтобы их было легко подкручивать.

use bevy::prelude::*;
use lightyear::prelude::Interpolated;
use lightyear::prelude::input::native::ActionState;
use serde::{Deserialize, Serialize};

use crate::input::{HandledPresses, PlayerInput};
use crate::terrain::Terrain;

/// Как быстро набирается и сбрасывается скорость (чем больше, тем резче).
const ACCELERATION: f32 = 12.0;
/// Скорость поворота корпуса, рад/с.
const TURN_RATE: f32 = 12.0;
const TURN_RATE_PRONE: f32 = 3.0;

/// Поза персонажа.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Reflect, Serialize, Deserialize)]
pub enum Stance {
    #[default]
    Standing,
    Crouching,
    Prone,
}

/// Темп ходьбы.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Reflect, Serialize, Deserialize)]
pub enum Gait {
    Walk,
    Run,
    Sprint,
}

/// Куда идёт персонаж относительно того, куда он смотрит.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Reflect, Serialize, Deserialize)]
pub enum MoveDir {
    Forward,
    Backward,
    Left,
    Right,
}

/// Разовые действия: прыжок, кувырок, удары, жесты.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Reflect, Serialize, Deserialize)]
pub enum Action {
    Jump,
    RunningJump,
    Roll,
    Slide,
    Punch,
    Kick,
    Throw,
    Wave,
    ThumbsUp,
    Point,
    Drink,
}

impl Action {
    /// Длительность в секундах (по длине клипа с Mixamo, 30 кадров/с).
    pub fn duration(self) -> f32 {
        let frames = match self {
            Action::Jump => 58.0,
            Action::RunningJump => 28.0,
            Action::Roll => 36.0,
            Action::Slide => 47.0,
            Action::Punch => 31.0,
            Action::Kick => 66.0,
            Action::Throw => 67.0,
            Action::Wave => 143.0,
            Action::ThumbsUp => 126.0,
            Action::Point => 84.0,
            Action::Drink => 267.0,
        };
        frames / 30.0
    }

    /// Скорость вперёд во время действия, м/с. 0 = стоит на месте.
    pub fn forward_speed(self) -> f32 {
        match self {
            Action::RunningJump => 4.5,
            Action::Roll => 4.0,
            Action::Slide => 4.5,
            _ => 0.0,
        }
    }

    /// Жесты прерываются, если игрок пошёл.
    pub fn cancel_on_move(self) -> bool {
        matches!(
            self,
            Action::Wave | Action::ThumbsUp | Action::Point | Action::Drink
        )
    }
}

#[derive(Clone, Copy, PartialEq, Debug, Reflect, Serialize, Deserialize)]
pub struct ActiveAction {
    pub action: Action,
    pub elapsed: f32,
    /// Растёт с каждым новым действием: по нему клиент понимает,
    /// что тот же удар надо проиграть ещё раз.
    pub seq: u32,
}

/// Состояние движения, по нему клиент выбирает анимацию.
#[derive(Component, Default, Debug, Clone, PartialEq, Reflect, Serialize, Deserialize)]
pub struct MotionState {
    pub stance: Stance,
    /// `None`, если стоит.
    pub moving: Option<(Gait, MoveDir)>,
    pub action: Option<ActiveAction>,
    pub action_seq: u32,
    /// Текущая скорость, м/с.
    pub speed: f32,
}

/// Куда смотрит персонаж, единичный вектор в мире (X, Z).
#[derive(Component, Debug, Clone, Copy, PartialEq, Reflect, Serialize, Deserialize)]
pub struct Facing(pub Vec2);

impl Default for Facing {
    fn default() -> Self {
        Self(Vec2::new(0.0, 1.0))
    }
}

#[derive(Component, Default, Debug, Clone, Copy, PartialEq, Reflect, Serialize, Deserialize)]
pub struct Velocity(pub Vec2);

/// Позиция в симуляции, мир (X, Z). `Transform` из неё выставляет клиент
/// (с интерполяцией между тиками) или сервер.
#[derive(Component, Default, Debug, Clone, Copy, PartialEq, Reflect, Serialize, Deserialize)]
pub struct SimPosition(pub Vec2);

/// Позиция и взгляд на прошлом тике, для плавной интерполяции на клиенте.
/// По сети не передаётся: каждый тик (и при откате тоже) пишется заново.
#[derive(Component, Default, Debug, Clone, Copy, Reflect)]
pub struct PreviousSim {
    pub position: Vec2,
    pub facing: Vec2,
}

/// Персонаж игрока. Создаёт его сервер, клиентам он приходит по сети.
#[derive(Component, Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
#[require(
    MotionState,
    Facing,
    Velocity,
    SimPosition,
    PreviousSim,
    HandledPresses
)]
pub struct Player;

/// Скорость по позе, темпу и направлению, м/с.
/// Подобрана под клипы Mixamo, чтобы ноги не скользили.
pub fn move_speed(stance: Stance, gait: Gait, dir: MoveDir) -> f32 {
    use MoveDir::*;
    match (stance, gait) {
        (Stance::Prone, _) => 0.5,
        (Stance::Crouching, _) => match dir {
            Forward => 1.35,
            Backward => 1.1,
            Left | Right => 1.0,
        },
        (Stance::Standing, Gait::Walk) => match dir {
            Forward => 1.5,
            Backward => 1.2,
            Left | Right => 1.3,
        },
        (Stance::Standing, Gait::Run) => match dir {
            Forward => 3.6,
            Backward => 3.0,
            Left | Right => 3.2,
        },
        (Stance::Standing, Gait::Sprint) => 6.0,
    }
}

/// Поворачивает единичный вектор `from` к `to` не больше чем на `max_angle`.
fn turn_towards(from: Vec2, to: Vec2, max_angle: f32) -> Vec2 {
    let angle = from.angle_to(to);
    if angle.abs() <= max_angle {
        to
    } else {
        Vec2::from_angle(max_angle * angle.signum()).rotate(from)
    }
}

/// Направление движения относительно взгляда.
fn local_dir(facing: Vec2, move_dir: Vec2) -> MoveDir {
    // Правая сторона персонажа, если он смотрит в `facing` (Y вверх, взгляд в -Z).
    let right = Vec2::new(-facing.y, facing.x);
    let fwd = move_dir.dot(facing);
    let side = move_dir.dot(right);
    if fwd.abs() >= side.abs() * 0.8 {
        if fwd >= 0.0 {
            MoveDir::Forward
        } else {
            MoveDir::Backward
        }
    } else if side > 0.0 {
        MoveDir::Right
    } else {
        MoveDir::Left
    }
}

/// Один тик симуляции для всех персонажей, которых считает этот процесс:
/// на сервере для всех, на клиенте только для своего (предсказание).
/// Чужих персонажей клиент не считает, они приходят с сервера (`Interpolated`).
///
/// Ввод только читается. При откате lightyear прогоняет тики заново с тем же
/// вводом, и результат получается тот же.
pub fn simulate_players(
    time: Res<Time>,
    terrain: Option<Res<Terrain>>,
    mut players: Query<
        (
            &ActionState<PlayerInput>,
            &mut MotionState,
            &mut Facing,
            &mut Velocity,
            &mut SimPosition,
            &mut PreviousSim,
            &mut HandledPresses,
        ),
        (With<Player>, Without<Interpolated>),
    >,
) {
    let dt = time.delta_secs();
    for (input, mut state, mut facing, mut velocity, mut position, mut previous, mut handled) in
        &mut players
    {
        let input = &input.0;
        *previous = PreviousSim {
            position: position.0,
            facing: facing.0,
        };
        let fresh = handled.take_new(input.presses);
        let move_dir = input.move_dir.clamp_length_max(1.0);
        let has_move = move_dir.length_squared() > 0.01;
        let sprinting =
            has_move && input.sprint && state.stance == Stance::Standing && state.action.is_none();

        // --- Позы ---
        if fresh.crouch && state.action.is_none() {
            if sprinting {
                start_action(&mut state, &mut facing, Action::Slide, move_dir);
            } else {
                state.stance = match state.stance {
                    Stance::Crouching => Stance::Standing,
                    _ => Stance::Crouching,
                };
            }
        }
        if fresh.prone && state.action.is_none() {
            state.stance = match state.stance {
                Stance::Prone => Stance::Standing,
                _ => Stance::Prone,
            };
        }

        // --- Разовые действия ---
        if let Some(action) = fresh.action {
            let can_start = state.action.is_none_or(|a| a.action.cancel_on_move());
            if can_start {
                let action = match action {
                    Action::Jump if state.speed > 2.0 => Action::RunningJump,
                    other => other,
                };
                match action {
                    // Кувырок можно из любой позы, он ставит на ноги.
                    Action::Roll => {
                        state.stance = Stance::Standing;
                        start_action(&mut state, &mut facing, action, move_dir);
                    }
                    _ if state.stance == Stance::Standing => {
                        start_action(&mut state, &mut facing, action, move_dir);
                    }
                    _ => {}
                }
            }
        }

        if let Some(active) = &mut state.action {
            active.elapsed += dt;
            let cancelled = active.action.cancel_on_move() && has_move;
            if active.elapsed >= active.action.duration() || cancelled {
                state.action = None;
            }
        }

        // --- Движение ---
        let mut target_velocity = Vec2::ZERO;
        let mut moving = None;
        let mut facing_target = facing.0;
        let mut turn_rate = TURN_RATE;

        match state.action {
            Some(active) => {
                target_velocity = facing.0 * active.action.forward_speed();
            }
            None => {
                let gait = if sprinting {
                    Gait::Sprint
                } else if input.walk {
                    Gait::Walk
                } else {
                    Gait::Run
                };

                // Спринт и ползком: смотрим туда, куда идём. Иначе на курсор.
                let face_move = sprinting || state.stance == Stance::Prone;
                if face_move && has_move {
                    facing_target = move_dir.normalize();
                } else if let Some(aim) = input.aim.filter(|a| a.length_squared() > 0.01) {
                    facing_target = aim.normalize();
                } else if has_move {
                    facing_target = move_dir.normalize();
                }
                if state.stance == Stance::Prone {
                    turn_rate = TURN_RATE_PRONE;
                }

                if has_move {
                    let dir = if face_move {
                        MoveDir::Forward
                    } else {
                        local_dir(facing_target, move_dir.normalize())
                    };
                    let speed = move_speed(state.stance, gait, dir);
                    // Ползком двигаемся только туда, куда уже развернулись.
                    let along = if state.stance == Stance::Prone {
                        facing.0 * move_dir.length() * facing.0.dot(move_dir.normalize()).max(0.0)
                    } else {
                        move_dir
                    };
                    target_velocity = along * speed;
                    moving = Some((gait, dir));
                }
            }
        }

        facing.0 = turn_towards(facing.0, facing_target, turn_rate * dt).normalize_or(facing.0);
        let blend = 1.0 - (-ACCELERATION * dt).exp();
        velocity.0 = velocity.0.lerp(target_velocity, blend);

        position.0 += velocity.0 * dt;
        // За краем мира ничего нет: дальше края не пускаем.
        if let Some(terrain) = &terrain {
            let clamped = terrain.clamp_to_map(position.0);
            if clamped != position.0 {
                position.0 = clamped;
                velocity.0 = Vec2::ZERO;
            }
        }

        state.moving = moving;
        state.speed = velocity.0.length();
    }
}

fn start_action(state: &mut MotionState, facing: &mut Facing, action: Action, move_dir: Vec2) {
    // Кувырок и подкат идут туда, куда жмёт игрок, а не туда, куда он смотрел.
    if action.forward_speed() > 0.0 && move_dir.length_squared() > 0.01 {
        facing.0 = move_dir.normalize();
    }
    state.action_seq = state.action_seq.wrapping_add(1);
    state.action = Some(ActiveAction {
        action,
        elapsed: 0.0,
        seq: state.action_seq,
    });
}

#[cfg(test)]
mod tests {
    use super::*;


    #[test]
    fn local_dir_works() {
        let f = Vec2::new(0.0, -1.0); // смотрит в -Z
        assert_eq!(local_dir(f, Vec2::new(0.0, -1.0)), MoveDir::Forward);
        assert_eq!(local_dir(f, Vec2::new(0.0, 1.0)), MoveDir::Backward);
        assert_eq!(local_dir(f, Vec2::new(1.0, 0.0)), MoveDir::Right);
        assert_eq!(local_dir(f, Vec2::new(-1.0, 0.0)), MoveDir::Left);
    }

    #[test]
    fn walks_forward() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .add_systems(Update, simulate_players);
        let e = app
            .world_mut()
            .spawn((
                Player,
                ActionState(PlayerInput {
                    move_dir: Vec2::new(0.0, -1.0),
                    aim: Some(Vec2::new(0.0, -1.0)),
                    ..default()
                }),
            ))
            .id();
        for _ in 0..50 {
            app.update();
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        let state = app.world().get::<MotionState>(e).unwrap();
        assert_eq!(state.moving, Some((Gait::Run, MoveDir::Forward)));
        let pos = app.world().get::<SimPosition>(e).unwrap();
        assert!(pos.0.y < 0.0);
    }

    /// Один и тот же снимок ввода на многих тиках запускает прыжок один раз.
    #[test]
    fn repeated_input_jumps_once() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .add_systems(Update, simulate_players);
        let e = app
            .world_mut()
            .spawn((Player, ActionState(PlayerInput::default())))
            .id();
        app.update();

        let mut input = PlayerInput::default();
        input.presses.press_action(Action::Wave);
        app.world_mut().get_mut::<ActionState<PlayerInput>>(e).unwrap().0 = input;
        let mut seqs = Vec::new();
        for _ in 0..20 {
            app.update();
            let state = app.world().get::<MotionState>(e).unwrap();
            seqs.push(state.action.map(|a| a.seq));
        }
        assert!(seqs.iter().all(|s| *s == Some(1)), "{seqs:?}");
    }
}
