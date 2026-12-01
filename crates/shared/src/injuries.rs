//! Травмы игрока: кровотечение и перелом ноги, и урон от голода и жажды.
//!
//! - Удар зомби иногда ранит: с шансом [`BLEED_CHANCE`] начинается
//!   кровотечение, с шансом [`FRACTURE_CHANCE`] ломается нога.
//! - Кровотечение отнимает здоровье, пока его не остановят бинтом или
//!   аптечкой. Со сломанной ногой нельзя бегать, лечит аптечка.
//! - Сытость или вода на нуле тоже понемногу отнимают здоровье.
//!
//! Травмы решает сервер, клиенту они приходят компонентом [`Injuries`] на
//! персонаже (у своего он предсказывается, потому что перелом мешает бегу).
//! Чем лечить, написано в `items.ron` (`heal`, `cures`).
//!
//! Все числа подобраны на глаз.

use bevy::prelude::*;
use serde::{Deserialize, Serialize};

use crate::movement::{MoveLimits, MoveSet};

/// Перелом в шаге движения: перед шагом запрещает бег.
pub fn plugin(app: &mut App) {
    app.add_systems(FixedUpdate, injury_limits.in_set(MoveSet::Limits));
}

fn injury_limits(mut players: Query<(&Injuries, &mut MoveLimits)>) {
    for (injuries, mut limits) in &mut players {
        limits.can_sprint &= injuries.can_sprint();
    }
}

/// Шанс кровотечения от удара зомби.
pub const BLEED_CHANCE: f32 = 0.3;
/// Шанс перелома ноги от удара зомби.
pub const FRACTURE_CHANCE: f32 = 0.05;
/// Кровотечение: здоровья в секунду (полное уходит за 200 с).
pub const BLEED_PER_SEC: f32 = 0.5;
/// Сытость на нуле: здоровья в секунду (полное уходит за 1000 с).
pub const STARVING_PER_SEC: f32 = 0.1;
/// Вода на нуле: здоровья в секунду (полное уходит за 500 с).
pub const THIRST_PER_SEC: f32 = 0.2;

/// Вид травмы.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Reflect)]
pub enum Injury {
    Bleeding,
    Fracture,
}

impl Injury {
    pub const ALL: [Injury; 2] = [Injury::Bleeding, Injury::Fracture];

    /// Название на плашке.
    pub fn label(self) -> &'static str {
        match self {
            Injury::Bleeding => "Кровотечение",
            Injury::Fracture => "Перелом ноги",
        }
    }
}

/// Травмы персонажа игрока.
#[derive(Component, Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Reflect)]
#[require(MoveLimits)]
pub struct Injuries {
    pub bleeding: bool,
    pub fracture: bool,
}

impl Injuries {
    pub fn has(&self, injury: Injury) -> bool {
        match injury {
            Injury::Bleeding => self.bleeding,
            Injury::Fracture => self.fracture,
        }
    }

    fn set(&mut self, injury: Injury, on: bool) {
        match injury {
            Injury::Bleeding => self.bleeding = on,
            Injury::Fracture => self.fracture = on,
        }
    }

    /// Вылечить. `true`, если такая травма была.
    pub fn cure(&mut self, injury: Injury) -> bool {
        let had = self.has(injury);
        self.set(injury, false);
        had
    }

    /// Удар зомби. `roll_bleed` и `roll_fracture`: случайные числа 0..1.
    pub fn zombie_hit(&mut self, roll_bleed: f32, roll_fracture: f32) {
        if roll_bleed < BLEED_CHANCE {
            self.bleeding = true;
        }
        if roll_fracture < FRACTURE_CHANCE {
            self.fracture = true;
        }
    }

    /// Можно ли бежать (со сломанной ногой нельзя).
    pub fn can_sprint(&self) -> bool {
        !self.fracture
    }

    /// Сколько здоровья в секунду отнимает кровотечение.
    pub fn bleed_rate(&self) -> f32 {
        if self.bleeding { BLEED_PER_SEC } else { 0.0 }
    }
}

/// Сколько здоровья в секунду отнимают голод и жажда.
pub fn hunger_rate(food: f32, water: f32) -> f32 {
    let mut rate = 0.0;
    if food <= 0.0 {
        rate += STARVING_PER_SEC;
    }
    if water <= 0.0 {
        rate += THIRST_PER_SEC;
    }
    rate
}

/// Простые случайные числа для сервера (xorshift): без новой зависимости.
#[derive(Debug, Clone, Copy)]
pub struct Dice(u32);

impl Default for Dice {
    fn default() -> Self {
        Self(0x9E37_79B9)
    }
}

impl Dice {
    /// Число от 0 до 1.
    pub fn roll(&mut self) -> f32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        (x >> 8) as f32 / (1u32 << 24) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hits_sometimes_injure() {
        let mut dice = Dice::default();
        let (mut bleeds, mut breaks) = (0, 0);
        for _ in 0..10_000 {
            let mut i = Injuries::default();
            i.zombie_hit(dice.roll(), dice.roll());
            bleeds += i.bleeding as u32;
            breaks += i.fracture as u32;
        }
        assert!((2_700..3_300).contains(&bleeds), "{bleeds}");
        assert!((350..650).contains(&breaks), "{breaks}");
    }

    #[test]
    fn cure_and_effects() {
        let mut i = Injuries {
            bleeding: true,
            fracture: true,
        };
        assert!(!i.can_sprint());
        assert_eq!(i.bleed_rate(), BLEED_PER_SEC);
        assert!(i.cure(Injury::Bleeding));
        assert!(!i.cure(Injury::Bleeding));
        assert_eq!(i.bleed_rate(), 0.0);
        assert!(i.cure(Injury::Fracture));
        assert!(i.can_sprint());
        assert_eq!(hunger_rate(10.0, 10.0), 0.0);
        assert_eq!(hunger_rate(0.0, 0.0), STARVING_PER_SEC + THIRST_PER_SEC);
    }
}
