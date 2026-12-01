//! Виды машин: все ездящие машины из набора Synty POLYGON Apocalypse.
//!
//! Числа каждого вида лежат в `assets/vehicles.ron` (правило 9 в
//! `docs/architecture.md`). Размеры кузова, колёс и руля сняты с моделей:
//! tools/convert_synty_vehicles.py печатает их при сборке
//! `assets/vehicles/<вид>.glb`. Поменял модель: перенеси числа в файл, иначе
//! колёса и люди окажутся не на своих местах. Масса, разгон, скорость и
//! места подобраны на глаз под каждую машину.
//! Пружины, амортизаторы, тормоза считаются из массы (см. методы
//! [`VehicleSpec`]): у всех машин подвеска садится одинаково и держит так же,
//! как у первой легковой.
//!
//! Новый вид: строчка в [`VehicleKind`] и [`VehicleKind::ALL`], его числа в
//! `assets/vehicles.ron`, и та же строчка в KINDS скрипта. Меню
//! разработчика (F1) покажет его само.

use bevy::prelude::*;
use serde::{Deserialize, Serialize};

use super::{MAX_WHEELS, SUSPENSION_REST};
use crate::movement::GRAVITY;

/// Вид машины. Идёт по сети вместе с машиной ([`super::Vehicle`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Reflect, Serialize, Deserialize)]
pub enum VehicleKind {
    /// Легковая (кроссовер), первая машина в игре.
    #[default]
    CarMedium,
    Ambulance,
    ArmyTruck,
    BigRig,
    Buggy,
    Camper,
    GolfCart,
    HotRod,
    IceCream,
    Muscle,
    NewsVan,
    PrisonBus,
    Ute,
    Moped,
    Motorbike,
    /// Мотоцикл с переделкой под апокалипсис (длинный, с багажом).
    MotorbikeApoco,
}

impl VehicleKind {
    /// Все виды, по порядку меню.
    pub const ALL: [Self; 16] = [
        Self::CarMedium,
        Self::Ute,
        Self::Muscle,
        Self::HotRod,
        Self::Buggy,
        Self::GolfCart,
        Self::Moped,
        Self::Motorbike,
        Self::MotorbikeApoco,
        Self::NewsVan,
        Self::IceCream,
        Self::Ambulance,
        Self::Camper,
        Self::ArmyTruck,
        Self::BigRig,
        Self::PrisonBus,
    ];

    pub fn spec(self) -> &'static VehicleSpec {
        &SPECS[self as usize]
    }
}

/// Виды машин из `assets/vehicles.ron`, по порядку [`VehicleKind`]. Файл
/// вшит в игру и сервер, поэтому у всех одни и те же числа.
static SPECS: std::sync::LazyLock<Vec<VehicleSpec>> = std::sync::LazyLock::new(|| {
    load_specs(include_str!("../../../../assets/vehicles.ron")).unwrap_or_else(|e| panic!("assets/vehicles.ron: {e}"))
});

/// Прочитать виды машин из текста RON (вид → числа). Каждый вид должен быть.
pub fn load_specs(text: &str) -> Result<Vec<VehicleSpec>, String> {
    let mut map: std::collections::HashMap<VehicleKind, VehicleSpec> = ron::from_str(text).map_err(|e| e.to_string())?;
    let mut kinds = VehicleKind::ALL;
    kinds.sort_by_key(|k| *k as usize);
    kinds
        .iter()
        .map(|kind| {
            let spec = map.remove(kind).ok_or_else(|| format!("нет вида {kind:?}"))?;
            let n = spec.wheels.len();
            if !(n == 2 || n == 4 || n == MAX_WHEELS) {
                return Err(format!("{kind:?}: колёс {n}, а можно 2, 4 или {MAX_WHEELS}"));
            }
            Ok(spec)
        })
        .collect()
}

/// Колесо: центр в координатах кузова (когда машина стоит, подвеска
/// под весом) и радиус, м.
#[derive(Clone, Copy, Debug, Deserialize)]
pub struct WheelSpec {
    pub center: Vec3,
    pub radius: f32,
}

