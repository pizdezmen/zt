//! Топливо и прочность машины, урон от наезда и ударов.
//!
//! Всё это решает сервер (`server::vehicle_wear`), клиентам [`VehicleWear`]
//! приходит по сети: водителю, чтобы его предсказание тоже не ехало с пустым
//! баком, и всем, чтобы показать на экране.
//!
//! - Топливо тратится, пока водитель жмёт газ: по пройденному пути
//!   ([`VehicleSpec::fuel_per_km`]). Пустой бак = мотор не тянет, тормоза
//!   работают.
//! - Прочность ([`VehicleSpec::durability`]) отнимают удары кузова (стена,
//!   дом, другая машина, жёсткое падение) и сбитые зомби. На нуле машина
//!   сломана: мотор не тянет, как с пустым баком.
//! - Канистра доливает бак, ремнабор чинит (держать в руках, E у машины).
//!
//! Числа подобраны на глаз, все здесь.

use bevy::prelude::*;
use serde::{Deserialize, Serialize};

use super::VehicleSpec;

/// Медленнее этого (м/с) машина зомби не сбивает, а только отодвигает.
pub const RAM_MIN_SPEED: f32 = 3.0;
/// Урон зомби за каждый м/с сверх [`RAM_MIN_SPEED`] у машины в 1200 кг
/// (тяжелее бьёт сильнее, как корень из массы). 10 м/с (36 км/ч) у легковой
/// = 98 урона, почти наверняка насмерть (у зомби 100).
pub const RAM_DAMAGE_PER_SPEED: f32 = 14.0;
/// Масса зомби для отдачи: столько теряет машина в скорости, когда сбивает
/// зомби (зомби улетает со скоростью машины), кг.
pub const ZOMBIE_MASS: f32 = 70.0;
/// Прочности теряет машина за сбитого зомби на каждый м/с скорости.
pub const RAM_WEAR_PER_SPEED: f32 = 0.4;
/// Резкая смена скорости за один тик (удар), м/с, ниже которой урона нет:
/// обычный тормоз и кочки дают меньше 1.
pub const CRASH_MIN_DV: f32 = 6.0;
/// Урон прочности за каждый м/с удара сверх [`CRASH_MIN_DV`]. Легковая в
/// стену на 50 км/ч (14 м/с) теряет около 120 из 300.
pub const CRASH_DAMAGE_PER_DV: f32 = 15.0;
/// Сколько литров в одной канистре.
pub const JERRYCAN_LITERS: f32 = 20.0;
/// Какую долю прочности чинит один ремнабор.
pub const REPAIR_KIT_SHARE: f32 = 0.5;
/// Ключи вещей в `items.ron`.
pub const JERRYCAN_KEY: &str = "jerrycan";
pub const REPAIR_KIT_KEY: &str = "repair_kit";

/// Сколько топлива в баке (л) и сколько осталось прочности. Решает сервер.
#[derive(Component, Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct VehicleWear {
    pub fuel: f32,
    pub condition: f32,
}

impl VehicleWear {
    /// Полный бак и целая машина.
    pub fn full(spec: &VehicleSpec) -> Self {
        Self {
            fuel: spec.fuel_tank,
            condition: spec.durability,
        }
    }

    /// Найденная в мире машина: бак заполнен на 10–60 %, одинаково для
    /// одного и того же места (`id` = номер места).
    pub fn found(spec: &VehicleSpec, id: u64) -> Self {
        let mut x = id.wrapping_add(0x9E37_79B9_7F4A_7C15);
        x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        x ^= x >> 31;
        let unit = (x >> 40) as f32 / (1u64 << 24) as f32;
        Self {
            fuel: spec.fuel_tank * (0.1 + 0.5 * unit),
            condition: spec.durability,
        }
    }

    pub fn broken(&self) -> bool {
        self.condition <= 0.0
    }

    pub fn empty(&self) -> bool {
        self.fuel <= 0.0
    }

    /// Мотор тянет: есть топливо и машина не сломана.
    pub fn engine_works(&self) -> bool {
        !self.broken() && !self.empty()
    }

    /// Отнять прочность.
    pub fn damage(&mut self, amount: f32) {
        self.condition = (self.condition - amount.max(0.0)).max(0.0);
    }

    /// Состояние долей от целого (0..1).
    pub fn condition_share(&self, spec: &VehicleSpec) -> f32 {
        (self.condition / spec.durability).clamp(0.0, 1.0)
    }
}

/// Сколько урона получает зомби, которого сбила машина на скорости `speed`.
pub fn ram_damage_to_zombie(spec: &VehicleSpec, speed: f32) -> f32 {
    (speed - RAM_MIN_SPEED).max(0.0) * RAM_DAMAGE_PER_SPEED * (spec.mass / 1200.0).sqrt()
}

/// Сколько прочности теряет машина, сбив зомби на скорости `speed`.
pub fn ram_wear(speed: f32) -> f32 {
    if speed < RAM_MIN_SPEED { 0.0 } else { speed * RAM_WEAR_PER_SPEED }
}

/// Урон машине от удара: скорость за один тик поменялась на `dv` м/с.
pub fn crash_damage(dv: f32) -> f32 {
    (dv - CRASH_MIN_DV).max(0.0) * CRASH_DAMAGE_PER_DV
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vehicle::VehicleKind;

    #[test]
    fn fast_car_kills_zombie_slow_does_not() {
        let car = VehicleKind::CarMedium.spec();
        assert_eq!(ram_damage_to_zombie(car, 2.0), 0.0);
        assert!(ram_damage_to_zombie(car, 6.0) < crate::zombie::ZOMBIE_HEALTH);
        assert!(ram_damage_to_zombie(car, 11.0) >= crate::zombie::ZOMBIE_HEALTH);
        // Грузовик тяжелее: на той же скорости бьёт сильнее.
        let truck = VehicleKind::ArmyTruck.spec();
        assert!(ram_damage_to_zombie(truck, 6.0) > ram_damage_to_zombie(car, 6.0));
    }

    #[test]
    fn every_kind_has_fuel_and_durability() {
        for kind in VehicleKind::ALL {
            let s = kind.spec();
            assert!(s.fuel_tank > 0.0 && s.fuel_per_km > 0.0 && s.durability > 0.0, "{}", s.id);
            let w = VehicleWear::full(s);
            assert!(w.engine_works());
        }
    }

    #[test]
    fn crash_needs_a_real_hit() {
        assert_eq!(crash_damage(1.0), 0.0);
        assert!(crash_damage(14.0) > 100.0);
    }
}
