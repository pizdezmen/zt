//! Вокруг чего грузить мир (землю, деревья, дома) в физику.
//!
//! Мир грузится вокруг персонажей и тел с меткой [`LoadsWorld`], которых
//! считает этот процесс: у клиента свой персонаж и своя машина, у сервера
//! все. Чужое у клиента (`Interpolated`) мир не грузит. Метку ставит
//! механика, ядро о машинах не знает.

use avian3d::prelude::Position;
use bevy::prelude::*;
use lightyear::prelude::Interpolated;

use crate::movement::{Character, SimPosition};

/// Тело (не персонаж), вокруг которого грузится мир, например машина.
/// Место берётся из его `Position` в физике.
#[derive(Component, Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoadsWorld;

/// Персонажи, вокруг которых грузить мир.
pub type StreamCharacters<'w, 's> =
    Query<'w, 's, &'static SimPosition, (With<Character>, Without<Interpolated>)>;

/// Тела с [`LoadsWorld`], вокруг которых грузить мир.
pub type StreamLoaders<'w, 's> =
    Query<'w, 's, &'static Position, (With<LoadsWorld>, Without<Interpolated>)>;

/// Точки, вокруг которых грузить землю и дома.
///
/// Толпа стоит плотно: от каждых 0,5 м берём одну точку, иначе на тысячах
/// зомби одни и те же куски проверялись бы тысячи раз. Грузится с запасом,
/// полметра на это не влияют.
pub fn stream_points(characters: &StreamCharacters, loaders: &StreamLoaders) -> Vec<Vec3> {
    let mut seen = bevy::platform::collections::HashSet::new();
    characters
        .iter()
        .map(|p| p.0)
        .chain(loaders.iter().map(|p| p.0))
        .filter(|p| seen.insert(((p.x * 2.0).floor() as i32, (p.z * 2.0).floor() as i32)))
        .collect()
}
