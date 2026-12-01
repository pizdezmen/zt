//! Что ходит по сети: ввод игрока и компоненты персонажа (ядро). Своё по
//! сети механики регистрируют сами (`register` в своём модуле), здесь они
//! только подключаются по порядку.
//!
//! Ввод идёт с клиента на сервер. Компоненты идут с сервера на клиенты:
//! свой персонаж у клиента предсказывается (считается сразу и сверяется с
//! сервером, при расхождении откат), чужие плавно интерполируются.

use bevy::curve::{Curve, Ease, FunctionCurve, Interval};
use bevy::prelude::*;
use lightyear::prelude::input::native::InputPlugin;
use lightyear::prelude::*;

use crate::{Facing, HandledPresses, MotionState, Player, PlayerInput, SimPosition, Velocity};

pub struct ProtocolPlugin;

impl Plugin for ProtocolPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(InputPlugin::<PlayerInput>::default());

        // Порядок регистраций = номера в сети: у клиента и сервера один и
        // тот же, потому что это один и тот же код. Поменял порядок: поднять
        // `PROTOCOL_ID`.
        crate::terrain::register(app);
        crate::perf::register(app);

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
        crate::vehicle::register(app);
        crate::seat::register(app);
        crate::player_health::register(app);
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
