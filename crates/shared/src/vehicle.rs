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
//! рядом с дверью. Сидящий игрок не ходит ([`Seated`], см. [`crate::seat`]),
//! его место в мире это место в машине (см. [`occupant_place`]).
//!
//! Все размеры, массы и силы в одном месте, чтобы их было легко подкручивать.

use avian3d::prelude::*;
use bevy::curve::{Curve, Ease, FunctionCurve, Interval};
use bevy::prelude::*;
use lightyear::prelude::Interpolated;
use lightyear::prelude::input::native::ActionState;
use serde::{Deserialize, Serialize};

use crate::ground::{ground_below, ground_on_ray};
use crate::input::PlayerInput;
use crate::movement::{
    Facing, MotionState, PreviousSim, SimPosition, Stance, Velocity, body_filter,
    body_shape,
};
use crate::layers::GameLayer;
use crate::stream::LoadsWorld;
use crate::seat::Seated;
use crate::terrain::Terrain;

mod kinds;
pub mod wear;
pub use kinds::{VehicleKind, VehicleSpec, WheelSpec};
pub use wear::VehicleWear;

// Размеры кузова, колёс и мест у каждого вида машины свои (сняты с моделей,
// см. `kinds`). Здесь общее для всех машин.

/// Ход подвески: от точки крепления до центра колеса, когда колесо висит, м.
pub const SUSPENSION_REST: f32 = 0.5;
/// Наибольшее число колёс у машины (грузовики с двумя задними осями).
pub const MAX_WHEELS: usize = 6;

/// Сцепление шины с землёй: сила трения не больше этого, умноженного на вес
/// на колесе.
const GRIP: f32 = 1.1;
/// На ручнике задние колёса держат вбок слабее (машину заносит).
const HANDBRAKE_GRIP: f32 = 0.45;
/// Какую долю бокового скольжения шина гасит за один подшаг (0..1).
const SIDE_STIFFNESS: f32 = 0.35;
/// Угол поворота передних колёс на месте и на большой скорости, рад.
const MAX_STEER: f32 = 0.6;
const MAX_STEER_FAST: f32 = 0.16;
/// Скорость, на которой руль уже поворачивается только на [`MAX_STEER_FAST`], м/с.
const STEER_FAST_SPEED: f32 = 25.0;
/// Как быстро крутится руль, рад/с.
const STEER_RATE: f32 = 2.5;
/// Подшагов физики на один тик: пружины жёсткие, тик 1/30 с для них крупный.
const SUBSTEPS: u32 = 4;
/// Отскок кузова от земли (0 = не отскакивает) и трение кузова о землю.
const BODY_BOUNCE: f32 = 0.1;
const BODY_FRICTION: f32 = 0.6;
/// Медленнее этого (и линейно, и при вращении) машина без водителя засыпает.
const SLEEP_SPEED: f32 = 0.05;

/// Двухколёсные: наибольший наклон в повороте, рад (35°), и как быстро
/// ездок выравнивает крен (собственная частота 15 рад/с, почти без раскачки).
const MAX_LEAN: f32 = 0.6;
const BALANCE_STIFFNESS: f32 = 225.0;
const BALANCE_DAMPING: f32 = 27.0;

/// С какого расстояния до кузова можно сесть, м.
pub const ENTER_DISTANCE: f32 = 2.5;

/// Машина. Создаёт её сервер, клиентам она приходит по сети вместе с видом.
#[derive(Component, Default, Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[require(VehicleState, PreviousVehicle, LoadsWorld)]
pub struct Vehicle {
    pub kind: VehicleKind,
}

impl Vehicle {
    pub fn new(kind: VehicleKind) -> Self {
        Self { kind }
    }

    pub fn spec(&self) -> &'static VehicleSpec {
        self.kind.spec()
    }
}

/// Машина стоит на своём месте в мире, её ещё никто не трогал. Такую ставит
/// и убирает сервер (рядом с игроками), мир вокруг себя она не грузит
/// (снимает с неё [`LoadsWorld`]): их много, а стоят они там, где игроки и
/// так рядом. Тронули: метка снимается, машина снова грузит мир.
#[derive(Component, Default, Debug, Clone, Copy, PartialEq)]
pub struct Untouched;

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
    pub suspension: [f32; MAX_WHEELS],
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
            suspension: [SUSPENSION_REST; MAX_WHEELS],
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
    pub suspension: [f32; MAX_WHEELS],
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

