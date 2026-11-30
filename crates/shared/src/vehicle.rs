//! Машины: кузов это одно твёрдое тело, колёса это лучи вниз с подвеской.
//!
//! Как и персонажа, машину считает наш код поверх запросов к физике Avian
//! ([`SpatialQuery`]): каждое колесо пускает луч вниз от точки крепления
//! подвески, пружина и амортизатор толкают кузов вверх, а шина в точке касания
//! держит машину от заноса, разгоняет и тормозит. Кузов это коробка с массой и
//! моментом инерции: на кочках он кренится, на скорости может подпрыгнуть,
//! на крутом склоне перевернуться. Углы и рёбра кузова упираются в землю
//! (и в другие машины), так что перевёрнутая машина лежит на крыше, а не
//! проваливается.
//!
//! Тот же код идёт на сервере и у водителя: у водителя машина предсказывается
//! (едет сразу по его кнопкам и сверяется с сервером), у остальных плавно
//! интерполируется. Пока водителя нет, машина стоит на ручнике и засыпает.
//!
//! Сесть и выйти решает только сервер ([`seat_requests`]): игрок жмёт кнопку,
//! сервер сажает его на свободное место (сначала водительское) или высаживает
//! рядом с дверью. Сидящий игрок не ходит ([`Seated`]), его место в мире это
//! место в машине (см. [`occupant_place`]).
//!
//! Все размеры, массы и силы в одном месте, чтобы их было легко подкручивать.

use avian3d::prelude::*;
use bevy::curve::{Curve, Ease, FunctionCurve, Interval};
use bevy::prelude::*;
use lightyear::prelude::Interpolated;
use lightyear::prelude::input::native::ActionState;
use serde::{Deserialize, Serialize};

use crate::input::PlayerInput;
use crate::movement::{
    Facing, MotionState, PreviousSim, SimPosition, Stance, Velocity, body_filter,
    body_shape,
};
use crate::physics::GameLayer;
use crate::terrain::Terrain;

// Размеры кузова, колёс и мест сняты с модели машины из набора Synty
// (tools/convert_synty_car.py печатает их при сборке car.glb). Поменял
// модель: поменяй и их, иначе колёса и люди окажутся не на своих местах.

/// Кузов: ширина, высота, длина, м. Коробка от днища до крыши, без зеркал.
pub const BODY_SIZE: Vec3 = Vec3::new(2.0, 1.64, 4.97);
/// Масса, кг.
pub const MASS: f32 = 1200.0;
/// Радиус колеса, м.
pub const WHEEL_RADIUS: f32 = 0.465;
/// Ширина колеса (только для картинки), м.
pub const WHEEL_WIDTH: f32 = 0.31;
/// Ход подвески: от точки крепления до центра колеса, когда колесо висит, м.
pub const SUSPENSION_REST: f32 = 0.5;
/// Жёсткость пружины, Н/м. Под весом машины пружина садится на ~13 см.
const SPRING: f32 = 22_000.0;
/// Амортизатор, Н·с/м.
const DAMPER: f32 = 2_600.0;
/// Колея (между левым и правым колесом) и база (между передним и задним), м.
const TRACK: f32 = 1.74;
const WHEELBASE: f32 = 2.94;
/// Высота точек крепления подвески от центра кузова, м. Под весом машины
/// центр колеса встаёт на 0.71 ниже центра кузова, как у модели.
const ANCHOR_Y: f32 = -0.345;

/// Сила мотора на двух задних колёсах на месте, Н. С ростом скорости падает
/// до нуля на [`MAX_SPEED`].
const ENGINE_FORCE: f32 = 6_500.0;
/// Наибольшая скорость вперёд и назад, м/с (108 и 25 км/ч).
pub const MAX_SPEED: f32 = 30.0;
const MAX_REVERSE_SPEED: f32 = 7.0;
/// Тормоз на все четыре колеса вместе, Н.
const BRAKE_FORCE: f32 = 14_000.0;
/// Ручник на задние колёса вместе, Н.
const HANDBRAKE_FORCE: f32 = 9_000.0;
/// Сцепление шины с землёй: сила трения не больше этого, умноженного на вес
/// на колесе.
const GRIP: f32 = 1.1;
/// На ручнике задние колёса держат вбок слабее (машину заносит).
const HANDBRAKE_GRIP: f32 = 0.45;
/// Какую долю бокового скольжения шина гасит за один подшаг (0..1).
const SIDE_STIFFNESS: f32 = 0.35;
/// Сопротивление качению, Н на м/с, на колесо.
const ROLLING_RESISTANCE: f32 = 25.0;
/// Сопротивление воздуха: сила = это × скорость², Н.
const AIR_DRAG: f32 = 0.45;
/// Угол поворота передних колёс на месте и на большой скорости, рад.
const MAX_STEER: f32 = 0.6;
const MAX_STEER_FAST: f32 = 0.16;
/// Скорость, на которой руль уже поворачивается только на [`MAX_STEER_FAST`], м/с.
const STEER_FAST_SPEED: f32 = 25.0;
/// Как быстро крутится руль, рад/с.
const STEER_RATE: f32 = 2.5;
/// Подшагов физики на один тик: пружины жёсткие, тик 1/30 с для них крупный.
const SUBSTEPS: u32 = 4;
/// Центр масс в координатах кузова: ниже середины коробки (мотор, рама,
/// днище тяжёлые), иначе машина опрокидывалась бы в каждом повороте.
/// Около 0.53 м над землёй, как было у прежней коробки.
const CENTER_OF_MASS: Vec3 = Vec3::new(0.0, -0.65, 0.0);
/// Стабилизатор поперечной устойчивости, Н/м: меньше крен в поворотах.
const ANTI_ROLL: f32 = 9_000.0;
/// Отскок кузова от земли (0 = не отскакивает) и трение кузова о землю.
const BODY_BOUNCE: f32 = 0.1;
const BODY_FRICTION: f32 = 0.6;
/// Медленнее этого (и линейно, и при вращении) машина без водителя засыпает.
const SLEEP_SPEED: f32 = 0.05;

