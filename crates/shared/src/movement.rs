//! Движение персонажей: игрока и зомби, одним и тем же кодом.
//!
//! Позиция персонажа трёхмерная: [`SimPosition`] это точка между ступнями.
//! По миру персонажа двигает Avian ([`MoveAndSlide`]): невидимый объём тела
//! протаскивается по нужной скорости и скользит по всему, во что упирается
//! (земля, позже стены, полы, лестницы). Прыжок настоящий: тело отрывается от
//! земли и падает с ускорением [`GRAVITY`]. С обрыва персонаж тоже падает.
//!
//! Объём тела нужен только для шагов по миру. Что видно, это полная модель с
//! анимациями у клиента, а попадания позже пойдут по хитбоксам на костях.
//!
//! Все скорости и длительности в одном месте, чтобы их было легко подкручивать.

use avian3d::prelude::*;
use bevy::prelude::*;
use lightyear::prelude::Interpolated;
use lightyear::prelude::input::native::ActionState;
use serde::{Deserialize, Serialize};

use crate::input::{HandledPresses, NewPresses, PlayerInput};
use crate::injuries::Injuries;
use crate::needs::Stamina;
use crate::physics::GameLayer;
use crate::terrain::{Plan, Terrain};
use crate::seat::Seated;
use crate::water::{
    FLOAT_SPEED_DOWN, FLOAT_SPEED_UP, SWIM_SPEED, WaterHere, ZOMBIE_MAX_DEPTH, float_feet,
    is_swimming, wading_factor, water_at,
};

/// Как быстро набирается и сбрасывается скорость (чем больше, тем резче).
const ACCELERATION: f32 = 12.0;
/// То же в воздухе: в прыжке направление почти не меняется.
const AIR_ACCELERATION: f32 = 1.5;
/// Ускорение свободного падения, м/с².
pub const GRAVITY: f32 = 9.81;
/// Самый крутой склон, на котором можно стоять. Круче = съезжает вниз.
const MAX_SLOPE_DEGREES: f32 = 50.0;
/// Насколько персонаж «прилипает» к земле, когда идёт вниз по склону или
/// сходит с кочки, м. Без этого он бы подлетал на каждом спуске.
const GROUND_SNAP: f32 = 0.4;
/// Ниже этого над землёй персонаж уже стоит, м.
const GROUND_PROBE: f32 = 0.05;
/// Дешёвый шаг зомби (см. [`BodyWorld::open_ground`]): насколько далеко от
/// тела не должно быть ничего, кроме земли, м (больше шага за тик даже бегом).
const OPEN_REACH: f32 = 0.6;
/// И насколько ниже ступней (пол, мост, фундамент под ногами), м.
const OPEN_BELOW: f32 = 0.4;
/// Ступни дальше этого от рельефа: стоит не на земле, дешёвый шаг нельзя, м.
const OPEN_ON_TERRAIN: f32 = 0.05;

/// Объём тела: радиус и высота стоя, присев и лёжа, м.
pub const BODY_RADIUS: f32 = 0.3;
pub const STANDING_HEIGHT: f32 = 1.8;
pub const CROUCHING_HEIGHT: f32 = 1.2;
/// Лёжа тело вытянуто вдоль взгляда.
pub const PRONE_LENGTH: f32 = 1.7;
const PRONE_RADIUS: f32 = 0.25;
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
    /// Удар холодным оружием наотмашь (бита), см. [`crate::melee`].
    Swing,
    /// Удар сверху вниз (топор).
    Chop,
    /// Тычок (нож).
    Stab,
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
            // Удары оружием без клипов (рука ведётся кодом у клиента), по
            // ощущению: бита 0,8 с, топор 1 с, нож 0,5 с.
            Action::Swing => 24.0,
            Action::Chop => 30.0,
            Action::Stab => 15.0,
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

    /// Когда тело отрывается от земли (с начала действия, с) и с какой
    /// скоростью вверх (м/с). Подобрано по клипам Mixamo: бёдра в анимации
    /// поднимаются на ту же высоту и в то же время, что и тело в физике.
    pub fn takeoff(self) -> Option<(f32, f32)> {
        match self {
            // Подъём бёдер 0,59 м, вершина на 0,83 с.
            Action::Jump => Some((0.49, 3.4)),
            // Подъём бёдер 0,44 м, вершина на 0,37 с.
            Action::RunningJump => Some((0.07, 2.94)),
            _ => None,
        }
    }

    /// Высота объёма тела во время действия, если она не такая, как у позы.
    fn body_height(self) -> Option<f32> {
        match self {
            Action::Roll | Action::Slide => Some(CROUCHING_HEIGHT),
            _ => None,
        }
    }

    /// Удар оружием: когда он доходит до цели, с от начала действия.
    pub fn melee_hit_at(self) -> Option<f32> {
        match self {
            Action::Swing => Some(0.35),
            Action::Chop => Some(0.5),
            Action::Stab => Some(0.2),
            _ => None,
        }
    }

    /// Сколько выносливости стоит действие. Не хватает: не начинается.
    pub fn stamina_cost(self) -> f32 {
        match self {
            Action::Swing => 12.0,
            Action::Chop => 18.0,
            Action::Stab => 6.0,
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
    /// Текущая скорость по горизонтали, м/с.
    pub speed: f32,
    /// Сколько секунд ноги не на земле (прыжок, падение). 0 = стоит на земле.
    pub air_time: f32,
    /// Нормаль земли под ногами на прошлом тике (лёжа тело ложится вдоль неё).
    pub ground_up: Vec3,
    /// Плывёт (см. [`crate::water`]).
    pub swimming: bool,
}

/// Куда смотрит персонаж, единичный вектор в мире (X, Z).
#[derive(Component, Debug, Clone, Copy, PartialEq, Reflect, Serialize, Deserialize)]
pub struct Facing(pub Vec2);

impl Default for Facing {
    fn default() -> Self {
        Self(Vec2::new(0.0, 1.0))
    }
}

/// Скорость, м/с. Y = вверх.
#[derive(Component, Default, Debug, Clone, Copy, PartialEq, Reflect, Serialize, Deserialize)]
pub struct Velocity(pub Vec3);

/// Позиция в симуляции: точка между ступнями, мир. `Transform` из неё
/// выставляет клиент (с интерполяцией между тиками) или сервер.
#[derive(Component, Default, Debug, Clone, Copy, PartialEq, Reflect, Serialize, Deserialize)]
pub struct SimPosition(pub Vec3);

/// Позиция и взгляд на прошлом тике, для плавной интерполяции на клиенте.
/// По сети не передаётся: каждый тик (и при откате тоже) пишется заново.
#[derive(Component, Default, Debug, Clone, Copy, Reflect)]
pub struct PreviousSim {
    pub position: Vec3,
    pub facing: Vec2,
}

/// Персонаж: всё, что ходит по миру телом. Игрок и зомби это два вида
/// персонажа, и двигает их один и тот же [`simulate_characters`].
#[derive(Component, Default, Debug, Clone, Copy, PartialEq)]
#[require(
    MotionState,
    Facing,
    Velocity,
    SimPosition,
    PreviousSim,
    HandledPresses
)]
pub struct Character;

