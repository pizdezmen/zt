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

mod drive;
mod kinds;
mod seats;
#[cfg(test)]
mod tests;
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

pub use drive::*;
pub use seats::*;