/// С какого расстояния до кузова можно сесть, м.
pub const ENTER_DISTANCE: f32 = 2.5;
/// Мест в машине: водитель и три пассажира.
pub const SEATS: usize = 4;

/// Колёса: 0 передний левый, 1 передний правый, 2 задний левый, 3 задний правый.
/// Вперёд у машины это -Z (как у всего в Bevy), влево это -X.
pub const WHEELS: usize = 4;

/// Точка крепления подвески колеса, в координатах кузова.
pub fn wheel_anchor(wheel: usize) -> Vec3 {
    let x = if wheel % 2 == 0 { -TRACK / 2.0 } else { TRACK / 2.0 };
    let z = if wheel < 2 { -WHEELBASE / 2.0 } else { WHEELBASE / 2.0 };
    Vec3::new(x, ANCHOR_Y, z)
}

/// Колесо поворачивается рулём.
pub fn is_front(wheel: usize) -> bool {
    wheel < 2
}

/// Где сидит человек на месте `seat` (0 = водитель), в координатах кузова:
/// точка, на которой стоят его ступни. Водитель слева спереди.
pub fn seat_offset(seat: u8) -> Vec3 {
    let x = if seat % 2 == 0 { -0.42 } else { 0.42 };
    let z = if seat < 2 { -0.1 } else { 0.95 };
    Vec3::new(x, -BODY_SIZE.y / 2.0 + 0.08, z)
}

/// Машина. Создаёт её сервер, клиентам она приходит по сети.
#[derive(Component, Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
#[require(VehicleState, PreviousVehicle)]
pub struct Vehicle;

/// Состояние машины в симуляции. Идёт по сети: у водителя предсказывается,
/// у остальных интерполируется.
#[derive(Component, Debug, Clone, Copy, PartialEq, Reflect, Serialize, Deserialize)]
pub struct VehicleState {
    /// Центр кузова, мир.
    pub position: Vec3,
    pub rotation: Quat,
    /// Скорость, м/с, и вращение, рад/с, в мире.
    pub linear: Vec3,
    pub angular: Vec3,
    /// Угол поворота передних колёс, рад. Больше нуля = влево.
    pub steer: f32,
    /// Длина подвески каждого колеса, м (от крепления до центра колеса).
    pub suspension: [f32; WHEELS],
    /// Стоит без водителя и не движется: не считается, пока не сядет водитель.
    pub asleep: bool,
}

impl Default for VehicleState {
    fn default() -> Self {
        Self::parked(Vec3::ZERO, Quat::IDENTITY)
    }
}

impl VehicleState {
    /// Машина стоит здесь и пока не движется.
    pub fn parked(position: Vec3, rotation: Quat) -> Self {
        Self {
            position,
            rotation,
            linear: Vec3::ZERO,
            angular: Vec3::ZERO,
            steer: 0.0,
            suspension: [SUSPENSION_REST; WHEELS],
            asleep: false,
        }
    }

    /// Куда смотрит перёд машины, мир.
    pub fn forward(&self) -> Vec3 {
        self.rotation * Vec3::NEG_Z
    }

    /// Скорость вперёд (меньше нуля = едет назад), м/с.
    pub fn forward_speed(&self) -> f32 {
        self.linear.dot(self.forward())
    }

    /// Точка в координатах кузова -> мир.
    pub fn to_world(&self, local: Vec3) -> Vec3 {
        self.position + self.rotation * local
    }
}

impl Ease for VehicleState {
    fn interpolating_curve_unbounded(start: Self, end: Self) -> impl Curve<Self> {
        FunctionCurve::new(Interval::UNIT, move |t| {
            let mut suspension = start.suspension;
            for (s, e) in suspension.iter_mut().zip(end.suspension) {
                *s += (e - *s) * t;
            }
            VehicleState {
                position: start.position.lerp(end.position, t),
                rotation: start.rotation.slerp(end.rotation, t),
                linear: start.linear.lerp(end.linear, t),
                angular: start.angular.lerp(end.angular, t),
                steer: start.steer + (end.steer - start.steer) * t,
                suspension,
                asleep: end.asleep,
            }
        })
    }
}

/// Положение машины на прошлом тике, для плавной картинки между тиками.
/// По сети не передаётся.
#[derive(Component, Debug, Clone, Copy, PartialEq, Default)]
pub struct PreviousVehicle {
    pub position: Vec3,
    pub rotation: Quat,
    pub steer: f32,
    pub suspension: [f32; WHEELS],
}