/// Персонаж игрока. Создаёт его сервер, клиентам он приходит по сети.
/// Ввод приходит от игрока по сети (`ActionState<PlayerInput>`).
#[derive(Component, Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
#[require(Character, crate::weapon::AimPose)]
pub struct Player;

/// Ввод персонажа, которым управляет не человек, а сервер (зомби).
/// Те же «кнопки», что у игрока: куда идти, куда смотреть, шагом или бегом.
#[derive(Component, Default, Debug, Clone, PartialEq)]
pub struct BotInput(pub PlayerInput);

/// Сон персонажа: стоит на земле, никуда не жмёт и не движется. Такого можно
/// не считать, результат тика был бы тем же самым. Просыпается, как только
/// ему дали ввод. Есть только у тех, кому можно спать (у зомби, не у игрока).
#[derive(Component, Default, Debug, Clone, Copy, PartialEq)]
pub struct Rest {
    pub asleep: bool,
    /// Уснул только что, на этом тике: толкание тел ([`crate::crowd`]) ещё
    /// проверяет, не стоит ли он в ком-то.
    pub fresh: bool,
}

impl BotInput {
    /// Никуда не жмёт.
    fn is_idle(&self) -> bool {
        self.0.move_dir.length_squared() <= 0.01 && self.0.aim.is_none()
    }
}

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

/// Объём тела для позы (или действия): форма, где её центр относительно
/// ступней и как она повёрнута. Лёжа тело вытянуто вдоль взгляда и лежит
/// вдоль земли (`ground_up` = нормаль земли под персонажем).
pub fn body_shape(
    stance: Stance,
    action: Option<Action>,
    facing: Vec2,
    ground_up: Vec3,
) -> (Collider, Vec3, Quat) {
    let height = action.and_then(Action::body_height).unwrap_or(match stance {
        Stance::Standing => STANDING_HEIGHT,
        Stance::Crouching => CROUCHING_HEIGHT,
        Stance::Prone => 0.0,
    });
    if height > 0.0 {
        let shape = Collider::capsule(BODY_RADIUS, height - 2.0 * BODY_RADIUS);
        (shape, Vec3::Y * (height / 2.0), Quat::IDENTITY)
    } else {
        let shape = Collider::capsule(PRONE_RADIUS, PRONE_LENGTH - 2.0 * PRONE_RADIUS);
        let up = ground_up.normalize_or(Vec3::Y);
        let flat = Vec3::new(facing.x, 0.0, facing.y);
        let along = (flat - up * flat.dot(up)).normalize_or(Vec3::NEG_Z);
        (shape, up * PRONE_RADIUS, Quat::from_rotation_arc(Vec3::Y, along))
    }
}

/// С чем сталкивается тело персонажа при движении: неподвижный мир. Тела
/// персонажей друг о друга толкает отдельный шаг, [`crate::crowd`].
pub fn body_filter() -> SpatialQueryFilter {
    SpatialQueryFilter::from_mask(GameLayer::World)
}

/// Земля под телом: нормаль, если тело стоит на чём-то не круче
/// [`MAX_SLOPE_DEGREES`] ближе `max_distance`, и сколько до неё.
fn find_ground(
    move_and_slide: &MoveAndSlide,
    shape: &Collider,
    center: Vec3,
    rotation: Quat,
    max_distance: f32,
    config: &MoveAndSlideConfig,
    filter: &SpatialQueryFilter,
) -> Option<(Dir3, f32)> {
    let hit = move_and_slide.cast_move(
        shape,
        center,
        rotation,
        Vec3::NEG_Y * max_distance,
        config.skin_width,
        filter,
    )?;
    let normal = Dir3::new(hit.normal1).ok()?;
    (normal.y >= MAX_SLOPE_DEGREES.to_radians().cos()).then_some((normal, hit.distance))
}

/// Один тик симуляции для всех персонажей, которых считает этот процесс:
/// на сервере для всех (игроки и зомби), на клиенте только для своего
/// (предсказание).
/// Чужих персонажей клиент не считает, они приходят с сервера (`Interpolated`).
///
/// Ввод только читается. При откате lightyear прогоняет тики заново с тем же
/// вводом, и результат получается тот же.
///
/// Тик одного персонажа идёт по шагам, каждый шаг своя функция ниже:
/// сон, стоим ли на земле, позы и действия, куда хочет идти, вверх и вниз,
/// протащить тело по миру, не провалиться под рельеф, итог тика, уснуть.
pub fn simulate_characters(
    time: Res<Time>,
    terrain: Option<Res<Terrain>>,
    plan: Option<Res<Plan>>,
    move_and_slide: MoveAndSlide,
    mut characters: Query<
        (
            Option<&ActionState<PlayerInput>>,
            Option<&BotInput>,
            Option<&mut Rest>,
            &mut MotionState,
            &mut Facing,
            &mut Velocity,
            &mut SimPosition,
            &mut PreviousSim,
            &mut HandledPresses,
            Option<&mut Stamina>,
            Option<&Injuries>,
        ),
        // Сидящий в машине не ходит (см. `seat`).
        (With<Character>, Without<Interpolated>, Without<Seated>),
    >,
) {
    let dt = time.delta_secs();
    if dt <= 0.0 {
        return;
    }
    let world = BodyWorld {
        move_and_slide: &move_and_slide,
        config: MoveAndSlideConfig::default(),
        filter: body_filter(),
    };
    let terrain = terrain.as_deref();
    let plan = plan.as_deref();
    let delta = time.delta();
    // Каждый персонаж считается сам по себе: читает только мир физики и
    // пишет только своё. Поэтому персонажи идут по всем ядрам сразу, а
    // результат тот же, что по одному.
    characters.par_iter_mut().for_each(|item| {
        let (player_input, bot_input, rest, state, facing, velocity, position, previous, handled, stamina, injuries) = item;
        // Ввод игрока или ввод от сервера. Нет ни того, ни другого: не считаем.
        let input = match (player_input, bot_input) {
            (Some(input), _) => &input.0,
            (None, Some(input)) => &input.0,
            (None, None) => return,
        };
        let idle = bot_input.is_some_and(BotInput::is_idle);
        step_character(
            &world,
            terrain,
            plan,
            bot_input.is_some(),
            dt,
            delta,
            input,
            idle,
            rest,
            state,
            facing,
            velocity,
            position,
            previous,
            handled,
            stamina,
            injuries,
        );
    });
}