/// Машины по сети: у водителя предсказываются, у остальных
/// интерполируются. Кто где сидит, решает сервер.
pub fn register(app: &mut App) {
    use lightyear::prelude::*;
    app.component::<Vehicle>().replicate();
    app.component::<VehicleWear>().replicate();
    app.component::<VehicleState>()
        .replicate()
        .predict()
        .with_rollback_condition(vehicle_needs_rollback)
        .custom_correction()
        .add_linear_interpolation();
}

/// Машина у водителя расходится с сервером заметно: нужен откат.
pub fn vehicle_needs_rollback(server: &VehicleState, predicted: &VehicleState) -> bool {
    server.asleep != predicted.asleep
        || server.position.distance_squared(predicted.position) > crate::protocol::POSITION_TOLERANCE.powi(2)
        || server.rotation.angle_between(predicted.rotation) > crate::protocol::ANGLE_TOLERANCE
        || server.linear.distance_squared(predicted.linear) > crate::protocol::SPEED_TOLERANCE.powi(2)
        || server.angular.distance_squared(predicted.angular) > crate::protocol::SPEED_TOLERANCE.powi(2)
        || (server.steer - predicted.steer).abs() > crate::protocol::ANGLE_TOLERANCE
        || server
            .suspension
            .iter()
            .zip(predicted.suspension)
            .any(|(a, b)| (a - b).abs() > crate::protocol::POSITION_TOLERANCE)
}

pub struct VehiclePlugin;