impl PreviousVehicle {
    fn of(state: &VehicleState) -> Self {
        Self {
            position: state.position,
            rotation: state.rotation,
            steer: state.steer,
            suspension: state.suspension,
        }
    }
}

/// Игрок сидит в машине `vehicle` на месте `seat` (0 = водитель).
/// Пока сидит, сам не ходит и ни во что не упирается.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seated {
    #[entities]
    pub vehicle: Entity,
    pub seat: u8,
}

impl Seated {
    pub fn is_driver(&self) -> bool {
        self.seat == 0
    }
}

/// До какого значения счётчика «сесть / выйти» сервер уже дошёл
/// (см. [`crate::Presses`]). Только на сервере.
#[derive(Component, Debug, Clone, Copy, PartialEq, Default)]
pub struct HandledUse(pub Option<u8>);

/// Шаги машин в `FixedUpdate`: сначала сесть и выйти (сервер), потом ехать.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub enum VehicleSystems {
    Seats,
    Drive,
}

pub struct VehiclePlugin;

impl Plugin for VehiclePlugin {
    fn build(&self, app: &mut App) {
        app.add_observer(add_body)
            .configure_sets(
                FixedUpdate,
                (VehicleSystems::Seats, VehicleSystems::Drive).chain(),
            )
            .add_systems(
                FixedUpdate,
                simulate_vehicles.in_set(VehicleSystems::Drive),
            )
            .add_systems(
                FixedPostUpdate,
                place_colliders.before(PhysicsSystems::First),
            );
    }
}

/// Машина получает тело в мире физики: в неё упираются персонажи, её лучи и
/// углы кузова упираются в другие машины.
fn add_body(trigger: On<Add<Vehicle>>, states: Query<&VehicleState>, mut commands: Commands) {
    let state = states.get(trigger.entity).copied().unwrap_or_default();
    commands.entity(trigger.entity).insert((
        RigidBody::Kinematic,
        Collider::cuboid(BODY_SIZE.x, BODY_SIZE.y, BODY_SIZE.z),
        CollisionLayers::new(GameLayer::World, LayerMask::ALL),
        Position(state.position),
        Rotation(state.rotation),
        Transform::from_translation(state.position).with_rotation(state.rotation),
    ));
}

/// Тело машины в физике стоит там же, где машина в симуляции.
fn place_colliders(
    mut vehicles: Query<(&VehicleState, &mut Position, &mut Rotation), With<Vehicle>>,
) {
    for (state, mut position, mut rotation) in &mut vehicles {
        if position.0 != state.position {
            position.0 = state.position;
        }
        if rotation.0 != state.rotation {
            rotation.0 = state.rotation;
        }
    }
}

/// Земля (или другая машина) на луче: расстояние и нормаль. Сначала физика;
/// если кусок земли в физике ещё не появился, ищем по самому рельефу.
fn ground_ray(
    spatial: &SpatialQuery,
    terrain: Option<&Terrain>,
    origin: Vec3,
    dir: Dir3,
    max: f32,
    filter: &SpatialQueryFilter,
) -> Option<(f32, Vec3)> {
    let hit = spatial
        .cast_ray(origin, dir, max, true, filter)
        .map(|h| (h.distance, h.normal));
    let terrain = terrain?;
    let below = |p: Vec3| p.y < terrain.height(p.x, p.z);
    // Рельеф: первая точка луча под землёй, уточнённая делением пополам.
    let steps = 8;
    let mut lo = 0.0;
    let mut found = None;
    if below(origin) {
        found = Some(0.0);
    } else {
        for i in 1..=steps {
            let t = max * i as f32 / steps as f32;
            if below(origin + *dir * t) {
                let mut hi = t;
                for _ in 0..8 {
                    let mid = (lo + hi) / 2.0;
                    if below(origin + *dir * mid) {
                        hi = mid;
                    } else {
                        lo = mid;
                    }
                }
                found = Some(hi);
                break;
            }
            lo = t;
        }
    }
    let from_terrain = found.map(|t| {
        let p = origin + *dir * t;
        (t, terrain_normal(terrain, p))
    });
    match (hit, from_terrain) {
        (Some(a), Some(b)) => Some(if a.0 <= b.0 { a } else { b }),
        (a, b) => a.or(b),
    }
}

/// Нормаль рельефа в точке.
fn terrain_normal(terrain: &Terrain, p: Vec3) -> Vec3 {
    let e = 0.25;
    let dx = terrain.height(p.x + e, p.z) - terrain.height(p.x - e, p.z);
    let dz = terrain.height(p.x, p.z + e) - terrain.height(p.x, p.z - e);
    Vec3::new(-dx, 2.0 * e, -dz).normalize()
}

/// Момент инерции коробки в координатах кузова.
fn body_inertia() -> Vec3 {
    let s = BODY_SIZE * BODY_SIZE;
    Vec3::new(s.y + s.z, s.x + s.z, s.x + s.y) * (MASS / 12.0)
}

/// Как вращение откликается на момент силы (в мире): I⁻¹ · v.
fn apply_inv_inertia(rotation: Quat, v: Vec3) -> Vec3 {
    let local = rotation.inverse() * v;
    rotation * (local / body_inertia())
}

