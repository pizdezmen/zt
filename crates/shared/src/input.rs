//! Ввод игрока по тикам.
//!
//! Клиент каждый тик кладёт в `ActionState<PlayerInput>` снимок того, что нажато.
//! lightyear хранит эти снимки по номеру тика, шлёт их на сервер и при откате
//! отдаёт симуляции те же самые снимки ещё раз. Поэтому симуляция ввод не меняет.
//!
//! Разовые нажатия (присесть, прыжок, удар) передаются счётчиками: каждое
//! нажатие увеличивает счётчик на 1. Симуляция помнит, до какого значения она
//! уже дошла ([`HandledPresses`]), и срабатывает только на новое значение.
//! Так нажатие не теряется и не срабатывает дважды, даже если снимок пришёл
//! повторно (lightyear повторяет последний ввод, когда пакет потерялся).

use bevy::{ecs::entity::MapEntities, prelude::*};
use serde::{Deserialize, Serialize};

use crate::movement::Action;

/// Что нажал игрок на одном тике.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Reflect)]
pub struct PlayerInput {
    /// Направление движения в мире (X, Z), длина от 0 до 1.
    pub move_dir: Vec2,
    /// Куда смотрит игрок, в мире (X, Z).
    pub aim: Option<Vec2>,
    pub walk: bool,
    pub sprint: bool,
    /// В машине: руль (X, -1 влево .. 1 вправо) и газ (Y, 1 вперёд, -1 тормоз
    /// и задний ход). Не зависит от камеры.
    pub drive: Vec2,
    /// В машине: ручной тормоз.
    pub handbrake: bool,
    /// Целится (правая кнопка мыши с оружием в руках): руки подняты, оружие
    /// смотрит в прицел, бегом не бежит.
    pub aiming: bool,
    /// Куда смотрит прицел по высоте, радианы (вверх больше нуля).
    pub pitch: f32,
    pub presses: Presses,
}

impl MapEntities for PlayerInput {
    fn map_entities<M: EntityMapper>(&mut self, _entity_mapper: &mut M) {}
}

/// Счётчики разовых нажатий. Растут на 1 с каждым нажатием и идут по кругу.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq, Reflect)]
pub struct Presses {
    pub crouch: u8,
    pub prone: u8,
    pub action: u8,
    /// Сесть в машину или выйти из неё (решает сервер, см. `vehicle`).
    pub use_vehicle: u8,
    /// Какое действие нажато последним.
    pub last_action: Option<Action>,
}

impl Presses {
    pub fn press_crouch(&mut self) {
        self.crouch = self.crouch.wrapping_add(1);
    }

    pub fn press_prone(&mut self) {
        self.prone = self.prone.wrapping_add(1);
    }

    pub fn press_use_vehicle(&mut self) {
        self.use_vehicle = self.use_vehicle.wrapping_add(1);
    }

    pub fn press_action(&mut self, action: Action) {
        self.action = self.action.wrapping_add(1);
        self.last_action = Some(action);
    }
}

/// До каких значений счётчиков симуляция уже дошла. Это часть состояния
/// персонажа: при откате lightyear возвращает его вместе с позицией.
#[derive(Component, Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Reflect)]
pub struct HandledPresses(pub Option<Presses>);

/// Новые нажатия на этом тике.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NewPresses {
    pub crouch: bool,
    pub prone: bool,
    pub action: Option<Action>,
}

impl HandledPresses {
    /// Сравнивает счётчики с прошлыми и запоминает новые.
    /// Самый первый ввод только запоминается: у клиента счётчики могли уже
    /// накрутиться до того, как появился персонаж.
    pub fn take_new(&mut self, presses: Presses) -> NewPresses {
        let Some(prev) = self.0.replace(presses) else {
            return NewPresses::default();
        };
        NewPresses {
            crouch: prev.crouch != presses.crouch,
            prone: prev.prone != presses.prone,
            action: (prev.action != presses.action)
                .then_some(presses.last_action)
                .flatten(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn press_fires_once() {
        let mut handled = HandledPresses::default();
        let mut presses = Presses::default();
        assert_eq!(handled.take_new(presses), NewPresses::default());

        presses.press_action(Action::Jump);
        presses.press_crouch();
        let fresh = handled.take_new(presses);
        assert_eq!(fresh.action, Some(Action::Jump));
        assert!(fresh.crouch);
        assert!(!fresh.prone);

        // Тот же снимок ещё раз (повтор ввода): ничего нового.
        assert_eq!(handled.take_new(presses), NewPresses::default());
    }

    #[test]
    fn first_input_is_only_remembered() {
        let mut handled = HandledPresses::default();
        let mut presses = Presses::default();
        presses.press_action(Action::Punch);
        assert_eq!(handled.take_new(presses), NewPresses::default());
    }
}