/// Всё про один вид машины (одна запись в `assets/vehicles.ron`).
#[derive(Debug, Deserialize)]
pub struct VehicleSpec {
    /// Имя файла модели: `vehicles/<id>.glb`.
    pub id: String,
    /// Как называется в игре.
    pub name: String,
    /// Коробка кузова: ширина, высота, длина, м. Центр коробки это начало
    /// координат машины. Вперёд у машины -Z, влево -X.
    pub body: Vec3,
    /// Колёса по осям спереди назад, на оси сначала левое: 0 переднее левое,
    /// 1 переднее правое, дальше задние. Передняя ось рулит, задние везут.
    pub wheels: Vec<WheelSpec>,
    /// Ширина колеса (только для картинки без модели), м.
    pub wheel_width: f32,
    /// Центр руля в координатах кузова. По нему ставится водитель. У мопеда
    /// и мотоциклов руль это ручки, по ним сесть нельзя: здесь сразу место
    /// ступней водителя (снято с седла модели).
    pub steering: Vec3,
    /// Ряды сидений: насколько ряд дальше назад от водителя, м. В каждом ряду
    /// два места, слева и справа. Первый ряд (0.0) водитель и пассажир.
    /// У двухколёсных в ряду одно место, ездоки друг за другом.
    pub rows: Vec<f32>,
    /// Масса, кг.
    pub mass: f32,
    /// Разгон с места, м/с² (сила мотора = масса × это).
    pub accel: f32,
    /// Наибольшая скорость вперёд, м/с.
    pub max_speed: f32,
    /// Бак, л (у машины в мире полный, пока сервер не решит иначе).
    pub fuel_tank: f32,
    /// Расход, л на км, пока жмёшь газ. Игровой, не настоящий: полного бака
    /// хватает на несколько десятков км.
    pub fuel_per_km: f32,
    /// Прочность: сколько урона выдерживает, пока не сломается (см. `wear`).
    pub durability: f32,
}

/// Насколько садится подвеска под весом машины, м.
const SAG: f32 = 0.134;
/// Как сильно амортизатор гасит качку (1 = без раскачки).
const DAMPING: f32 = 1.0;
/// Стабилизатор, доля от жёсткости пружины.
const ANTI_ROLL_SHARE: f32 = 0.41;
/// Тормоз и ручник: замедление, м/с².
const BRAKE_DECEL: f32 = 11.7;
const HANDBRAKE_DECEL: f32 = 7.5;
/// Сопротивление качению на колесо, Н на м/с, и воздуха, Н на (м/с)², на кг
/// массы (у первой машины 25 и 0.45 при 1200 кг).
const ROLLING_PER_KG: f32 = 25.0 / 300.0;
const AIR_DRAG_PER_KG: f32 = 0.45 / 1200.0;
/// Центр масс чуть выше центров колёс: машина устойчивая, не валится в
/// каждом повороте (у первой машины 0.53 м над землёй).
const CENTER_OF_MASS_ABOVE_WHEELS: f32 = 0.06;
/// Где ступни водителя от центра руля, м: ниже и дальше назад.
const DRIVER_FROM_STEERING: Vec3 = Vec3::new(0.0, -0.86, 0.45);
/// Крайнее положение места от середины машины (для широких автобусов места
/// у окон, для узких не дальше этого).
const MAX_SEAT_X: f32 = 1.0;

impl VehicleSpec {
    pub fn wheel_count(&self) -> usize {
        self.wheels.len()
    }

    /// Колесо поворачивается рулём.
    pub fn is_front(&self, wheel: usize) -> bool {
        wheel < self.front_wheels()
    }

    /// Мопед или мотоцикл: два колеса друг за другом.
    pub fn is_two_wheeler(&self) -> bool {
        self.wheel_count() == 2
    }

    /// Сколько колёс на передней оси (рулят).
    pub fn front_wheels(&self) -> usize {
        if self.is_two_wheeler() { 1 } else { 2 }
    }

    /// Точка крепления подвески колеса, в координатах кузова.
    pub fn wheel_anchor(&self, wheel: usize) -> Vec3 {
        self.wheels[wheel].center + Vec3::Y * (SUSPENSION_REST - SAG)
    }

    /// База: от передней оси до последней задней, м.
    pub fn wheelbase(&self) -> f32 {
        (self.wheels[self.wheel_count() - 1].center.z - self.wheels[0].center.z).abs()
    }

    pub fn wheel_radius(&self, wheel: usize) -> f32 {
        self.wheels[wheel].radius
    }

    /// Жёсткость пружины одного колеса, Н/м.
    pub fn spring(&self) -> f32 {
        self.mass * GRAVITY / (self.wheel_count() as f32 * SAG)
    }