/// Точки кузова, которыми он упирается в землю: углы и середины длинных рёбер.
fn contact_points() -> impl Iterator<Item = Vec3> {
    let h = BODY_SIZE / 2.0;
    let corners = (0..8).map(move |i| {
        Vec3::new(
            if i & 1 == 0 { -h.x } else { h.x },
            if i & 2 == 0 { -h.y } else { h.y },
            if i & 4 == 0 { -h.z } else { h.z },
        )
    });
    let middles = (0..4).map(move |i| {
        Vec3::new(
            if i & 1 == 0 { -h.x } else { h.x },
            if i & 2 == 0 { -h.y } else { h.y },
            0.0,
        )
    });
    corners.chain(middles)
}

/// Что жмёт водитель: руль (-1 влево .. 1 вправо), газ (1 вперёд, -1 назад), ручник.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DriveInput {
    pub steer: f32,
    pub throttle: f32,
    pub handbrake: bool,
}

impl DriveInput {
    pub fn from_player(input: &PlayerInput) -> Self {
        Self {
            steer: input.drive.x.clamp(-1.0, 1.0),
            throttle: input.drive.y.clamp(-1.0, 1.0),
            handbrake: input.handbrake,
        }
    }

    /// Водителя нет: машина стоит на ручнике.
    pub fn parked() -> Self {
        Self {
            handbrake: true,
            ..default()
        }
    }
}

/// Один тик для всех машин, которые считает этот процесс: на сервере для всех,
/// у клиента для той, которой он сам рулит (предсказание).
pub fn simulate_vehicles(
    time: Res<Time>,
    terrain: Option<Res<Terrain>>,
    spatial: SpatialQuery,
    mut vehicles: Query<
        (Entity, &mut VehicleState, &mut PreviousVehicle),
        (With<Vehicle>, Without<Interpolated>),
    >,
    drivers: Query<(&Seated, &ActionState<PlayerInput>)>,
) {
    let dt = time.delta_secs();
    if dt <= 0.0 {
        return;
    }
    for (entity, mut state, mut previous) in &mut vehicles {
        let input = drivers
            .iter()
            .find(|(seated, _)| seated.vehicle == entity && seated.is_driver())
            .map(|(_, input)| DriveInput::from_player(&input.0));
        if state.asleep && input.is_none() {
            let now = PreviousVehicle::of(&state);
            if *previous != now {
                *previous = now;
            }
            continue;
        }
        *previous = PreviousVehicle::of(&state);
        let filter = SpatialQueryFilter::from_mask(GameLayer::World).with_excluded_entities([entity]);
        step_vehicle(
            &mut state,
            input.unwrap_or_else(DriveInput::parked),
            dt,
            &spatial,
            terrain.as_deref(),
            &filter,
        );
        state.asleep = input.is_none()
            && state.linear.length() < SLEEP_SPEED
            && state.angular.length() < SLEEP_SPEED;
        if state.asleep {
            state.linear = Vec3::ZERO;
            state.angular = Vec3::ZERO;
        }
    }
}

