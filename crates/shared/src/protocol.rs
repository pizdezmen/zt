//! Что ходит по сети: ввод игрока и компоненты персонажа.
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

        app.component::<Player>().replicate();
        app.component::<SimPosition>()
            .replicate()
            .predict()
            .add_linear_interpolation();
        app.component::<Facing>()
            .replicate()
            .predict()
            .add_linear_interpolation();
        app.component::<Velocity>().replicate().predict();
        app.component::<MotionState>().replicate().predict();
        app.component::<HandledPresses>().replicate().predict();
    }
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