/// Один тик одного персонажа.
#[allow(clippy::too_many_arguments)]
fn step_character(
    world: &BodyWorld,
    terrain: Option<&Terrain>,
    plan: Option<&Plan>,
    is_bot: bool,
    dt: f32,
    delta: core::time::Duration,
    input: &PlayerInput,
    idle: bool,
    mut rest: Option<Mut<Rest>>,
    mut state: Mut<MotionState>,
    mut facing: Mut<Facing>,
    mut velocity: Mut<Velocity>,
    mut position: Mut<SimPosition>,
    mut previous: Mut<PreviousSim>,
    mut handled: Mut<HandledPresses>,
    mut stamina: Option<Mut<Stamina>>,
    injuries: Option<&Injuries>,
) {
    if stays_asleep(rest.as_mut(), idle, &mut previous, position.0, facing.0) {
        return;
    }
    *previous = PreviousSim {
        position: position.0,
        facing: facing.0,
    };
    let state = &mut *state;
    let facing = &mut *facing;

    // --- Вода ---
    let water_here = |p: Vec3| -> Option<WaterHere> {
        terrain.zip(plan).and_then(|(t, pl)| water_at(t, pl, p.x, p.z))
    };
    let water = water_here(position.0);
    let swimming = is_swimming(water, position.0.y);
    if swimming {
        // Вплавь только стоя и без разовых действий.
        state.stance = Stance::Standing;
        state.action = None;
    }

    // --- Дешёвый шаг ---
    // Зомби, который идёт по голой земле (рядом ни стен, ни стволов, ни
    // машин, ни воды), не трогает физику: высота и склон берутся прямо из
    // рельефа. Это в десятки раз дешевле бросков формы, а клиент зомби не
    // считает (только рисует), так что расхождений с ним нет. Игроки всегда
    // идут полным шагом (их ещё и предсказывает клиент).
    let open = is_bot
        && water.is_none()
        && velocity.0.y <= 0.0
        && state.air_time == 0.0
        && state.stance == Stance::Standing
        && state.action.is_none()
        && terrain.is_some_and(|t| (position.0.y - t.height(position.0.x, position.0.z)).abs() <= OPEN_ON_TERRAIN)
        && world.open_ground(position.0);
    let open_normal = terrain
        .filter(|_| open)
        .map(|t| t.normal(position.0.x, position.0.z))
        .filter(|n| n.y >= MAX_SLOPE_DEGREES.to_radians().cos());
    let open = open_normal.is_some();

    // --- Стоим ли на земле ---
    let ground = match open_normal {
        Some(n) => Dir3::new(n).ok().map(|n| (n, 0.0)),
        None => world.find_ground(state, facing.0, position.0, GROUND_PROBE),
    }
    .filter(|_| velocity.0.y <= 0.0 && !swimming);
    let on_ground = ground.is_some();

    let fresh = handled.take_new(input.presses);
    let move_dir = input.move_dir.clamp_length_max(1.0);
    let has_move = move_dir.length_squared() > 0.01;
    let sprinting = has_move
        && input.sprint
        && !swimming
        && !input.aiming
        && state.stance == Stance::Standing
        && state.action.is_none()
        && on_ground
        // Выдохся: бежать не может, идёт обычным шагом.
        && stamina.as_ref().is_none_or(|s| s.can_sprint())
        // Со сломанной ногой не бегает.
        && injuries.is_none_or(Injuries::can_sprint);
    if let Some(stamina) = &mut stamina {
        stamina.tick(sprinting, dt);
    }

    // --- Позы и разовые действия ---
    if on_ground {
        change_stance(&world, state, facing, &fresh, sprinting, move_dir, position.0);
        start_requested_action(state, facing, &fresh, move_dir, stamina.as_deref_mut());
    }
    let takeoff = advance_action(state, dt, has_move);

    // --- Куда хочет идти (по горизонтали) ---
    let mut intent = wanted_motion(state, facing.0, input, sprinting, move_dir, has_move);
    if swimming {
        intent.velocity = move_dir * SWIM_SPEED;
        intent.moving = intent.moving.map(|(_, dir)| (Gait::Walk, dir));
    } else if let Some(w) = water {
        // Вброд: чем глубже, тем медленнее.
        intent.velocity *= wading_factor(w.level, position.0.y);
    }
    facing.0 = turn_towards(facing.0, intent.facing, intent.turn_rate * dt).normalize_or(facing.0);
    let accel = if on_ground || swimming { ACCELERATION } else { AIR_ACCELERATION };
    let blend = 1.0 - (-accel * dt).exp();
    let horizontal = velocity.0.xz().lerp(intent.velocity, blend);

    // --- Вверх и вниз ---
    let vertical = match water.filter(|_| swimming) {
        // Вплавь тело держится у поверхности: всплывает или опускается к ней.
        Some(w) => {
            let vy = ((float_feet(w.level) - position.0.y) / dt)
                .clamp(-FLOAT_SPEED_DOWN, FLOAT_SPEED_UP);
            Vertical {
                grounded: false,
                during: vy,
                after: 0.0,
            }
        }
        None => vertical_motion(takeoff, on_ground, velocity.0.y, dt),
    };

    // --- Протаскиваем тело по миру ---
    let body = body_shape(state.stance, state.action.map(|a| a.action), facing.0, state.ground_up);
    // По голой земле: шаг по рельефу, если туда не круче, чем можно идти.
    let open_step = terrain.filter(|_| open && takeoff.is_none()).and_then(|t| {
        let to = position.0.xz() + horizontal * dt;
        let normal = t.normal(to.x, to.y);
        (normal.y >= MAX_SLOPE_DEGREES.to_radians().cos())
            .then(|| (Vec3::new(to.x, t.height(to.x, to.y), to.y), normal))
    });
    let (mut feet, mut new_velocity) = match open_step {
        Some((feet, _)) => (feet, Vec3::new(horizontal.x, 0.0, horizontal.y)),
        None => world.slide(&body, position.0, ground, horizontal, vertical, delta),
    };
    if let Some(terrain) = terrain {
        stay_on_terrain(terrain, &mut feet, &mut new_velocity);
    }
    // Зомби не плавают: в глубокую воду не заходят (выйти из неё могут).
    if is_bot {
        let depth = |p: Vec3| water_here(p).map_or(0.0, |w| w.depth);
        let next = depth(feet);
        if next > ZOMBIE_MAX_DEPTH && next > depth(position.0) {
            feet = position.0;
            new_velocity.x = 0.0;
            new_velocity.z = 0.0;
        }
    }
    position.0 = feet;
    velocity.0 = new_velocity;

    // --- Итог тика и сон ---
    let mut airborne = match open_step {
        Some((_, normal)) => {
            state.air_time = 0.0;
            state.ground_up = normal;
            state.speed = velocity.0.xz().length();
            false
        }
        None => world.settle(&body, terrain, state, feet, velocity.0, dt),
    };
    if swimming {
        airborne = false;
        state.air_time = 0.0;
    }
    state.swimming = swimming;
    state.moving = intent.moving;
    if let Some(rest) = &mut rest
        && idle
        && !airborne
        && state.action.is_none()
        && velocity.0.length_squared() < 1e-6
    {
        // Встал на землю и замер: засыпает до следующего ввода.
        velocity.0 = Vec3::ZERO;
        state.speed = 0.0;
        rest.asleep = true;
        rest.fresh = true;
    }
}