/// Один тик одной машины.
pub fn step_vehicle(
    state: &mut VehicleState,
    input: DriveInput,
    dt: f32,
    spatial: &SpatialQuery,
    terrain: Option<&Terrain>,
    filter: &SpatialQueryFilter,
) {
    // --- Руль: на скорости поворачивается меньше ---
    let speed = state.forward_speed();
    let fast = (speed.abs() / STEER_FAST_SPEED).min(1.0);
    let max_steer = MAX_STEER + (MAX_STEER_FAST - MAX_STEER) * fast;
    let target = -input.steer * max_steer;
    let turn = (target - state.steer).clamp(-STEER_RATE * dt, STEER_RATE * dt);
    state.steer += turn;

    // --- Газ, тормоз, задний ход ---
    // Жмём против хода (вперёд, пока катимся назад, и наоборот) = тормоз.
    let (drive, brake) = if input.throttle > 0.05 {
        if speed < -1.0 {
            (0.0, input.throttle)
        } else {
            let falloff = (1.0 - speed / MAX_SPEED).clamp(0.0, 1.0);
            (input.throttle * ENGINE_FORCE * falloff, 0.0)
        }
    } else if input.throttle < -0.05 {
        if speed > 1.0 {
            (0.0, -input.throttle)
        } else {
            let falloff = (1.0 - (-speed) / MAX_REVERSE_SPEED).clamp(0.0, 1.0);
            (input.throttle * ENGINE_FORCE * 0.6 * falloff, 0.0)
        }
    } else {
        (0.0, 0.0)
    };

    let h = dt / SUBSTEPS as f32;
    let quarter_mass = MASS / WHEELS as f32;
    for _ in 0..SUBSTEPS {
        let mut force = Vec3::NEG_Y * crate::movement::GRAVITY * MASS;
        let mut torque = Vec3::ZERO;
        let up = state.rotation * Vec3::Y;
        let Ok(down) = Dir3::new(-up) else { return };

        let com = state.to_world(CENTER_OF_MASS);

        // Сначала все лучи: стабилизатору нужно сжатие обоих колёс оси.
        let mut hits = [None; WHEELS];
        let mut compression = [0.0; WHEELS];
        for wheel in 0..WHEELS {
            let anchor = state.to_world(wheel_anchor(wheel));
            let reach = SUSPENSION_REST + WHEEL_RADIUS;
            hits[wheel] = ground_ray(spatial, terrain, anchor, down, reach, filter)
                .map(|(distance, normal)| (anchor, distance, normal));
            if let Some((_, distance, _)) = hits[wheel] {
                compression[wheel] = SUSPENSION_REST - (distance - WHEEL_RADIUS).max(0.0);
            }
        }

        for wheel in 0..WHEELS {
            let Some((anchor, distance, normal)) = hits[wheel] else {
                state.suspension[wheel] = SUSPENSION_REST;
                continue;
            };
            let length = (distance - WHEEL_RADIUS).max(0.0);
            let rate = (state.suspension[wheel] - length) / h;
            state.suspension[wheel] = length;
            // Стабилизатор: колесо, сжатое сильнее соседа по оси, давит сильнее.
            let other = wheel ^ 1;
            let anti_roll = ANTI_ROLL * (compression[wheel] - compression[other]);
            let spring = (SPRING * compression[wheel] + DAMPER * rate + anti_roll).max(0.0);

            let contact = anchor + *down * distance;
            let r = contact - com;
            let point_velocity = state.linear + state.angular.cross(r);

            // Оси шины по земле: куда катится колесо и вбок.
            let mut heading = state.rotation * Vec3::NEG_Z;
            if is_front(wheel) {
                heading = Quat::from_axis_angle(up, state.steer) * heading;
            }
            let along = (heading - normal * heading.dot(normal)).normalize_or_zero();
            let side = normal.cross(along).normalize_or_zero();
            let v_along = point_velocity.dot(along);
            let v_side = point_velocity.dot(side);

            let rear = !is_front(wheel);
            let mut side_grip = 1.0;
            let mut long = 0.0;
            // Мотор на задние колёса.
            if rear {
                long += drive / 2.0;
            }
            // Тормоз: не сильнее, чем нужно, чтобы встать (иначе дёргается).
            let mut brake_force = brake * BRAKE_FORCE / WHEELS as f32;
            if rear && input.handbrake {
                brake_force += HANDBRAKE_FORCE / 2.0;
                side_grip = HANDBRAKE_GRIP;
            }
            let stop = v_along.abs() * quarter_mass / h;
            long -= v_along.signum() * brake_force.min(stop);
            long -= v_along * ROLLING_RESISTANCE;
            // Вбок шина гасит часть скольжения за подшаг.
            let lateral = -v_side * quarter_mass / h * SIDE_STIFFNESS;

            let load = spring;
            let mut tyre = along * long + side * lateral;
            let limit = GRIP * load * side_grip;
            if tyre.length() > limit {
                tyre = tyre.normalize_or_zero() * limit;
            }

            let total = up * spring + tyre;
            force += total;
            torque += r.cross(total);
        }

        // Сопротивление воздуха.
        force -= state.linear * state.linear.length() * AIR_DRAG;

        state.linear += force / MASS * h;
        state.angular += apply_inv_inertia(state.rotation, torque) * h;
        // Тело движется и вращается вокруг центра масс.
        let com = com + state.linear * h;
        let turn = state.angular * h;
        if turn.length_squared() > 0.0 {
            state.rotation = (Quat::from_scaled_axis(turn) * state.rotation).normalize();
        }
        state.position = com - state.rotation * CENTER_OF_MASS;

        body_contacts(state, spatial, terrain, filter);
    }

    // За краем мира ничего нет: дальше края не пускаем.
    if let Some(terrain) = terrain {
        let clamped = terrain.clamp_to_map(state.position.xz());
        if clamped != state.position.xz() {
            state.position.x = clamped.x;
            state.position.z = clamped.y;
            state.linear.x = 0.0;
            state.linear.z = 0.0;
        }
    }
}

/// Углы и рёбра кузова не уходят в землю: выталкиваем и гасим скорость в землю.
fn body_contacts(
    state: &mut VehicleState,
    spatial: &SpatialQuery,
    terrain: Option<&Terrain>,
    filter: &SpatialQueryFilter,
) {
    for local in contact_points() {
        let point = state.to_world(local);
        let offset = point - state.position;
        let length = offset.length();
        let Ok(dir) = Dir3::new(offset) else { continue };
        let Some((distance, normal)) = ground_ray(spatial, terrain, state.position, dir, length, filter)
        else {
            continue;
        };
        let depth = (length - distance) * (-dir.dot(normal)).max(0.0);
        if depth <= 0.0 {
            continue;
        }
        state.position += normal * depth;
        let r = state.position + *dir * distance - state.to_world(CENTER_OF_MASS);
        let v = state.linear + state.angular.cross(r);
        let vn = v.dot(normal);
        if vn >= 0.0 {
            continue;
        }
        let rn = r.cross(normal);
        let k = 1.0 / MASS + normal.dot(apply_inv_inertia(state.rotation, rn).cross(r));
        let j = -(1.0 + BODY_BOUNCE) * vn / k;
        let tangent = v - normal * vn;
        let mut impulse = normal * j;
        if let Ok(t) = Dir3::new(tangent) {
            let rt = r.cross(*t);
            let kt = 1.0 / MASS + t.dot(apply_inv_inertia(state.rotation, rt).cross(r));
            let jt = (tangent.length() / kt).min(BODY_FRICTION * j);
            impulse -= *t * jt;
        }
        state.linear += impulse / MASS;
        state.angular += apply_inv_inertia(state.rotation, r.cross(impulse));
    }
}

