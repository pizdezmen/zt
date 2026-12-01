//! Здоровье игрока.
//!
//! Здоровье меняет только сервер (урон событием, см. `server::player_damage`),
//! клиентам оно приходит по сети вместе с персонажем. Клиент рисует его
//! полосой внизу слева.
//!
//! На нуле игрок умирает и сразу появляется заново у места появления мира с
//! полным здоровьем (инвентарь остаётся при нём). Счётчик смертей растёт на 1:
//! по нему клиент понимает, что надо показать «Вы погибли».

use bevy::prelude::*;
use serde::{Deserialize, Serialize};

/// Здоровье игрока по сети: меняет только сервер.
pub fn register(app: &mut App) {
    use lightyear::prelude::*;
    app.component::<PlayerHealth>().replicate();
}

/// Числа игрока (`assets/player.ron`).
#[derive(Debug, Clone, Deserialize)]
pub struct PlayerStats {
    /// Здоровье игрока целиком.
    pub health: f32,
}

crate::builtin_stats!(stats, PlayerStats, "player.ron");

/// Здоровье игрока (на персонаже игрока, сервер меняет, клиентам приходит).
#[derive(Component, Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PlayerHealth {
    pub current: f32,
    pub max: f32,
    /// Сколько раз игрок умер (растёт на 1 с каждой смертью).
    pub deaths: u32,
}

impl Default for PlayerHealth {
    fn default() -> Self {
        Self {
            current: stats().health,
            max: stats().health,
            deaths: 0,
        }
    }
}

impl PlayerHealth {
    /// Доля здоровья от 0 до 1.
    pub fn fraction(&self) -> f32 {
        if self.max <= 0.0 {
            return 0.0;
        }
        (self.current / self.max).clamp(0.0, 1.0)
    }

    pub fn is_dead(&self) -> bool {
        self.current <= 0.0
    }
}

/// Отнять здоровье. `true`, если от этого игрок умер (здоровье дошло до 0).
/// Само появление заново делает сервер.
pub fn damage(health: &mut PlayerHealth, amount: f32) -> bool {
    if health.is_dead() || amount <= 0.0 {
        return false;
    }
    health.current = (health.current - amount).max(0.0);
    health.is_dead()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dies_once_at_zero() {
        let mut h = PlayerHealth::default();
        assert!(!damage(&mut h, 60.0));
        assert_eq!(h.current, 40.0);
        assert!(damage(&mut h, 60.0));
        assert_eq!(h.current, 0.0);
        // Уже мёртвый второй раз не умирает.
        assert!(!damage(&mut h, 10.0));
        assert_eq!(h.fraction(), 0.0);
    }
}
