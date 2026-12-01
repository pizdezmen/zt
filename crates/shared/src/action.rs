//! Разовые действия персонажа: прыжок, кувырок, удары, жесты. Что это за
//! действие, сколько длится, когда отрывается от земли и сколько сил стоит.
//! Ядро: кто и чем бьёт, считают механики.

use bevy::prelude::*;
use serde::{Deserialize, Serialize};

/// Разовые действия: прыжок, кувырок, удары, жесты.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Reflect, Serialize, Deserialize)]
pub enum Action {
    Jump,
    RunningJump,
    Roll,
    Slide,
    Punch,
    Kick,
    Throw,
    Wave,
    ThumbsUp,
    Point,
    Drink,
    /// Удар холодным оружием наотмашь (бита), см. [`crate::melee`].
    Swing,
    /// Удар сверху вниз (топор).
    Chop,
    /// Тычок (нож).
    Stab,
}

impl Action {
    /// Длительность в секундах (по длине клипа с Mixamo, 30 кадров/с).
    pub fn duration(self) -> f32 {
        let frames = match self {
            Action::Jump => 58.0,
            Action::RunningJump => 28.0,
            Action::Roll => 36.0,
            Action::Slide => 47.0,
            Action::Punch => 31.0,
            Action::Kick => 66.0,
            Action::Throw => 67.0,
            Action::Wave => 143.0,
            Action::ThumbsUp => 126.0,
            Action::Point => 84.0,
            Action::Drink => 267.0,
            // Удары оружием без клипов (рука ведётся кодом у клиента), по
            // ощущению: бита 0,8 с, топор 1 с, нож 0,5 с.
            Action::Swing => 24.0,
            Action::Chop => 30.0,
            Action::Stab => 15.0,
        };
        frames / 30.0
    }

    /// Скорость вперёд во время действия, м/с. 0 = стоит на месте.
    pub fn forward_speed(self) -> f32 {
        match self {
            Action::RunningJump => 4.5,
            Action::Roll => 4.0,
            Action::Slide => 4.5,
            _ => 0.0,
        }
    }

    /// Когда тело отрывается от земли (с начала действия, с) и с какой
    /// скоростью вверх (м/с). Подобрано по клипам Mixamo: бёдра в анимации
    /// поднимаются на ту же высоту и в то же время, что и тело в физике.
    pub fn takeoff(self) -> Option<(f32, f32)> {
        match self {
            // Подъём бёдер 0,59 м, вершина на 0,83 с.
            Action::Jump => Some((0.49, 3.4)),
            // Подъём бёдер 0,44 м, вершина на 0,37 с.
            Action::RunningJump => Some((0.07, 2.94)),
            _ => None,
        }
    }

    /// Удар оружием: когда он доходит до цели, с от начала действия.
    pub fn melee_hit_at(self) -> Option<f32> {
        match self {
            Action::Swing => Some(0.35),
            Action::Chop => Some(0.5),
            Action::Stab => Some(0.2),
            _ => None,
        }
    }

    /// Сколько сил стоит действие ([`crate::movement::MoveLimits::effort`]).
    /// Не хватает: не начинается.
    pub fn effort_cost(self) -> f32 {
        match self {
            Action::Swing => 12.0,
            Action::Chop => 18.0,
            Action::Stab => 6.0,
            _ => 0.0,
        }
    }

    /// Жесты прерываются, если игрок пошёл.
    pub fn cancel_on_move(self) -> bool {
        matches!(
            self,
            Action::Wave | Action::ThumbsUp | Action::Point | Action::Drink
        )
    }
}

