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
use crate::layers::GameLayer;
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

pub use crate::action::Action;

/// Высота объёма тела во время действия, если она не такая, как у позы.
fn action_body_height(action: Action) -> Option<f32> {
    match action {
        Action::Roll | Action::Slide => Some(CROUCHING_HEIGHT),
        _ => None,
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
#[require(Character)]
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
    let height = action.and_then(action_body_height).unwrap_or(match stance {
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
/// Что механики разрешают персонажу на этом тике. Механики (выносливость,
/// травмы...) заполняют его в [`MoveSet::Limits`], шаг движения только
/// читает; в [`MoveSet::Prepare`] он снова становится «можно всё, сил нет».
/// Нет компонента: то же, что по умолчанию (так у зомби).
#[derive(Component, Debug, Clone, Copy, PartialEq)]
pub struct MoveLimits {
    /// Можно бежать.
    pub can_sprint: bool,
    /// Сколько сил есть на действие ([`Action::effort_cost`]). Действие
    /// дороже не начинается.
    pub effort: f32,
}

impl Default for MoveLimits {
    fn default() -> Self {
        Self {
            can_sprint: true,
            effort: 0.0,
        }
    }
}

/// Что персонаж сделал за этот тик (заполняет шаг движения): механики
/// читают в [`MoveSet::Apply`], например выносливость тратит силы.
/// В [`MoveSet::Prepare`] сбрасывается.
#[derive(Component, Debug, Default, Clone, Copy, PartialEq)]
pub struct MoveUsed {
    /// Шаг движения на этом тике был (не спит, не сидит в машине).
    pub stepped: bool,
    /// Бежал.
    pub sprinted: bool,
    /// Сколько сил ушло на начатое действие.
    pub effort: f32,
}

/// Части шага движения персонажей внутри фазы [`crate::tick::Tick::Move`].
/// Механики встают в `Limits` (до шага) и `Apply` (после).
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MoveSet {
    /// Ядро: ограничения снова по умолчанию.
    Prepare,
    /// Механики: заполняют [`MoveLimits`].
    Limits,
    /// Ядро: шаг движения ([`simulate_characters`]).
    Step,
    /// Ядро: толкание тел после шага ([`crate::crowd`]).
    Push,
    /// Механики: читают [`MoveUsed`].
    Apply,
}

/// Шаг движения персонажей: части по порядку, сброс ограничений, сам шаг.
pub fn plugin(app: &mut App) {
    app.configure_sets(
        FixedUpdate,
        (MoveSet::Prepare, MoveSet::Limits, MoveSet::Step, MoveSet::Push, MoveSet::Apply)
            .chain()
            .in_set(crate::tick::Tick::Move),
    )
    .add_systems(
        FixedUpdate,
        (
            reset_limits.in_set(MoveSet::Prepare),
            simulate_characters.in_set(MoveSet::Step),
        ),
    );
}

fn reset_limits(mut limits: Query<&mut MoveLimits>, mut used: Query<&mut MoveUsed>) {
    for mut l in &mut limits {
        *l = MoveLimits::default();
    }
    for mut u in &mut used {
        *u = MoveUsed::default();
    }
}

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
            Option<&MoveLimits>,
            Option<&mut MoveUsed>,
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
        let (player_input, bot_input, rest, state, facing, velocity, position, previous, handled, limits, used) = item;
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
            limits.copied().unwrap_or_default(),
            used,
        );
    });
}

mod step;
#[cfg(test)]
mod tests;

use step::*;