/// Мир, по которому ходят тела: запросы к физике и их настройки.
struct BodyWorld<'a, 'w, 's> {
    move_and_slide: &'a MoveAndSlide<'w, 's>,
    config: MoveAndSlideConfig,
    filter: SpatialQueryFilter,
}

/// Объём тела в нынешней позе: форма, её центр относительно ступней, поворот.
type BodyShape = (Collider, Vec3, Quat);

/// Вертикаль на этот тик: стоит ли на земле после тика, скорость вверх
/// в среднем за тик и в конце тика.
struct Vertical {
    grounded: bool,
    during: f32,
    after: f32,
}

/// Куда персонаж хочет идти и смотреть на этом тике.
struct Intent {
    /// Скорость по горизонтали (X, Z), м/с.
    velocity: Vec2,
    moving: Option<(Gait, MoveDir)>,
    facing: Vec2,
    turn_rate: f32,
}

impl BodyWorld<'_, '_, '_> {
    /// Вокруг тела, стоящего ступнями в `feet`, нет ничего, кроме земли:
    /// ни стен и полов домов, ни стволов, ни мостов, ни машин (ближе
    /// [`OPEN_REACH`] вбок и [`OPEN_BELOW`] вниз). Сначала по рамкам в дереве
    /// Avian, потом точно по форме: рамка дома или куска с деревьями большая,
    /// а стены и стволы в ней могут быть далеко.
    fn open_ground(&self, feet: Vec3) -> bool {
        let half = Vec3::new(
            BODY_RADIUS + OPEN_REACH,
            (STANDING_HEIGHT + OPEN_BELOW) / 2.0,
            BODY_RADIUS + OPEN_REACH,
        );
        let center = feet + Vec3::Y * (half.y - OPEN_BELOW);
        let probe = avian3d::parry::shape::Cuboid::new(half);
        let probe_pose = avian3d::parry::math::Pose::from_parts(center, Quat::IDENTITY);
        let mut open = true;
        self.move_and_slide.spatial_query.aabb_intersections_with_aabb_callback(
            ColliderAabb::new(center, half),
            |entity| {
                let Ok((collider, position, rotation, layers)) = self.move_and_slide.colliders.get(entity) else {
                    return true;
                };
                if !self.filter.test(entity, layers.copied().unwrap_or_default()) {
                    return true;
                }
                let shape = collider.shape_scaled();
                // Рельеф: по нему и идём.
                if shape.as_heightfield().is_some() {
                    return true;
                }
                let pose = avian3d::parry::math::Pose::from_parts(position.0, rotation.0);
                let touches = avian3d::parry::query::intersection_test(&probe_pose, &probe, &pose, shape.as_ref())
                    .map_or(true, |i| i.intersecting);
                if touches {
                    open = false;
                }
                !touches
            },
        );
        open
    }

    /// Земля под телом в нынешней позе ближе `max_distance`.
    fn find_ground(
        &self,
        state: &MotionState,
        facing: Vec2,
        feet: Vec3,
        max_distance: f32,
    ) -> Option<(Dir3, f32)> {
        let (shape, offset, rotation) = body_shape(state.stance, state.action.map(|a| a.action), facing, state.ground_up);
        find_ground(
            self.move_and_slide,
            &shape,
            feet + offset,
            rotation,
            max_distance,
            &self.config,
            &self.filter,
        )
    }

    /// Протаскивает тело по миру с нужной скоростью. Возвращает, где теперь
    /// ступни и какая стала скорость.
    fn slide(
        &self,
        (shape, offset, rotation): &BodyShape,
        feet: Vec3,
        ground: Option<(Dir3, f32)>,
        horizontal: Vec2,
        vertical: Vertical,
        delta: core::time::Duration,
    ) -> (Vec3, Vec3) {
        let mut move_config = self.config.clone();
        if vertical.grounded && let Some((normal, _)) = ground {
            // На земле идём вдоль склона, а не в него.
            move_config.planes.push(normal);
        }
        let wanted = Vec3::new(horizontal.x, vertical.during, horizontal.y);
        let out = self.move_and_slide.move_and_slide(
            shape,
            feet + *offset,
            *rotation,
            wanted,
            delta,
            &move_config,
            &self.filter,
            |_| MoveAndSlideHitResponse::Accept,
        );
        let mut feet = out.position - *offset;
        let mut velocity = out.projected_velocity;
        if vertical.grounded {
            velocity.y = 0.0;
        } else if (velocity.y - vertical.during).abs() < 1e-4 {
            // Ни во что не упёрлись по вертикали.
            velocity.y = vertical.after;
        }

        // Идём вниз по склону или сошли с кочки: остаёмся на земле.
        if vertical.grounded
            && let Some((_, distance)) = find_ground(
                self.move_and_slide,
                shape,
                feet + *offset,
                *rotation,
                GROUND_SNAP,
                &self.config,
                &self.filter,
            )
        {
            feet.y -= distance;
        }
        (feet, velocity)
    }

    /// Итог тика: в воздухе ли персонаж, сколько уже, нормаль земли под ним,
    /// скорость. Возвращает, в воздухе ли он.
    fn settle(
        &self,
        (shape, offset, rotation): &BodyShape,
        terrain: Option<&Terrain>,
        state: &mut MotionState,
        feet: Vec3,
        velocity: Vec3,
        dt: f32,
    ) -> bool {
        let below = find_ground(
            self.move_and_slide,
            shape,
            feet + *offset,
            *rotation,
            GROUND_PROBE,
            &self.config,
            &self.filter,
        );
        let on_terrain = terrain.is_some_and(|t| feet.y <= t.height(feet.x, feet.z) + 0.01);
        let airborne = !((below.is_some() || on_terrain) && velocity.y <= 0.0);
        state.air_time = if airborne { state.air_time + dt } else { 0.0 };
        state.ground_up = below.map_or(Vec3::Y, |(normal, _)| *normal);
        state.speed = velocity.xz().length();
        airborne
    }
}