/// Где игрок на самом деле: сидящий там, где его место в машине, остальные
/// там, где стоят. Пока игрок сидит, его [`SimPosition`] не меняется.
pub fn occupant_place(
    position: &SimPosition,
    seated: Option<&Seated>,
    vehicles: &Query<&VehicleState, With<Vehicle>>,
) -> Vec3 {
    seated
        .and_then(|s| vehicles.get(s.vehicle).ok().map(|v| v.to_world(seat_offset(s.seat))))
        .unwrap_or(position.0)
}

/// Расстояние от точки до кузова (0 = внутри).
fn distance_to_body(state: &VehicleState, point: Vec3) -> f32 {
    let local = state.rotation.inverse() * (point - state.position);
    let h = BODY_SIZE / 2.0;
    (local.abs() - h).max(Vec3::ZERO).length()
}

/// Сервер: игрок нажал «сесть / выйти». Сидит = выходит рядом с машиной.
/// Стоит рядом с машиной = садится на свободное место, сначала за руль.
pub fn seat_requests(
    mut players: Query<
        (
            Entity,
            &ActionState<PlayerInput>,
            &mut HandledUse,
            Option<&Seated>,
            &mut SimPosition,
            &mut PreviousSim,
            &mut Velocity,
            &mut MotionState,
            &mut Facing,
        ),
        With<crate::Player>,
    >,
    mut vehicles: Query<(Entity, &mut VehicleState), With<Vehicle>>,
    terrain: Option<Res<Terrain>>,
    spatial: SpatialQuery,
    mut commands: Commands,
) {
    // Кто где сидит (до нажатий этого тика).
    let mut taken: Vec<(Entity, u8)> = players
        .iter()
        .filter_map(|p| p.3.map(|s| (s.vehicle, s.seat)))
        .collect();

    for (player, input, mut handled, seated, mut position, mut previous, mut velocity, mut motion, mut facing) in
        &mut players
    {
        let counter = input.0.presses.use_vehicle;
        let Some(before) = handled.0.replace(counter) else {
            continue;
        };
        if before == counter {
            continue;
        }

        if let Some(seated) = seated {
            // --- Выйти ---
            let Ok((_, state)) = vehicles.get(seated.vehicle) else {
                commands.entity(player).remove::<Seated>();
                continue;
            };
            let feet = exit_spot(&state, seated.seat, &spatial, terrain.as_deref());
            position.0 = feet;
            *previous = PreviousSim {
                position: feet,
                facing: facing.0,
            };
            let f = state.forward();
            facing.0 = Vec2::new(f.x, f.z).normalize_or(facing.0);
            velocity.0 = Vec3::ZERO;
            *motion = MotionState {
                ground_up: Vec3::Y,
                ..default()
            };
            taken.retain(|&(v, s)| !(v == seated.vehicle && s == seated.seat));
            commands.entity(player).remove::<Seated>();
            continue;
        }

        // --- Сесть в ближайшую машину рядом ---
        let feet = position.0;
        let chest = feet + Vec3::Y * 1.0;
        let nearest = vehicles
            .iter()
            .map(|(e, s)| (e, distance_to_body(&s, chest)))
            .filter(|(_, d)| *d <= ENTER_DISTANCE)
            .min_by(|a, b| a.1.total_cmp(&b.1));
        let Some((vehicle, _)) = nearest else { continue };
        let Some(seat) = (0..SEATS as u8).find(|s| !taken.contains(&(vehicle, *s))) else {
            continue;
        };
        taken.push((vehicle, seat));
        velocity.0 = Vec3::ZERO;
        *motion = MotionState {
            ground_up: Vec3::Y,
            ..default()
        };
        if seat == 0
            && let Ok((_, mut state)) = vehicles.get_mut(vehicle)
        {
            state.asleep = false;
        }
        commands.entity(player).insert(Seated { vehicle, seat });
    }
}

