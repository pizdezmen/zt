//! Звуки, о которых другим игрокам сообщает сервер.
//!
//! Почти всё, что звучит, клиент и так видит сам: выстрелы приходят
//! [`crate::weapon::ShotFired`], шаги и машины идут по сети как движение,
//! смерть зомби приходит трупом. Сюда попадает только то, что иначе
//! до чужих игроков не доходит (например, чужая перезарядка).

use bevy::prelude::*;
use lightyear::prelude::*;
use serde::{Deserialize, Serialize};

/// Что прозвучало.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SoundKind {
    /// Кто-то начал перезаряжать оружие.
    Reload,
}

/// Сервер игрокам рядом: в точке `at` прозвучал звук `kind`.
/// Тому, кто его издал, не шлётся: он свой звук уже сыграл сам.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SoundAt {
    pub kind: SoundKind,
    pub at: Vec3,
}

/// На каком расстоянии от звука игрокам о нём сообщают, м.
pub const HEAR_RANGE: f32 = 40.0;

/// Без гарантии: потерянный звук не страшен.
pub struct SoundChannel;

pub fn register(app: &mut App) {
    app.add_channel::<SoundChannel>(ChannelSettings {
        mode: ChannelMode::UnorderedUnreliable,
        ..default()
    })
    .add_direction(NetworkDirection::ServerToClient);
    app.register_message::<SoundAt>()
        .add_direction(NetworkDirection::ServerToClient);
}