/// Сон: спящий, которому не дали ввод, стоит, где стоял, и не считается
/// (тогда `true`). Иначе просыпается.
fn stays_asleep(
    rest: Option<&mut Mut<Rest>>,
    idle: bool,
    previous: &mut Mut<PreviousSim>,
    position: Vec3,
    facing: Vec2,
) -> bool {
    let Some(rest) = rest else { return false };
    if rest.asleep && idle {
        // `PreviousSim` = нынешнее, чтобы картинка не дёргалась.
        if previous.position != position || previous.facing != facing {
            **previous = PreviousSim { position, facing };
        }
        return true;
    }
    if rest.asleep {
        rest.asleep = false;
    }
    false
}

/// Присесть, лечь, встать (только с земли и не во время действия). Присесть
/// на спринте значит подкат.
fn change_stance(
    world: &BodyWorld,
    state: &mut MotionState,
    facing: &mut Facing,
    fresh: &NewPresses,
    sprinting: bool,
    move_dir: Vec2,
    feet: Vec3,
) {
    if fresh.crouch && state.action.is_none() {
        if sprinting {
            start_action(state, facing, Action::Slide, move_dir);
        } else {
            let next = match state.stance {
                Stance::Crouching => Stance::Standing,
                _ => Stance::Crouching,
            };
            try_change_stance(state, next, world.move_and_slide, feet, facing.0, &world.filter);
        }
    }
    if fresh.prone && state.action.is_none() {
        let next = match state.stance {
            Stance::Prone => Stance::Standing,
            _ => Stance::Prone,
        };
        try_change_stance(state, next, world.move_and_slide, feet, facing.0, &world.filter);
    }
}

/// Разовое действие по кнопке (только с земли). Прыжок на бегу становится
/// прыжком с разбега.
fn start_requested_action(
    state: &mut MotionState,
    facing: &mut Facing,
    fresh: &NewPresses,
    move_dir: Vec2,
    stamina: Option<&mut Stamina>,
) {
    let Some(action) = fresh.action else { return };
    let can_start = state.action.is_none_or(|a| a.action.cancel_on_move());
    if !can_start {
        return;
    }
    // Удар стоит сил: не хватает, не бьёт.
    let cost = action.stamina_cost();
    if cost > 0.0 {
        let Some(stamina) = stamina else { return };
        if state.stance != Stance::Standing || !stamina.spend(cost) {
            return;
        }
    }
    let action = match action {
        Action::Jump if state.speed > 2.0 => Action::RunningJump,
        other => other,
    };
    match action {
        // Кувырок можно из любой позы, он ставит на ноги.
        Action::Roll => {
            state.stance = Stance::Standing;
            start_action(state, facing, action, move_dir);
        }
        _ if state.stance == Stance::Standing => {
            start_action(state, facing, action, move_dir);
        }
        _ => {}
    }
}

/// Время идёт для текущего действия: кончилось ли оно, не прервал ли его
/// игрок. Возвращает скорость вверх, если на этом тике тело отрывается от земли.
fn advance_action(state: &mut MotionState, dt: f32, has_move: bool) -> Option<f32> {
    let active = state.action.as_mut()?;
    let mut takeoff = None;
    let before = active.elapsed;
    active.elapsed += dt;
    if let Some((at, speed)) = active.action.takeoff()
        && before < at
        && active.elapsed >= at
    {
        takeoff = Some(speed);
    }
    let cancelled = active.action.cancel_on_move() && has_move;
    if active.elapsed >= active.action.duration() || cancelled {
        state.action = None;
    }
    takeoff
}

/// Куда персонаж хочет идти, с какой скоростью и куда повернуться.
fn wanted_motion(
    state: &MotionState,
    facing: Vec2,
    input: &PlayerInput,
    sprinting: bool,
    move_dir: Vec2,
    has_move: bool,
) -> Intent {
    let mut intent = Intent {
        velocity: Vec2::ZERO,
        moving: None,
        facing,
        turn_rate: TURN_RATE,
    };
    if let Some(active) = state.action {
        intent.velocity = facing * active.action.forward_speed();
        return intent;
    }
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
        intent.facing = move_dir.normalize();
    } else if let Some(aim) = input.aim.filter(|a| a.length_squared() > 0.01) {
        intent.facing = aim.normalize();
    } else if has_move {
        intent.facing = move_dir.normalize();
    }
    if state.stance == Stance::Prone {
        intent.turn_rate = TURN_RATE_PRONE;
    }

    if has_move {
        let dir = if face_move {
            MoveDir::Forward
        } else {
            local_dir(intent.facing, move_dir.normalize())
        };
        let speed = move_speed(state.stance, gait, dir);
        // Ползком двигаемся только туда, куда уже развернулись.
        let along = if state.stance == Stance::Prone {
            facing * move_dir.length() * facing.dot(move_dir.normalize()).max(0.0)
        } else {
            move_dir
        };
        intent.velocity = along * speed;
        intent.moving = Some((gait, dir));
    }
    intent
}