/// Куда встаёт вышедший: у своей двери, если там свободно, иначе с другой
/// стороны, спереди, сзади; если всё занято, на крышу.
fn exit_spot(state: &VehicleState, seat: u8, spatial: &SpatialQuery, terrain: Option<&Terrain>) -> Vec3 {
    let side = if seat % 2 == 0 { -1.0 } else { 1.0 };
    let z = seat_offset(seat).z;
    let out = BODY_SIZE.x / 2.0 + 0.6;
    let candidates = [
        Vec3::new(side * out, 0.0, z),
        Vec3::new(-side * out, 0.0, z),
        Vec3::new(0.0, 0.0, -BODY_SIZE.z / 2.0 - 0.7),
        Vec3::new(0.0, 0.0, BODY_SIZE.z / 2.0 + 0.7),
    ];
    // Только поворот вокруг вертикали: перевёрнутая машина высаживает рядом, а не в землю.
    let f = state.forward();
    let yaw = Quat::from_rotation_arc(Vec3::NEG_Z, Vec3::new(f.x, 0.0, f.z).normalize_or(Vec3::NEG_Z));
    let (shape, offset, rotation) = body_shape(Stance::Standing, None, Vec2::Y, Vec3::Y);
    let filter = body_filter();
    for local in candidates {
        let mut p = state.position + yaw * local;
        // Земля под точкой: луч сверху вниз.
        let top = p + Vec3::Y * 3.0;
        let ground = spatial
            .cast_ray(top, Dir3::NEG_Y, 10.0, true, &filter)
            .map(|h| top.y - h.distance);
        let height = match (ground, terrain) {
            (Some(g), Some(t)) => g.max(t.height(p.x, p.z)),
            (Some(g), None) => g,
            (None, Some(t)) => t.height(p.x, p.z),
            (None, None) => p.y - 0.5,
        };
        p.y = height;
        if let Some(t) = terrain {
            let c = t.clamp_to_map(p.xz());
            if c != p.xz() {
                continue;
            }
        }
        let center = p + offset + Vec3::Y * 0.15;
        let blocked = !spatial.shape_intersections(&shape, center, rotation, &filter).is_empty();
        if !blocked {
            return p;
        }
    }
    state.position + Vec3::Y * (BODY_SIZE.y / 2.0 + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::physics::WorldPhysicsPlugin;
    use crate::terrain::{TerrainSettings, generate};
    use crate::{Player, Presses};
    use bevy::time::TimeUpdateStrategy;

    fn test_app() -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, WorldPhysicsPlugin, VehiclePlugin))
            .insert_resource(Time::<Fixed>::from_hz(crate::TICK_HZ))
            .insert_resource(TimeUpdateStrategy::ManualDuration(crate::TICK_DURATION))
            .insert_resource(Terrain::new(generate(&TerrainSettings::new(31337, 512))))
            .add_systems(
                FixedUpdate,
                (
                    seat_requests.in_set(VehicleSystems::Seats),
                    (crate::simulate_characters, crate::crowd::push_bodies)
                        .chain()
                        .after(VehicleSystems::Drive),
                ),
            );
        app.finish();
        app.cleanup();
        app
    }

    fn ground(app: &App, x: f32, z: f32) -> f32 {
        app.world().resource::<Terrain>().height(x, z)
    }

    fn spawn_car(app: &mut App, x: f32, z: f32, yaw: f32) -> Entity {
        let y = ground(app, x, z) + 1.2;
        let state = VehicleState::parked(Vec3::new(x, y, z), Quat::from_rotation_y(yaw));
        app.world_mut().spawn((Vehicle, state)).id()
    }

    fn spawn_player(app: &mut App, x: f32, z: f32) -> Entity {
        let y = ground(app, x, z);
        app.world_mut()
            .spawn((
                Player,
                SimPosition(Vec3::new(x, y, z)),
                ActionState(PlayerInput::default()),
                HandledUse::default(),
            ))
            .id()
    }

    fn state(app: &App, car: Entity) -> VehicleState {
        *app.world().get::<VehicleState>(car).unwrap()
    }

    fn set_input(app: &mut App, player: Entity, f: impl FnOnce(&mut PlayerInput)) {
        let mut input = app.world_mut().get_mut::<ActionState<PlayerInput>>(player).unwrap();
        f(&mut input.0);
    }

    fn press_use(app: &mut App, player: Entity) {
        set_input(app, player, |i| i.presses.press_use_vehicle());
        app.update();
    }

    fn run(app: &mut App, seconds: f32) {
        for _ in 0..(seconds * crate::TICK_HZ as f32) as usize {
            app.update();
        }
    }

    /// Поставленная машина падает на колёса, встаёт на подвеску ровно,
    /// никуда не катится и засыпает.
    #[test]
    fn parked_car_settles_and_sleeps() {
        let mut app = test_app();
        let car = spawn_car(&mut app, 20.0, 20.0, 0.3);
        run(&mut app, 4.0);
        let s = state(&app, car);
        let floor = ground(&app, s.position.x, s.position.z);
        let clearance = s.position.y - BODY_SIZE.y / 2.0 - floor;
        assert!(clearance > 0.25 && clearance < 0.8, "клиренс {clearance}");
        assert!((s.rotation * Vec3::Y).y > 0.95, "кузов перекошен");
        assert!(s.position.xz().distance(Vec2::new(20.0, 20.0)) < 0.3, "укатилась: {}", s.position);
        assert!(s.asleep, "не уснула: {:?} {:?}", s.linear, s.angular);
        for l in s.suspension {
            assert!(l > 0.2 && l < SUSPENSION_REST, "подвеска {l}");
        }
    }

    /// Сесть за руль, разогнаться, повернуть вправо, затормозить, выйти.
    #[test]
    fn drive_turn_brake_and_exit() {
        let mut app = test_app();
        let car = spawn_car(&mut app, 0.0, 0.0, 0.0);
        let player = spawn_player(&mut app, -2.0, 0.0);
        run(&mut app, 2.0);
        press_use(&mut app, player);
        app.update();
        let seated = *app.world().get::<Seated>(player).expect("не сел");
        assert_eq!(seated, Seated { vehicle: car, seat: 0 });

        // Газ: за 5 с больше 10 м/с, вперёд (в -Z), колёсами на земле.
        set_input(&mut app, player, |i| i.drive = Vec2::new(0.0, 1.0));
        run(&mut app, 5.0);
        let s = state(&app, car);
        let speed = s.forward_speed();
        assert!(speed > 10.0, "скорость {speed}");
        assert!(s.position.z < -20.0, "уехала не туда: {}", s.position);
        assert!((s.rotation * Vec3::Y).y > 0.8, "перевернулась");

        // Руль вправо: перёд поворачивает к +X.
        let before = s.forward();
        set_input(&mut app, player, |i| i.drive = Vec2::new(1.0, 0.5));
        run(&mut app, 1.5);
        let after = state(&app, car).forward();
        let turned = before.xz().angle_to(after.xz());
        assert!(turned > 0.3, "не повернула вправо: {turned}");

        // Тормоз (назад на ходу) до остановки.
        set_input(&mut app, player, |i| i.drive = Vec2::new(0.0, -1.0));
        let mut ticks = 0;
        while state(&app, car).forward_speed() > 0.5 && ticks < 300 {
            app.update();
            ticks += 1;
        }
        assert!(ticks < 150, "тормозила {ticks} тиков");
        set_input(&mut app, player, |i| i.drive = Vec2::ZERO);
        run(&mut app, 1.0);

        // Выйти: игрок рядом с машиной, не в ней, на земле.
        press_use(&mut app, player);
        app.update();
        assert!(app.world().get::<Seated>(player).is_none(), "не вышел");
        let s = state(&app, car);
        let p = app.world().get::<SimPosition>(player).unwrap().0;
        let d = distance_to_body(&s, p + Vec3::Y);
        assert!(d > 0.2 && d < 2.0, "вышел на {d} м от кузова");
        assert!((p.y - ground(&app, p.x, p.z)).abs() < 0.1, "не на земле: {p}");
        // Без водителя стоит на ручнике и засыпает.
        run(&mut app, 3.0);
        let s = state(&app, car);
        assert!(s.asleep, "не уснула: {:?} {:?} {:?}", s.linear, s.angular, s.rotation * Vec3::Y);
    }

    /// Полный руль на скорости и долгая езда по холмам: машина не
    /// переворачивается и не теряет землю под колёсами.
    #[test]
    fn stays_upright_in_turns_and_on_hills() {
        let mut app = test_app();
        let car = spawn_car(&mut app, 0.0, 0.0, 0.0);
        let player = spawn_player(&mut app, -2.0, 0.0);
        run(&mut app, 1.0);
        press_use(&mut app, player);
        set_input(&mut app, player, |i| i.drive = Vec2::new(0.0, 1.0));
        run(&mut app, 6.0);
        let fast = state(&app, car).forward_speed();
        assert!(fast > 15.0, "скорость {fast}");
        let mut lowest: f32 = 1.0;
        for steer in [1.0, -1.0, 1.0] {
            set_input(&mut app, player, |i| i.drive = Vec2::new(steer, 1.0));
            for _ in 0..90 {
                app.update();
                lowest = lowest.min((state(&app, car).rotation * Vec3::Y).y);
            }
        }
        assert!(lowest > 0.85, "сильный крен: {lowest}");
        // Прямо по холмам 15 с: всё время колёсами вниз, кузов над землёй.
        set_input(&mut app, player, |i| i.drive = Vec2::new(0.0, 1.0));
        for _ in 0..(15.0 * crate::TICK_HZ) as usize {
            app.update();
            let s = state(&app, car);
            assert!((s.rotation * Vec3::Y).y > 0.6, "перевернулась в {}", s.position);
            let floor = ground(&app, s.position.x, s.position.z);
            assert!(s.position.y > floor, "кузов под землёй в {}", s.position);
        }
    }

    /// Второй садится пассажиром, третий-пятый: мест четыре.
    #[test]
    fn passengers_take_free_seats() {
        let mut app = test_app();
        let car = spawn_car(&mut app, 0.0, 0.0, 0.0);
        let players: Vec<Entity> = (0..5)
            .map(|i| spawn_player(&mut app, -2.2, -1.5 + i as f32 * 0.7))
            .collect();
        run(&mut app, 1.0);
        let mut seats = Vec::new();
        for &p in &players {
            press_use(&mut app, p);
            app.update();
            seats.push(app.world().get::<Seated>(p).map(|s| (s.vehicle, s.seat)));
        }
        assert_eq!(
            seats,
            vec![Some((car, 0)), Some((car, 1)), Some((car, 2)), Some((car, 3)), None]
        );
        // Пассажир не рулит: машина стоит.
        set_input(&mut app, players[1], |i| i.drive = Vec2::new(0.0, 1.0));
        run(&mut app, 2.0);
        assert!(state(&app, car).linear.length() < 0.2);
    }

    /// Далеко от машины сесть нельзя.
    #[test]
    fn cannot_enter_from_far() {
        let mut app = test_app();
        spawn_car(&mut app, 0.0, 0.0, 0.0);
        let player = spawn_player(&mut app, -6.0, 0.0);
        run(&mut app, 1.0);
        press_use(&mut app, player);
        app.update();
        assert!(app.world().get::<Seated>(player).is_none());
    }

    /// Самое первое значение счётчика только запоминается.
    #[test]
    fn first_counter_is_remembered() {
        let mut app = test_app();
        spawn_car(&mut app, 0.0, 0.0, 0.0);
        let player = spawn_player(&mut app, -2.0, 0.0);
        let mut presses = Presses::default();
        presses.press_use_vehicle();
        set_input(&mut app, player, |i| i.presses = presses);
        run(&mut app, 0.5);
        assert!(app.world().get::<Seated>(player).is_none());
    }
}
