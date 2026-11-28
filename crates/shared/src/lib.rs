//! Общая логика игры: то, что потом будет считать сервер.
//!
//! Здесь нет графики и анимаций. Клиент кладёт в [`PlayerInput`] то, что нажал
//! игрок, а [`simulate_players`] в `FixedUpdate` двигает персонажа и выставляет
//! [`MotionState`]. Клиент по `MotionState` выбирает анимацию.
//! Когда появится сеть, `PlayerInput` будет приходить на сервер по сети,
//! а `Transform`/`MotionState` реплицироваться обратно.

use bevy::prelude::*;

pub mod movement;

pub use movement::*;

pub struct SharedPlugin;

impl Plugin for SharedPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(FixedUpdate, simulate_players);
    }
}