/// Скорость вверх на этот тик: прыжок, стоим или падаем.
///
/// В воздухе за тик тело проходит путь со средней скоростью тика:
/// так высота прыжка точно равна расчётной при любой частоте тиков.
fn vertical_motion(takeoff: Option<f32>, on_ground: bool, vy: f32, dt: f32) -> Vertical {
    if let Some(speed) = takeoff.filter(|_| on_ground) {
        Vertical {
            grounded: false,
            during: speed - GRAVITY * dt / 2.0,
            after: speed - GRAVITY * dt,
        }
    } else if on_ground {
        Vertical {
            grounded: true,
            during: 0.0,
            after: 0.0,
        }
    } else {
        Vertical {
            grounded: false,
            during: vy - GRAVITY * dt / 2.0,
            after: vy - GRAVITY * dt,
        }
    }
}

/// Страховка: под рельеф не проваливаемся, даже если кусок земли в
/// физике ещё не успел появиться. Земля неизменяемая, дыр в ней нет.
/// И за край мира не выходим: там ничего нет.
fn stay_on_terrain(terrain: &Terrain, feet: &mut Vec3, velocity: &mut Vec3) {
    let floor = terrain.height(feet.x, feet.z);
    if feet.y < floor {
        feet.y = floor;
        velocity.y = velocity.y.max(0.0);
    }
    let clamped = terrain.clamp_to_map(feet.xz());
    if clamped != feet.xz() {
        feet.x = clamped.x;
        feet.z = clamped.y;
        velocity.x = 0.0;
        velocity.z = 0.0;
    }
}