    /// Амортизатор одного колеса, Н·с/м.
    pub fn damper(&self) -> f32 {
        DAMPING * (self.spring() * self.mass / self.wheel_count() as f32).sqrt()
    }

    pub fn anti_roll(&self) -> f32 {
        ANTI_ROLL_SHARE * self.spring()
    }

    /// Сила мотора на месте (на все ведущие колёса вместе), Н.
    pub fn engine_force(&self) -> f32 {
        self.mass * self.accel
    }

    /// Тормоз на все колёса вместе, Н.
    pub fn brake_force(&self) -> f32 {
        self.mass * BRAKE_DECEL
    }

    /// Ручник на все задние колёса вместе, Н.
    pub fn handbrake_force(&self) -> f32 {
        self.mass * HANDBRAKE_DECEL
    }

    pub fn rolling_resistance(&self) -> f32 {
        ROLLING_PER_KG * self.mass / self.wheel_count() as f32
    }

    pub fn air_drag(&self) -> f32 {
        AIR_DRAG_PER_KG * self.mass
    }

    /// Задний ход, м/с.
    pub fn max_reverse_speed(&self) -> f32 {
        (self.max_speed * 0.25).min(7.0)
    }

    /// Центр масс в координатах кузова: посередине между осями, чуть выше
    /// центров колёс.
    pub fn center_of_mass(&self) -> Vec3 {
        let n = self.wheel_count() as f32;
        let y = self.wheels.iter().map(|w| w.center.y).sum::<f32>() / n;
        let front = self.wheels[0].center.z;
        let back = self.wheels[self.wheel_count() - 1].center.z;
        Vec3::new(0.0, y + CENTER_OF_MASS_ABOVE_WHEELS, (front + back) / 2.0)
    }

    /// Момент инерции коробки в координатах кузова.
    pub fn inertia(&self) -> Vec3 {
        let s = self.body * self.body;
        Vec3::new(s.y + s.z, s.x + s.z, s.x + s.y) * (self.mass / 12.0)
    }

    /// Сколько мест: водитель и пассажиры.
    pub fn seats(&self) -> usize {
        if self.is_two_wheeler() {
            self.rows.len()
        } else {
            self.rows.len() * 2
        }
    }

    /// Где сидит человек на месте `seat` (0 = водитель), в координатах кузова:
    /// точка, на которой стоят его ступни. Водитель слева спереди, чётные
    /// места слева, нечётные справа.
    pub fn seat_offset(&self, seat: u8) -> Vec3 {
        if self.is_two_wheeler() {
            // Друг за другом по середине, водитель первый (см. `steering`).
            let row = self.rows.get(seat as usize).copied().unwrap_or(0.0);
            return Vec3::new(0.0, self.steering.y, self.steering.z + row);
        }
        let driver = self.steering + DRIVER_FROM_STEERING;
        let half = driver.x.abs().min(MAX_SEAT_X);
        let x = if seat % 2 == 0 { -half } else { half };
        let row = self.rows.get(seat as usize / 2).copied().unwrap_or(0.0);
        // Не ниже пола коробки кузова.
        let y = driver.y.max(-self.body.y / 2.0 + 0.08);
        Vec3::new(x, y, driver.z + row)
    }

    /// Насколько центр кузова выше земли, когда машина стоит на колёсах, м.
    pub fn ride_height(&self) -> f32 {
        self.wheels
            .iter()
            .map(|w| w.radius - w.center.y)
            .fold(0.0, f32::max)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Файл читается, все виды в нём, и все виды есть в меню.
    #[test]
    fn table_matches_kinds() {
        assert_eq!(SPECS.len(), VehicleKind::ALL.len());
        for (i, spec) in SPECS.iter().enumerate() {
            let kind = VehicleKind::ALL.iter().find(|k| **k as usize == i);
            assert!(kind.is_some(), "{} нет в VehicleKind::ALL", spec.id);
        }
        assert_eq!(VehicleKind::CarMedium.spec().mass, 1200.0);
        assert_eq!(VehicleKind::Moped.spec().wheels.len(), 2);
        assert_eq!(VehicleKind::BigRig.spec().wheels.len(), 6);
        assert_eq!(VehicleKind::CarMedium.spec().id, "car_medium");
        assert_eq!(VehicleKind::Ute.spec().id, "ute");
        assert_eq!(VehicleKind::PrisonBus.spec().id, "prison_bus");
    }
}