impl Plugin for VehiclePlugin {
    fn build(&self, app: &mut App) {
        app.add_observer(add_body)
            .add_observer(untouched_added)
            .add_observer(untouched_removed)
            .configure_sets(
                FixedUpdate,
                (
                    VehicleSystems::Seats.in_set(crate::tick::Tick::Input),
                    // Машины едут раньше, чем идут персонажи (сидящие едут с машиной).
                    VehicleSystems::Drive
                        .in_set(crate::tick::Tick::Move)
                        .before(crate::movement::MoveSet::Prepare),
                )
                    .chain(),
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
fn add_body(
    trigger: On<Add<Vehicle>>,
    vehicles: Query<(&Vehicle, &VehicleState)>,
    mut commands: Commands,
) {
    let Ok((vehicle, state)) = vehicles.get(trigger.entity) else {
        return;
    };
    let body = vehicle.spec().body;
    commands.entity(trigger.entity).insert((
        RigidBody::Kinematic,
        Collider::cuboid(body.x, body.y, body.z),
        crate::layers::world_layers(),
        Position(state.position),
        Rotation(state.rotation),
        Transform::from_translation(state.position).with_rotation(state.rotation),
    ));
}

/// Нетронутая машина мир вокруг себя не грузит.
fn untouched_added(trigger: On<Add<Untouched>>, mut commands: Commands) {
    commands.entity(trigger.entity).remove::<LoadsWorld>();
}

/// Машину тронули: снова грузит мир вокруг себя.
fn untouched_removed(trigger: On<Remove<Untouched>>, mut commands: Commands) {
    // Машину могут и убрать совсем, тогда ставить некуда.
    commands.entity(trigger.entity).try_insert(LoadsWorld);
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

/// Как вращение откликается на момент силы (в мире): I⁻¹ · v.
fn apply_inv_inertia(spec: &VehicleSpec, rotation: Quat, v: Vec3) -> Vec3 {
    let local = rotation.inverse() * v;
    rotation * (local / spec.inertia())
}

/// Точки кузова, которыми он упирается в землю: углы и середины длинных рёбер.
fn contact_points(spec: &VehicleSpec) -> impl Iterator<Item = Vec3> {
    let h = spec.body / 2.0;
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
    /// Мотор не тянет (пустой бак или машина сломана): газ не разгоняет,
    /// тормоз работает.
    pub stalled: bool,
}

impl DriveInput {
    pub fn from_player(input: &PlayerInput) -> Self {
        Self {
            steer: input.drive.x.clamp(-1.0, 1.0),
            throttle: input.drive.y.clamp(-1.0, 1.0),
            handbrake: input.handbrake,
            stalled: false,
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
    plan: Option<Res<crate::terrain::Plan>>,
    spatial: SpatialQuery,
    mut vehicles: Query<
        (Entity, &Vehicle, &mut VehicleState, &mut PreviousVehicle, Option<&VehicleWear>),
        Without<Interpolated>,
    >,
    drivers: Query<(&Seated, &ActionState<PlayerInput>)>,
) {
    let dt = time.delta_secs();
    if dt <= 0.0 {
        return;
    }
    for (entity, vehicle, mut state, mut previous, wear) in &mut vehicles {
        let stalled = wear.is_some_and(|w| !w.engine_works());
        let input = drivers
            .iter()
            .find(|(seated, _)| seated.vehicle == entity && seated.is_driver())
            .map(|(_, input)| DriveInput {
                stalled,
                ..DriveInput::from_player(&input.0)
            });
        if state.asleep && input.is_none() {
            let now = PreviousVehicle::of(&state);
            if *previous != now {
                *previous = now;
            }
            continue;
        }
        *previous = PreviousVehicle::of(&state);
        let filter = SpatialQueryFilter::from_mask(GameLayer::World).with_excluded_entities([entity]);
        // Вода (см. `crate::water`): мотор захлёбывается, вода вязкая.
        let bottom = state.to_world(vehicle.spec().center_of_mass());
        let water = plan
            .as_deref()
            .and_then(|p| p.water_level(bottom.x, bottom.z))
            .filter(|&level| level > bottom.y - 1.0);
        let mut drive = input.unwrap_or_else(DriveInput::parked);
        if let Some(level) = water {
            drive.throttle *= crate::water::vehicle_throttle(level, bottom.y);
        }
        step_vehicle(
            vehicle.spec(),
            &mut state,
            drive,
            dt,
            &spatial,
            terrain.as_deref(),
            &filter,
        );
        if let Some(level) = water {
            let keep = (-crate::water::vehicle_drag(level, bottom.y) * dt).exp();
            state.linear.x *= keep;
            state.linear.z *= keep;
            state.angular *= keep;
        }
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
    spec: &VehicleSpec,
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
    let mut max_steer = MAX_STEER + (MAX_STEER_FAST - MAX_STEER) * fast;
    if spec.is_two_wheeler() {
        // Мотоцикл на скорости поворачивает не круче, чем позволяет наклон
        // (иначе его сносит): радиус не меньше v² / (g · tg MAX_LEAN).
        let lateral = crate::movement::GRAVITY * MAX_LEAN.tan();
        let grip_steer = (spec.wheelbase() * lateral / (speed * speed).max(0.01)).atan();
        max_steer = max_steer.min(grip_steer);
    }
    let target = -input.steer * max_steer;
    let turn = (target - state.steer).clamp(-STEER_RATE * dt, STEER_RATE * dt);
    state.steer += turn;

    // --- Газ, тормоз, задний ход ---
    // Жмём против хода (вперёд, пока катимся назад, и наоборот) = тормоз.
    let (drive, brake) = if input.throttle > 0.05 {
        if speed < -1.0 {
            (0.0, input.throttle)
        } else {
            let falloff = (1.0 - speed / spec.max_speed).clamp(0.0, 1.0);
            (input.throttle * spec.engine_force() * falloff, 0.0)
        }
    } else if input.throttle < -0.05 {
        if speed > 1.0 {
            (0.0, -input.throttle)
        } else {
            let falloff = (1.0 - (-speed) / spec.max_reverse_speed()).clamp(0.0, 1.0);
            (input.throttle * spec.engine_force() * 0.6 * falloff, 0.0)
        }
    } else {
        (0.0, 0.0)
    };
    let drive = if input.stalled { 0.0 } else { drive };

    let h = dt / SUBSTEPS as f32;
    let wheels = spec.wheel_count();
    let mass = spec.mass;
    let wheel_mass = mass / wheels as f32;
    let rear_wheels = (wheels - spec.front_wheels()) as f32;
    let center_of_mass = spec.center_of_mass();
    let (spring_k, damper, anti_roll_k) = (spec.spring(), spec.damper(), spec.anti_roll());
    for _ in 0..SUBSTEPS {
        let mut force = Vec3::NEG_Y * crate::movement::GRAVITY * mass;
        let mut torque = Vec3::ZERO;
        let up = state.rotation * Vec3::Y;
        let Ok(down) = Dir3::new(-up) else { return };

        let com = state.to_world(center_of_mass);

        // Сначала все лучи: стабилизатору нужно сжатие обоих колёс оси.
        let mut hits = [None; MAX_WHEELS];
        let mut compression = [0.0; MAX_WHEELS];
        for wheel in 0..wheels {
            let anchor = state.to_world(spec.wheel_anchor(wheel));
            let radius = spec.wheel_radius(wheel);
            let reach = SUSPENSION_REST + radius;
            hits[wheel] = ground_on_ray(spatial, terrain, anchor, down, reach, filter)
                .map(|(distance, normal)| (anchor, distance, normal));
            if let Some((_, distance, _)) = hits[wheel] {
                compression[wheel] = SUSPENSION_REST - (distance - radius).max(0.0);
            }
        }

        for wheel in 0..wheels {
            let Some((anchor, distance, normal)) = hits[wheel] else {
                state.suspension[wheel] = SUSPENSION_REST;
                continue;
            };
            let length = (distance - spec.wheel_radius(wheel)).max(0.0);
            let rate = (state.suspension[wheel] - length) / h;
            state.suspension[wheel] = length;
            // Стабилизатор: колесо, сжатое сильнее соседа по оси, давит сильнее.
            // У двухколёсных соседа по оси нет.
            let anti_roll = if spec.is_two_wheeler() {
                0.0
            } else {
                anti_roll_k * (compression[wheel] - compression[wheel ^ 1])
            };
            let spring = (spring_k * compression[wheel] + damper * rate + anti_roll).max(0.0);

            let contact = anchor + *down * distance;
            let r = contact - com;
            let point_velocity = state.linear + state.angular.cross(r);

            // Оси шины по земле: куда катится колесо и вбок.
            let mut heading = state.rotation * Vec3::NEG_Z;
            if spec.is_front(wheel) {
                heading = Quat::from_axis_angle(up, state.steer) * heading;
            }
            let along = (heading - normal * heading.dot(normal)).normalize_or_zero();
            let side = normal.cross(along).normalize_or_zero();
            let v_along = point_velocity.dot(along);
            let v_side = point_velocity.dot(side);

            let rear = !spec.is_front(wheel);
            let mut side_grip = 1.0;
            let mut long = 0.0;
            // Мотор на задние колёса.
            if rear {
                long += drive / rear_wheels;
            }
            // Тормоз: не сильнее, чем нужно, чтобы встать (иначе дёргается).
            let mut brake_force = brake * spec.brake_force() / wheels as f32;
            if rear && input.handbrake {
                brake_force += spec.handbrake_force() / rear_wheels;
                side_grip = HANDBRAKE_GRIP;
            }
            let stop = v_along.abs() * wheel_mass / h;
            long -= v_along.signum() * brake_force.min(stop);
            long -= v_along * spec.rolling_resistance();
            // Вбок шина гасит часть скольжения за подшаг.
            let lateral = -v_side * wheel_mass / h * SIDE_STIFFNESS;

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
        force -= state.linear * state.linear.length() * spec.air_drag();

        state.linear += force / mass * h;
        state.angular += apply_inv_inertia(spec, state.rotation, torque) * h;
        if spec.is_two_wheeler() {
            balance(state, h);
        }
        // Тело движется и вращается вокруг центра масс.
        let com = com + state.linear * h;
        let turn = state.angular * h;
        if turn.length_squared() > 0.0 {
            state.rotation = (Quat::from_scaled_axis(turn) * state.rotation).normalize();
        }
        state.position = com - state.rotation * center_of_mass;

        body_contacts(spec, state, spatial, terrain, filter);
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

/// Мопед и мотоцикл держит равновесие ездок: в повороте он наклоняется
/// внутрь так, чтобы вес и центробежная сила вместе давили вдоль машины (как
/// у настоящего мотоцикла), на месте и без ездока стоит ровно (подножка).
/// Ездок здесь это сила, которая доводит крен до нужного, плавно, без
/// раскачки; тангаж и рысканье не трогает.
fn balance(state: &mut VehicleState, h: f32) {
    let forward = state.forward();
    // Куда тянет к центру поворота: ω × v (только вращение вокруг вертикали).
    let turning = Vec3::Y * state.angular.y;
    let toward_center = turning.cross(state.linear);
    let mut wanted = Vec3::Y * crate::movement::GRAVITY + toward_center;
    // Не круче MAX_LEAN.
    let side = wanted - Vec3::Y * wanted.y;
    let max_side = wanted.y.abs() * MAX_LEAN.tan();
    if side.length() > max_side {
        wanted = Vec3::Y * wanted.y + side.normalize_or_zero() * max_side;
    }
    let wanted = wanted.normalize_or(Vec3::Y);
    let up = state.rotation * Vec3::Y;
    // Насколько и в какую сторону крен отличается от нужного (вокруг оси вперёд).
    let error = up.cross(wanted).dot(forward);
    let roll_rate = state.angular.dot(forward);
    state.angular += forward
        * (BALANCE_STIFFNESS * error - BALANCE_DAMPING * roll_rate)
        * h;
}

/// Углы и рёбра кузова не уходят в землю: выталкиваем и гасим скорость в землю.
fn body_contacts(
    spec: &VehicleSpec,
    state: &mut VehicleState,
    spatial: &SpatialQuery,
    terrain: Option<&Terrain>,
    filter: &SpatialQueryFilter,
) {
    let mass = spec.mass;
    for local in contact_points(spec) {
        let point = state.to_world(local);
        let offset = point - state.position;
        let length = offset.length();
        let Ok(dir) = Dir3::new(offset) else { continue };
        let Some((distance, normal)) = ground_on_ray(spatial, terrain, state.position, dir, length, filter)
        else {
            continue;
        };
        let depth = (length - distance) * (-dir.dot(normal)).max(0.0);
        if depth <= 0.0 {
            continue;
        }
        state.position += normal * depth;
        let r = state.position + *dir * distance - state.to_world(spec.center_of_mass());
        let v = state.linear + state.angular.cross(r);
        let vn = v.dot(normal);
        if vn >= 0.0 {
            continue;
        }
        let rn = r.cross(normal);
        let k = 1.0 / mass + normal.dot(apply_inv_inertia(spec, state.rotation, rn).cross(r));
        let j = -(1.0 + BODY_BOUNCE) * vn / k;
        let tangent = v - normal * vn;
        let mut impulse = normal * j;
        if let Ok(t) = Dir3::new(tangent) {
            let rt = r.cross(*t);
            let kt = 1.0 / mass + t.dot(apply_inv_inertia(spec, state.rotation, rt).cross(r));
            let jt = (tangent.length() / kt).min(BODY_FRICTION * j);
            impulse -= *t * jt;
        }
        state.linear += impulse / mass;
        state.angular += apply_inv_inertia(spec, state.rotation, r.cross(impulse));
    }
}

/// Где игрок на самом деле: сидящий там, где его место в машине, остальные
/// там, где стоят. Пока игрок сидит, его [`SimPosition`] не меняется.
pub fn occupant_place(
    position: &SimPosition,
    seated: Option<&Seated>,
    vehicles: &Query<(&Vehicle, &VehicleState)>,
) -> Vec3 {
    seated
        .and_then(|s| {
            let (vehicle, state) = vehicles.get(s.vehicle).ok()?;
            Some(state.to_world(vehicle.spec().seat_offset(s.seat)))
        })
        .unwrap_or(position.0)
}

/// Расстояние от точки до кузова (0 = внутри).
pub fn distance_to_body(spec: &VehicleSpec, state: &VehicleState, point: Vec3) -> f32 {
    let local = state.rotation.inverse() * (point - state.position);
    let h = spec.body / 2.0;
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
    mut vehicles: Query<(Entity, &Vehicle, &mut VehicleState)>,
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
            let Ok((_, vehicle, state)) = vehicles.get(seated.vehicle) else {
                commands.entity(player).remove::<Seated>();
                continue;
            };
            let feet = exit_spot(vehicle.spec(), &state, seated.seat, &spatial, terrain.as_deref());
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
            .map(|(e, v, s)| (e, v.spec().seats(), distance_to_body(v.spec(), &s, chest)))
            .filter(|(.., d)| *d <= ENTER_DISTANCE)
            .min_by(|a, b| a.2.total_cmp(&b.2));
        let Some((vehicle, seats, _)) = nearest else { continue };
        let Some(seat) = (0..seats as u8).find(|s| !taken.contains(&(vehicle, *s))) else {
            continue;
        };
        taken.push((vehicle, seat));
        velocity.0 = Vec3::ZERO;
        *motion = MotionState {
            ground_up: Vec3::Y,
            ..default()
        };
        if seat == 0
            && let Ok((_, _, mut state)) = vehicles.get_mut(vehicle)
        {
            state.asleep = false;
        }
        commands.entity(player).insert(Seated { vehicle, seat });
    }
}

/// Куда встаёт вышедший: у своей двери, если там свободно, иначе с другой
/// стороны, спереди, сзади; если всё занято, на крышу.
pub fn exit_spot(
    spec: &VehicleSpec,
    state: &VehicleState,
    seat: u8,
    spatial: &SpatialQuery,
    terrain: Option<&Terrain>,
) -> Vec3 {
    let side = if seat % 2 == 0 { -1.0 } else { 1.0 };
    let z = spec.seat_offset(seat).z;
    let out = spec.body.x / 2.0 + 0.6;
    let candidates = [
        Vec3::new(side * out, 0.0, z),
        Vec3::new(-side * out, 0.0, z),
        Vec3::new(0.0, 0.0, -spec.body.z / 2.0 - 0.7),
        Vec3::new(0.0, 0.0, spec.body.z / 2.0 + 0.7),
    ];
    // Только поворот вокруг вертикали: перевёрнутая машина высаживает рядом, а не в землю.
    let f = state.forward();
    let yaw = Quat::from_rotation_arc(Vec3::NEG_Z, Vec3::new(f.x, 0.0, f.z).normalize_or(Vec3::NEG_Z));
    let (shape, offset, rotation) = body_shape(Stance::Standing, None, Vec2::Y, Vec3::Y);
    let filter = body_filter();
    for local in candidates {
        let mut p = state.position + yaw * local;
        // Земля под точкой (луч с 3 м выше), и не ниже самого рельефа.
        let ground = ground_below(spatial, terrain, p, 3.0, 10.0, &filter).map(|(h, _)| h);
        let height = match (ground, terrain) {
            (Some(g), Some(t)) => g.max(t.height(p.x, p.z)),
            (Some(g), None) => g,
            (None, _) => p.y - 0.5,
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
    state.position + Vec3::Y * (spec.body.y / 2.0 + 0.05)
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
        spawn_kind(app, VehicleKind::CarMedium, x, z, yaw)
    }

    fn spawn_kind(app: &mut App, kind: VehicleKind, x: f32, z: f32, yaw: f32) -> Entity {
        let y = ground(app, x, z) + kind.spec().ride_height() + 0.1;
        let state = VehicleState::parked(Vec3::new(x, y, z), Quat::from_rotation_y(yaw));
        app.world_mut().spawn((Vehicle::new(kind), state)).id()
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
        let clearance = s.position.y - VehicleKind::CarMedium.spec().body.y / 2.0 - floor;
        assert!(clearance > 0.25 && clearance < 0.8, "клиренс {clearance}");
        assert!((s.rotation * Vec3::Y).y > 0.95, "кузов перекошен");
        assert!(s.position.xz().distance(Vec2::new(20.0, 20.0)) < 0.3, "укатилась: {}", s.position);
        assert!(s.asleep, "не уснула: {:?} {:?}", s.linear, s.angular);
        for l in &s.suspension[..4] {
            assert!(*l > 0.2 && *l < SUSPENSION_REST, "подвеска {l}");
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
        let d = distance_to_body(VehicleKind::CarMedium.spec(), &s, p + Vec3::Y);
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

    /// Каждый вид машины встаёт на колёса ровно и засыпает, едет вперёд,
    /// поворачивает и не переворачивается.
    #[test]
    fn every_kind_settles_and_drives() {
        for kind in VehicleKind::ALL {
            let spec = kind.spec();
            let mut app = test_app();
            let car = spawn_kind(&mut app, kind, 0.0, 0.0, 0.0);
            run(&mut app, 4.0);
            let s = state(&app, car);
            let floor = ground(&app, s.position.x, s.position.z);
            let lift = s.position.y - floor - spec.ride_height();
            assert!(lift.abs() < 0.25, "{}: стоит не на колёсах, {lift}", spec.id);
            assert!((s.rotation * Vec3::Y).y > 0.95, "{}: кузов перекошен", spec.id);
            assert!(s.asleep, "{}: не уснула", spec.id);
            for (i, l) in s.suspension[..spec.wheel_count()].iter().enumerate() {
                assert!(*l > 0.2 && *l < SUSPENSION_REST, "{}: подвеска {i} {l}", spec.id);
            }

            let player = spawn_player(&mut app, -spec.body.x / 2.0 - 0.8, spec.seat_offset(0).z);
            run(&mut app, 0.5);
            press_use(&mut app, player);
            app.update();
            let seated = app.world().get::<Seated>(player).copied();
            assert_eq!(seated, Some(Seated { vehicle: car, seat: 0 }), "{}: не сел", spec.id);
            set_input(&mut app, player, |i| i.drive = Vec2::new(0.0, 1.0));
            run(&mut app, 6.0);
            let s = state(&app, car);
            let speed = s.forward_speed();
            assert!(speed > spec.max_speed.min(12.0) * 0.5, "{}: скорость {speed}", spec.id);
            let mut lowest: f32 = 1.0;
            for steer in [1.0, -1.0] {
                set_input(&mut app, player, |i| i.drive = Vec2::new(steer, 1.0));
                for _ in 0..60 {
                    app.update();
                    lowest = lowest.min((state(&app, car).rotation * Vec3::Y).y);
                }
            }
            assert!(lowest > 0.8, "{}: сильный крен {lowest}", spec.id);
        }
    }

    /// Мотоцикл стоит ровно сам, а в повороте наклоняется внутрь поворота.
    #[test]
    fn motorbike_balances_and_leans_into_turns() {
        for kind in [VehicleKind::Moped, VehicleKind::Motorbike, VehicleKind::MotorbikeApoco] {
            let spec = kind.spec();
            let mut app = test_app();
            let bike = spawn_kind(&mut app, kind, 0.0, 0.0, 0.0);
            run(&mut app, 3.0);
            assert!((state(&app, bike).rotation * Vec3::Y).y > 0.98, "{}: упал на месте", spec.id);

            let player = spawn_player(&mut app, -1.2, 0.0);
            run(&mut app, 0.5);
            press_use(&mut app, player);
            app.update();
            assert!(app.world().get::<Seated>(player).is_some(), "{}: не сел", spec.id);
            set_input(&mut app, player, |i| i.drive = Vec2::new(0.0, 1.0));
            run(&mut app, 4.0);
            // Руль влево: наклон влево (верх уходит к левому боку, -X машины).
            set_input(&mut app, player, |i| i.drive = Vec2::new(-1.0, 1.0));
            run(&mut app, 1.0);
            let s = state(&app, bike);
            let lean = -(s.rotation * Vec3::NEG_X).y;
            assert!(lean > 0.1, "{}: не наклонился в поворот: {lean}", spec.id);
            assert!((s.rotation * Vec3::Y).y > 0.75, "{}: упал в повороте", spec.id);
            // Отпустил руль: выпрямился.
            set_input(&mut app, player, |i| i.drive = Vec2::new(0.0, 1.0));
            run(&mut app, 2.0);
            assert!((state(&app, bike).rotation * Vec3::Y).y > 0.97, "{}: не выпрямился", spec.id);
        }
    }

    /// Места: водитель за рулём, все места внутри кузова и не совпадают.
    #[test]
    fn seats_are_inside_body() {
        for kind in VehicleKind::ALL {
            let spec = kind.spec();
            let h = spec.body / 2.0;
            for seat in 0..spec.seats() as u8 {
                let p = spec.seat_offset(seat);
                assert!(p.x.abs() < h.x && p.y.abs() < h.y && p.z.abs() < h.z, "{}: место {seat} {p}", spec.id);
            }
            if !spec.is_two_wheeler() {
                assert!(spec.seat_offset(0).x < 0.0, "{}: водитель не слева", spec.id);
            }
        }
    }
}