/// Меняет позу, если тело в новой позе помещается (встать под низким
/// потолком нельзя).
fn try_change_stance(
    state: &mut MotionState,
    next: Stance,
    move_and_slide: &MoveAndSlide,
    feet: Vec3,
    facing: Vec2,
    filter: &SpatialQueryFilter,
) {
    let (shape, offset, rotation) = body_shape(next, None, facing, state.ground_up);
    // Приподнимаем, чтобы не считать помехой землю под ногами (и на склоне тоже).
    let center = feet + offset + Vec3::Y * 0.15;
    let blocked = !move_and_slide
        .spatial_query
        .shape_intersections(&shape, center, rotation, filter)
        .is_empty();
    if !blocked {
        state.stance = next;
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

    use crate::physics::WorldPhysicsPlugin;
    use crate::terrain::{TerrainSettings, generate};
    use bevy::time::TimeUpdateStrategy;

    /// Приложение с физикой и рельефом, один `update` = один тик.
    fn test_app() -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, WorldPhysicsPlugin))
            .insert_resource(Time::<Fixed>::from_hz(crate::TICK_HZ))
            .insert_resource(TimeUpdateStrategy::ManualDuration(crate::TICK_DURATION))
            .insert_resource(Terrain::new(generate(&TerrainSettings::new(31337, 512))))
            .add_systems(FixedUpdate, simulate_characters);
        // Avian доделывает настройку в `finish`, без `run` его надо вызвать самим.
        app.finish();
        app.cleanup();
        app
    }

    fn spawn(app: &mut App, x: f32, z: f32, lift: f32, input: PlayerInput) -> Entity {
        let y = app.world().resource::<Terrain>().height(x, z) + lift;
        app.world_mut()
            .spawn((Player, SimPosition(Vec3::new(x, y, z)), ActionState(input)))
            .id()
    }

    fn ground_under(app: &App, p: Vec3) -> f32 {
        app.world().resource::<Terrain>().height(p.x, p.z)
    }

    fn pos(app: &App, e: Entity) -> Vec3 {
        app.world().get::<SimPosition>(e).unwrap().0
    }

    /// Бежит по холмам и всё время стоит на земле.
    #[test]
    fn runs_on_the_ground() {
        let mut app = test_app();
        let input = PlayerInput {
            move_dir: Vec2::new(0.0, -1.0),
            aim: Some(Vec2::new(0.0, -1.0)),
            ..default()
        };
        let e = spawn(&mut app, 10.0, 100.0, 0.0, input);
        app.update();
        let start = pos(&app, e);
        for tick in 0..300 {
            app.update();
            let p = pos(&app, e);
            let gap = p.y - ground_under(&app, p);
            assert!(gap.abs() < 0.05, "тик {tick}: над землёй {gap} м в {p}");
        }
        let state = app.world().get::<MotionState>(e).unwrap();
        assert_eq!(state.moving, Some((Gait::Run, MoveDir::Forward)));
        assert_eq!(state.air_time, 0.0);
        let p = pos(&app, e);
        assert!(start.z - p.z > 25.0, "пробежал мало: {start} -> {p}");
    }

    /// Прыжок отрывает тело от земли на высоту, как в анимации, и приземляет.
    #[test]
    fn jump_leaves_ground_and_lands() {
        let mut app = test_app();
        let e = spawn(&mut app, -20.0, 30.0, 0.0, PlayerInput::default());
        for _ in 0..5 {
            app.update();
        }
        let mut input = PlayerInput::default();
        input.presses.press_action(Action::Jump);
        app.world_mut().get_mut::<ActionState<PlayerInput>>(e).unwrap().0 = input;
        let mut highest = 0.0f32;
        for _ in 0..(2.5 * crate::TICK_HZ) as usize {
            app.update();
            let p = pos(&app, e);
            highest = highest.max(p.y - ground_under(&app, p));
        }
        assert!((0.5..0.65).contains(&highest), "высота прыжка {highest}");
        let p = pos(&app, e);
        assert!((p.y - ground_under(&app, p)).abs() < 0.05, "не приземлился: {p}");
        let state = app.world().get::<MotionState>(e).unwrap();
        assert_eq!(state.air_time, 0.0);
        assert!(state.action.is_none());
    }

    /// Поставленный над землёй падает и встаёт на землю.
    #[test]
    fn falls_to_the_ground() {
        let mut app = test_app();
        let e = spawn(&mut app, 50.0, -40.0, 3.0, PlayerInput::default());
        let mut fell = false;
        for _ in 0..60 {
            app.update();
            fell |= app.world().get::<MotionState>(e).unwrap().air_time > 0.3;
        }
        assert!(fell, "не было падения");
        let p = pos(&app, e);
        assert!((p.y - ground_under(&app, p)).abs() < 0.05, "не на земле: {p}");
        assert_eq!(app.world().get::<MotionState>(e).unwrap().air_time, 0.0);
    }

    /// Один и тот же снимок ввода на многих тиках запускает действие один раз.
    #[test]
    fn repeated_input_acts_once() {
        let mut app = test_app();
        let e = spawn(&mut app, 0.0, 0.0, 0.0, PlayerInput::default());
        for _ in 0..3 {
            app.update();
        }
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

    /// Встать во весь рост и лечь можно на склоне.
    #[test]
    fn stance_changes_on_slope() {
        let mut app = test_app();
        let e = spawn(&mut app, 80.0, 80.0, 0.0, PlayerInput::default());
        for _ in 0..3 {
            app.update();
        }
        let mut input = PlayerInput::default();
        for expected in [Stance::Crouching, Stance::Standing, Stance::Prone, Stance::Standing] {
            match expected {
                Stance::Prone => input.presses.press_prone(),
                Stance::Standing if app.world().get::<MotionState>(e).unwrap().stance == Stance::Prone => {
                    input.presses.press_prone()
                }
                _ => input.presses.press_crouch(),
            }
            app.world_mut().get_mut::<ActionState<PlayerInput>>(e).unwrap().0 = input.clone();
            for _ in 0..5 {
                app.update();
            }
            assert_eq!(app.world().get::<MotionState>(e).unwrap().stance, expected);
        }
    }

    fn spawn_zombie(app: &mut App, x: f32, z: f32, lift: f32) -> Entity {
        let y = app.world().resource::<Terrain>().height(x, z) + lift;
        app.world_mut()
            .spawn((
                crate::zombie::ZombieBody { id: 0, variant: 0 },
                SimPosition(Vec3::new(x, y, z)),
            ))
            .id()
    }

    /// Самое крутое место (но не круче 40°) на квадрате карты и его уклон.
    fn steep_spot(app: &App) -> (Vec2, f32) {
        let terrain = app.world().resource::<Terrain>();
        let mut best = (Vec2::ZERO, 0.0f32);
        for ix in -40..40 {
            for iz in -40..40 {
                let p = Vec2::new(ix as f32 * 5.0 + 0.3, iz as f32 * 5.0 + 0.7);
                let d = 0.5;
                let gx = (terrain.height(p.x + d, p.y) - terrain.height(p.x - d, p.y)) / (2.0 * d);
                let gz = (terrain.height(p.x, p.y + d) - terrain.height(p.x, p.y - d)) / (2.0 * d);
                let angle = Vec2::new(gx, gz).length().atan().to_degrees();
                if angle < 40.0 && angle > best.1 {
                    best = (p, angle);
                }
            }
        }
        best
    }

    /// Зомби ходит тем же кодом, что игрок: поставленный над землёй падает,
    /// встаёт на землю и засыпает.
    #[test]
    fn zombie_falls_and_sleeps() {
        let mut app = test_app();
        let e = spawn_zombie(&mut app, 50.0, -40.0, 3.0);
        let mut fell = false;
        for _ in 0..60 {
            app.update();
            fell |= app.world().get::<MotionState>(e).unwrap().air_time > 0.3;
        }
        assert!(fell, "не было падения");
        let p = pos(&app, e);
        assert!((p.y - ground_under(&app, p)).abs() < 0.05, "не на земле: {p}");
        assert!(app.world().get::<Rest>(e).unwrap().asleep, "не уснул");
        assert_eq!(app.world().get::<Velocity>(e).unwrap().0, Vec3::ZERO);
    }

    /// Зомби на склоне стоит на месте и не съезжает.
    #[test]
    fn zombie_stands_on_slope() {
        let mut app = test_app();
        let (spot, angle) = steep_spot(&app);
        assert!(angle > 5.0, "на карте нет склона: {angle}°");
        let e = spawn_zombie(&mut app, spot.x, spot.y, 0.0);
        app.update();
        let start = pos(&app, e);
        for _ in 0..90 {
            app.update();
        }
        let p = pos(&app, e);
        assert!(p.xz().distance(start.xz()) < 0.05, "съехал на склоне {angle}°: {start} -> {p}");
        assert!((p.y - ground_under(&app, p)).abs() < 0.05, "не на земле: {p}");
        assert!(app.world().get::<Rest>(e).unwrap().asleep, "не уснул");
    }

    /// Уснувший зомби просыпается от ввода и идёт, как игрок.
    #[test]
    fn zombie_wakes_on_input() {
        let mut app = test_app();
        let e = spawn_zombie(&mut app, 10.0, 100.0, 0.0);
        for _ in 0..10 {
            app.update();
        }
        assert!(app.world().get::<Rest>(e).unwrap().asleep);
        let start = pos(&app, e);
        app.world_mut().get_mut::<BotInput>(e).unwrap().0 = PlayerInput {
            move_dir: Vec2::new(0.0, -1.0),
            aim: Some(Vec2::new(0.0, -1.0)),
            ..default()
        };
        for _ in 0..60 {
            app.update();
            let p = pos(&app, e);
            assert!((p.y - ground_under(&app, p)).abs() < 0.05, "над землёй: {p}");
        }
        assert!(!app.world().get::<Rest>(e).unwrap().asleep);
        let state = app.world().get::<MotionState>(e).unwrap();
        assert_eq!(state.moving, Some((Gait::Run, MoveDir::Forward)));
        assert!(start.z - pos(&app, e).z > 4.0, "прошёл мало");
    }

    /// Пока зомби бежит, по сети уходит, что он бежит и с какой скоростью;
    /// встал, уходит, что стоит.
    #[test]
    fn zombie_state_follows_body() {
        use crate::zombie_net::ZombieState;
        let mut app = test_app();
        let e = spawn_zombie(&mut app, 10.0, 100.0, 0.0);
        let state_of = |app: &App| {
            let w = app.world();
            ZombieState::from_body(
                w.get::<SimPosition>(e).unwrap().0,
                w.get::<Facing>(e).unwrap().0,
                w.get::<MotionState>(e).unwrap(),
                3,
            )
        };
        for _ in 0..5 {
            app.update();
        }
        app.world_mut().get_mut::<BotInput>(e).unwrap().0 = PlayerInput {
            move_dir: Vec2::new(0.0, -1.0),
            aim: Some(Vec2::new(0.0, -1.0)),
            ..default()
        };
        for _ in 0..30 {
            app.update();
        }
        let z = state_of(&app);
        assert_eq!(z.gait(), Some(Gait::Run));
        assert!(!z.airborne());
        assert!((z.speed() - 3.6).abs() < 0.2, "скорость {}", z.speed());
        assert!(z.position().distance(pos(&app, e)) < 0.03);

        app.world_mut().get_mut::<BotInput>(e).unwrap().0 = PlayerInput::default();
        for _ in 0..30 {
            app.update();
        }
        let z = state_of(&app);
        assert_eq!(z.gait(), None);
        assert!(z.speed() < 0.1, "скорость {}", z.speed());
    }

    /// Зомби бежит на `obstacle` (поставлен поперёк пути на z = -6) из
    /// (x, 0): возвращает, где он был за все тики.
    fn run_into(app: &mut App, x: f32, obstacle: impl Bundle) -> Vec<Vec3> {
        app.world_mut().spawn(obstacle);
        let e = spawn_zombie(app, x, 0.0, 0.0);
        app.world_mut().get_mut::<BotInput>(e).unwrap().0 = PlayerInput {
            move_dir: Vec2::new(0.0, -1.0),
            aim: Some(Vec2::new(0.0, -1.0)),
            ..default()
        };
        (0..90)
            .map(|_| {
                app.update();
                pos(app, e)
            })
            .collect()
    }

    /// Неподвижная преграда мира с центром на земле в (x, z).
    fn world_body(app: &App, x: f32, z: f32, lift: f32, collider: Collider, body: RigidBody) -> impl Bundle {
        let y = app.world().resource::<Terrain>().height(x, z) + lift;
        let layers = if body == RigidBody::Dynamic {
            crate::physics::dynamic_layers()
        } else {
            crate::physics::world_layers()
        };
        (body, collider, layers, Transform::from_xyz(x, y, z))
    }

    /// По голой земле зомби идёт дешёвым шагом, но стену не проходит.
    #[test]
    fn zombie_stops_at_wall() {
        let mut app = test_app();
        let wall = world_body(&app, 0.0, -6.0, 1.0, Collider::cuboid(6.0, 4.0, 0.2), RigidBody::Static);
        let path = run_into(&mut app, 0.0, wall);
        for p in &path {
            assert!(p.z > -6.0 + 0.1 + BODY_RADIUS - 0.05, "прошёл сквозь стену: {p}");
        }
        assert!(path.last().unwrap().z < -5.0, "не дошёл до стены: {}", path.last().unwrap());
    }

    /// Ствол дерева на пути: сквозь него не проходит (обходит боком или упирается).
    #[test]
    fn zombie_does_not_pass_through_trunk() {
        let mut app = test_app();
        let trunk = world_body(&app, 0.0, -6.0, 1.0, Collider::cylinder(0.25, 4.0), RigidBody::Static);
        let path = run_into(&mut app, 0.05, trunk);
        for p in &path {
            let d = p.xz().distance(Vec2::new(0.0, -6.0));
            assert!(d > 0.25 + BODY_RADIUS - 0.05, "в стволе: {p}, {d} м от оси");
        }
    }

    /// Машина (тело, которое двигает физика) на пути: сквозь неё не проходит.
    #[test]
    fn zombie_does_not_pass_through_car() {
        let mut app = test_app();
        let car = world_body(&app, 0.0, -6.0, 0.9, Collider::cuboid(4.0, 1.4, 2.0), RigidBody::Dynamic);
        let path = run_into(&mut app, 0.0, car);
        for p in &path {
            assert!(p.z > -7.0 + BODY_RADIUS - 0.05, "прошёл сквозь машину: {p}");
        }
    }

    /// Зомби не заходит в глубокую воду, а до неё идёт дешёвым шагом.
    #[test]
    fn zombie_stops_at_deep_water() {
        use crate::water::water_at;
        use worldgen::terrain::GRID_STEP;
        let mut app = test_app();
        let terrain = app.world().resource::<Terrain>().clone();
        // Озеро к югу от z = -20: уровень на 1,5 м выше земли у берега.
        let n = terrain.points as i64;
        let origin = -((terrain.points - 1) as f32) * GRID_STEP / 2.0;
        let cells = (0..n * n)
            .filter(|i| {
                let (x, z) = (origin + (i % n) as f32 * GRID_STEP, origin + (i / n) as f32 * GRID_STEP);
                x.abs() <= 40.0 && z <= -24.0
            })
            .map(|i| i as u32)
            .collect();
        let level = terrain.height(0.0, -24.0) + 1.5;
        let plan = crate::terrain::Plan::new(
            worldgen::plan::WorldPlan {
                lakes: vec![worldgen::plan::LakeWater { level, cells }],
                ..default()
            },
            &terrain,
        );
        app.insert_resource(plan.clone());
        let e = spawn_zombie(&mut app, 0.0, 0.0, 0.0);
        app.world_mut().get_mut::<BotInput>(e).unwrap().0 = PlayerInput {
            move_dir: Vec2::new(0.0, -1.0),
            aim: Some(Vec2::new(0.0, -1.0)),
            ..default()
        };
        let mut reached_shore = false;
        for _ in 0..(12.0 * crate::TICK_HZ) as usize {
            app.update();
            let p = pos(&app, e);
            let depth = water_at(&terrain, &plan, p.x, p.z).map_or(0.0, |w| w.depth);
            assert!(depth <= ZOMBIE_MAX_DEPTH + 0.05, "зашёл в воду: {p}, глубина {depth}");
            reached_shore |= water_at(&terrain, &plan, p.x, p.z - 0.5).is_some();
        }
        assert!(reached_shore, "не дошёл до воды: {}", pos(&app, e));
    }
}
