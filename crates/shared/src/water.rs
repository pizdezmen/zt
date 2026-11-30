//! Вода в игре: озёра и реки из плана мира.
//!
//! Правила простые, одни на сервере и у клиента:
//! - мелко (вода ниже пояса): идёшь, но медленнее, чем глубже, тем медленнее;
//! - глубже [`SWIM_DEPTH`] до дна: персонаж плывёт, голова и плечи над водой,
//!   медленно ([`SWIM_SPEED`]), без бега, прыжков и смены позы;
//! - зомби не плавают: в воду глубже [`ZOMBIE_MAX_DEPTH`] не заходят, на
//!   глубине от них можно укрыться;
//! - машина в воде выше днища теряет тягу (мотор захлёбывается) и вязнет,
//!   глубже выехать уже не может, только медленно ползёт.
//!
//! Уровень воды берётся из плана мира ([`Plan::water_level`]), ровно там,
//! где клиент рисует воду.

use crate::terrain::{Plan, Terrain};

/// Глубина до дна, с которой персонаж плывёт, м. Тело 1,8 м: плывёт по грудь.
pub const SWIM_DEPTH: f32 = 1.3;
/// Скорость вплавь, м/с.
pub const SWIM_SPEED: f32 = 1.2;
/// Как быстро тело всплывает к поверхности и опускается к ней, м/с.
pub const FLOAT_SPEED_UP: f32 = 1.5;
pub const FLOAT_SPEED_DOWN: f32 = 3.0;
/// Вода по ноги не мешает; глубже скорость падает до [`WADE_MIN_SPEED`]
/// доли к [`SWIM_DEPTH`].
pub const WADE_START: f32 = 0.3;
pub const WADE_MIN_SPEED: f32 = 0.5;
/// Глубже этого до дна зомби не заходят, м.
pub const ZOMBIE_MAX_DEPTH: f32 = 1.0;

/// Вода в точке.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WaterHere {
    /// Уровень воды, м.
    pub level: f32,
    /// Глубина от поверхности до дна (земли), м. Больше 0.
    pub depth: f32,
}

/// Вода над землёй в точке (X, Z), если там есть вода.
pub fn water_at(terrain: &Terrain, plan: &Plan, x: f32, z: f32) -> Option<WaterHere> {
    let level = plan.water_level(x, z)?;
    let depth = level - terrain.height(x, z);
    (depth > 0.0).then_some(WaterHere { level, depth })
}

/// Во сколько раз медленнее идти, если ноги на `feet_y`, а вода на `level`.
pub fn wading_factor(level: f32, feet_y: f32) -> f32 {
    let sub = level - feet_y;
    let k = ((sub - WADE_START) / (SWIM_DEPTH - WADE_START)).clamp(0.0, 1.0);
    1.0 - (1.0 - WADE_MIN_SPEED) * k
}

/// Где ступни плывущего: ниже поверхности на [`SWIM_DEPTH`].
pub fn float_feet(level: f32) -> f32 {
    level - SWIM_DEPTH
}

/// Плывёт ли персонаж: дно глубже [`SWIM_DEPTH`], и тело уже в воде (ноги
/// не выше линии плавания; кто падает с моста, плывёт, как долетит).
pub fn is_swimming(water: Option<WaterHere>, feet_y: f32) -> bool {
    water.is_some_and(|w| w.depth > SWIM_DEPTH && feet_y <= float_feet(w.level) + 0.05)
}

/// Тяга машины в воде: 1 = как на суше. `bottom` = высота днища (центра
/// масс) машины. Вода по колёса не мешает, по двери почти глушит мотор.
pub fn vehicle_throttle(level: f32, bottom: f32) -> f32 {
    let sub = level - bottom;
    1.0 - 0.85 * ((sub + 0.2) / 0.6).clamp(0.0, 1.0)
}

/// Как сильно вода тормозит машину, доля скорости в секунду.
pub fn vehicle_drag(level: f32, bottom: f32) -> f32 {
    1.2 * (level - bottom + 0.3).clamp(0.0, 1.5)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wading_and_swimming() {
        assert_eq!(wading_factor(10.0, 10.0), 1.0);
        assert!((wading_factor(10.0, 10.0 - SWIM_DEPTH) - WADE_MIN_SPEED).abs() < 1e-5);
        let deep = Some(WaterHere { level: 10.0, depth: 3.0 });
        assert!(is_swimming(deep, float_feet(10.0)));
        assert!(!is_swimming(deep, 11.0), "над водой (на мосту) не плывёт");
        assert!(!is_swimming(Some(WaterHere { level: 10.0, depth: 1.0 }), 9.0));
        assert_eq!(vehicle_throttle(0.0, 1.0), 1.0);
        assert!(vehicle_throttle(1.0, 0.5) < 0.2);
    }
}
