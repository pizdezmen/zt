//! Ближний бой: бита, нож, топор.
//!
//! Удар это разовое действие персонажа ([`Action::Swing`], [`Action::Chop`],
//! [`Action::Stab`]), как прыжок или удар рукой: игрок жмёт кнопку удара с
//! оружием в руках, удар идёт в симуляции движения (у своего игрока
//! предсказывается), стоит выносливости ([`crate::action::Action::effort_cost`]). Без сил
//! удар не начинается.
//!
//! Кого задело, решает сервер сам (см. `server::melee`), без заявок от
//! клиента: в момент удара ([`Action::melee_hit_at`]) он берёт зомби перед
//! игроком в пределах досягаемости и угла ([`pick_targets`]) и отнимает
//! здоровье. Клиент в тот же момент той же функцией находит зомби, как они у
//! него нарисованы, и рисует кровь (только картинка).

use bevy::prelude::*;
use serde::Deserialize;

use crate::movement::{Action, BODY_RADIUS, MotionState};

/// Как бьёт оружие.
#[derive(Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum MeleeStyle {
    /// Наотмашь сбоку (бита).
    Swing,
    /// Сверху вниз (топор).
    Chop,
    /// Тычок вперёд (нож).
    Stab,
}

impl MeleeStyle {
    /// Какое действие персонажа этот удар.
    pub fn action(self) -> Action {
        match self {
            MeleeStyle::Swing => Action::Swing,
            MeleeStyle::Chop => Action::Chop,
            MeleeStyle::Stab => Action::Stab,
        }
    }
}

/// Описание холодного оружия (часть предмета в `assets/items.ron`, поле `melee`).
#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct MeleeDef {
    pub style: MeleeStyle,
    /// Урон за удар.
    pub damage: f32,
    /// Досягаемость: от центра игрока до края тела зомби, м.
    pub reach: f32,
    /// Половина угла перед игроком, в котором задевает, градусов.
    pub arc: f32,
    /// Скольких зомби задевает один удар (ближайших).
    #[serde(default = "one")]
    pub targets: u8,
    /// Модель (`assets/weapons/<model>.glb`).
    pub model: String,
}

fn one() -> u8 {
    1
}

/// Разница высот, при которой ещё достаёт, м.
pub const MAX_HEIGHT_GAP: f32 = 1.2;

/// Достаёт ли удар до тела, которое стоит в `target` (ступни). Игрок стоит
/// в `feet` и смотрит в `facing`. `Some(расстояние)`, если достаёт.
pub fn reaches(feet: Vec3, facing: Vec2, def: &MeleeDef, target: Vec3) -> Option<f32> {
    if (target.y - feet.y).abs() > MAX_HEIGHT_GAP {
        return None;
    }
    let to = target.xz() - feet.xz();
    let d = to.length();
    if d - BODY_RADIUS > def.reach {
        return None;
    }
    if d < 1e-3 {
        return Some(d);
    }
    // Угол до края тела, а не до центра: широкий зомби сбоку тоже задет.
    let facing = facing.normalize_or(Vec2::Y);
    let angle = facing.angle_to(to / d).abs();
    let edge = (BODY_RADIUS / d).min(1.0).asin();
    (angle - edge <= def.arc.to_radians()).then_some(d)
}

/// Кого задевает удар: ключи ближайших тел, до которых достаёт, не больше
/// [`MeleeDef::targets`]. `bodies`: (ключ, ступни).
pub fn pick_targets<K>(
    feet: Vec3,
    facing: Vec2,
    def: &MeleeDef,
    bodies: impl IntoIterator<Item = (K, Vec3)>,
) -> Vec<K> {
    let mut hit: Vec<(f32, K)> = bodies
        .into_iter()
        .filter_map(|(key, at)| Some((reaches(feet, facing, def, at)?, key)))
        .collect();
    hit.sort_by(|a, b| a.0.total_cmp(&b.0));
    hit.into_iter()
        .take(def.targets.max(1) as usize)
        .map(|(_, key)| key)
        .collect()
}

/// Удар дошёл до цели на этом тике (время действия перешло момент удара).
/// `dt`: длина тика. Возвращает, каким действием ударил.
pub fn struck_this_tick(state: &MotionState, dt: f32) -> Option<Action> {
    let active = state.action?;
    let at = active.action.melee_hit_at()?;
    (active.elapsed - dt < at && active.elapsed >= at).then_some(active.action)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bat() -> MeleeDef {
        MeleeDef {
            style: MeleeStyle::Swing,
            damage: 45.0,
            reach: 1.6,
            arc: 60.0,
            targets: 2,
            model: "bat".into(),
        }
    }

    #[test]
    fn reach_and_angle() {
        let def = bat();
        let feet = Vec3::ZERO;
        let facing = Vec2::Y; // вперёд = +Z
        assert!(reaches(feet, facing, &def, Vec3::new(0.0, 0.0, 1.5)).is_some());
        // Далеко.
        assert!(reaches(feet, facing, &def, Vec3::new(0.0, 0.0, 2.5)).is_none());
        // За спиной.
        assert!(reaches(feet, facing, &def, Vec3::new(0.0, 0.0, -1.0)).is_none());
        // Сбоку под 70°: край тела ещё в угле 60°? На 1 м край даёт ~17°.
        let side = Vec3::new(70f32.to_radians().sin(), 0.0, 70f32.to_radians().cos());
        assert!(reaches(feet, facing, &def, side).is_some());
        let side = Vec3::new(85f32.to_radians().sin(), 0.0, 85f32.to_radians().cos());
        assert!(reaches(feet, facing, &def, side).is_none());
        // Слишком высоко (на крыше).
        assert!(reaches(feet, facing, &def, Vec3::new(0.0, 2.0, 1.0)).is_none());
    }

    #[test]
    fn nearest_first() {
        let def = bat();
        let bodies = [
            (1, Vec3::new(0.0, 0.0, 1.6)),
            (2, Vec3::new(0.0, 0.0, 0.8)),
            (3, Vec3::new(0.3, 0.0, 1.2)),
            (4, Vec3::new(0.0, 0.0, -1.0)),
        ];
        assert_eq!(pick_targets(Vec3::ZERO, Vec2::Y, &def, bodies), vec![2, 3]);
    }
}
