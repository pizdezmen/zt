//! Что ходит по сети: ввод игрока, компоненты персонажа, машины, рельеф, зомби и замеры сервера.
//!
//! Ввод идёт с клиента на сервер. Компоненты идут с сервера на клиенты:
//! свой персонаж у клиента предсказывается (считается сразу и сверяется с
//! сервером, при расхождении откат), чужие плавно интерполируются.

use bevy::curve::{Curve, Ease, FunctionCurve, Interval};
use bevy::prelude::*;
use lightyear::prelude::input::native::InputPlugin;
use lightyear::prelude::*;

use crate::perf::{PerfChannel, PerfReport};
use crate::terrain::{TerrainChannel, TerrainPiece};
use crate::seat::Seated;
use crate::vehicle::{Vehicle, VehicleState};
use crate::{Facing, HandledPresses, MotionState, Player, PlayerInput, SimPosition, Velocity};

pub struct ProtocolPlugin;

impl Plugin for ProtocolPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(InputPlugin::<PlayerInput>::default());

        // Рельеф: сервер шлёт его кусками подключившемуся игроку.
        app.add_channel::<TerrainChannel>(ChannelSettings {
            mode: ChannelMode::OrderedReliable(ReliableSettings::default()),
            ..default()
        })
        .add_direction(NetworkDirection::ServerToClient);
        app.register_message::<TerrainPiece>()
            .add_direction(NetworkDirection::ServerToClient);

        // Замеры сервера: раз в секунду всем игрокам (см. `perf`).
        app.add_channel::<PerfChannel>(ChannelSettings {
            mode: ChannelMode::UnorderedUnreliable,
            ..default()
        })
        .add_direction(NetworkDirection::ServerToClient);
        app.register_message::<PerfReport>()
            .add_direction(NetworkDirection::ServerToClient);

        // Зомби для нагрузочной проверки (см. `zombie`).
        crate::zombie_net::register(app);

        // Инвентарь (см. `inventory_net`).
        crate::inventory_net::register(app);

        // Стрельба (см. `weapon`).
        crate::weapon::register(app);

        // Звуки, которые иначе до других игроков не доходят (см. `sound`).
        crate::sound::register(app);

        // Голод, жажда, выносливость (см. `needs`).
        crate::needs::register(app);

        // Меню разработчика (см. `dev`).
        crate::dev::register(app);

        app.component::<Player>().replicate();
        // Машины (см. `vehicle`): у водителя предсказываются, у остальных
        // интерполируются. Кто где сидит, решает сервер.
        app.component::<Vehicle>().replicate();
        app.component::<crate::vehicle::VehicleWear>().replicate();
        app.component::<VehicleState>()
            .replicate()
            .predict()
            .with_rollback_condition(vehicle_needs_rollback)
            .custom_correction()
            .add_linear_interpolation();
        app.component::<Seated>().replicate();
        // Здоровье игрока: меняет только сервер (см. `player_health`).
        app.component::<crate::player_health::PlayerHealth>().replicate();
        app.component::<SimPosition>()
            .replicate()
            .predict()
            .with_rollback_condition(|a, b| a.0.distance_squared(b.0) > POSITION_TOLERANCE.powi(2))
            .custom_correction()
            .add_linear_interpolation();
        app.component::<Facing>()
            .replicate()
            .predict()
            .with_rollback_condition(|a, b| a.0.angle_to(b.0).abs() > ANGLE_TOLERANCE)
            .add_linear_interpolation();
        app.component::<Velocity>()
            .replicate()
            .predict()
            .with_rollback_condition(|a, b| a.0.distance_squared(b.0) > SPEED_TOLERANCE.powi(2));
        app.component::<MotionState>().replicate().predict();
        app.component::<HandledPresses>().replicate().predict();
    }
}

// Откат: предсказание сверяется с сервером, и если расходится, тики
// пересчитываются заново. Расхождения в последних знаках (порядок прихода
// ввода, округления) не стоят пересчёта: откатываемся, только когда разница
// заметна. Пока она меньше порога, предсказание идёт своим ходом; когда
// превысит, откат вернёт его к серверу. Скачок картинки после отката
// сглаживает клиент (`client::correction`), поэтому здесь `custom_correction`.

/// Расхождение места, при котором откатываемся, м.
pub const POSITION_TOLERANCE: f32 = 0.02;
/// Расхождение поворота (взгляд, кузов, руль), рад (~0,6°).
pub const ANGLE_TOLERANCE: f32 = 0.01;
/// Расхождение скорости, м/с (и вращения, рад/с).
pub const SPEED_TOLERANCE: f32 = 0.05;

/// Машина у водителя расходится с сервером заметно: нужен откат.
pub fn vehicle_needs_rollback(server: &VehicleState, predicted: &VehicleState) -> bool {
    server.asleep != predicted.asleep
        || server.position.distance_squared(predicted.position) > POSITION_TOLERANCE.powi(2)
        || server.rotation.angle_between(predicted.rotation) > ANGLE_TOLERANCE
        || server.linear.distance_squared(predicted.linear) > SPEED_TOLERANCE.powi(2)
        || server.angular.distance_squared(predicted.angular) > SPEED_TOLERANCE.powi(2)
        || (server.steer - predicted.steer).abs() > ANGLE_TOLERANCE
        || server
            .suspension
            .iter()
            .zip(predicted.suspension)
            .any(|(a, b)| (a - b).abs() > POSITION_TOLERANCE)
}

impl Ease for SimPosition {
    fn interpolating_curve_unbounded(start: Self, end: Self) -> impl Curve<Self> {
        FunctionCurve::new(Interval::UNIT, move |t| {
            SimPosition(start.0.lerp(end.0, t))
        })
    }
}

impl Ease for Facing {
    fn interpolating_curve_unbounded(start: Self, end: Self) -> impl Curve<Self> {
        FunctionCurve::new(Interval::UNIT, move |t| {
            Facing(Vec2::from_angle(start.0.angle_to(end.0) * t).rotate(start.0))
        })
    }
}
