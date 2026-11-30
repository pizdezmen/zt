//! Виды машин: все ездящие машины из набора Synty POLYGON Apocalypse.
//!
//! Размеры кузова, колёс и руля сняты с моделей: tools/convert_synty_vehicles.py
//! печатает их при сборке `assets/vehicles/<вид>.glb`. Поменял модель:
//! перенеси числа сюда, иначе колёса и люди окажутся не на своих местах.
//! Масса, разгон, скорость и места подобраны на глаз под каждую машину.
//! Пружины, амортизаторы, тормоза считаются из массы (см. методы
//! [`VehicleSpec`]): у всех машин подвеска садится одинаково и держит так же,
//! как у первой легковой.
//!
//! Новый вид: строчка в [`VehicleKind`] и [`VehicleKind::ALL`], его
//! [`VehicleSpec`] в `SPECS`, и та же строчка в KINDS скрипта. Меню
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

/// Колесо: центр в координатах кузова (когда машина стоит, подвеска
/// под весом) и радиус, м.
#[derive(Clone, Copy, Debug)]
pub struct WheelSpec {
    pub center: Vec3,
    pub radius: f32,
}

const fn w(x: f32, y: f32, z: f32, radius: f32) -> WheelSpec {
    WheelSpec {
        center: Vec3::new(x, y, z),
        radius,
    }
}

/// Всё про один вид машины.
#[derive(Debug)]
pub struct VehicleSpec {
    /// Имя файла модели: `vehicles/<id>.glb`.
    pub id: &'static str,
    /// Как называется в игре.
    pub name: &'static str,
    /// Коробка кузова: ширина, высота, длина, м. Центр коробки это начало
    /// координат машины. Вперёд у машины -Z, влево -X.
    pub body: Vec3,
    /// Колёса по осям спереди назад, на оси сначала левое: 0 переднее левое,
    /// 1 переднее правое, дальше задние. Передняя ось рулит, задние везут.
    pub wheels: &'static [WheelSpec],
    /// Ширина колеса (только для картинки без модели), м.
    pub wheel_width: f32,
    /// Центр руля в координатах кузова. По нему ставится водитель. У мопеда
    /// и мотоциклов руль это ручки, по ним сесть нельзя: здесь сразу место
    /// ступней водителя (снято с седла модели).
    pub steering: Vec3,
    /// Ряды сидений: насколько ряд дальше назад от водителя, м. В каждом ряду
    /// два места, слева и справа. Первый ряд (0.0) водитель и пассажир.
    /// У двухколёсных в ряду одно место, ездоки друг за другом.
    pub rows: &'static [f32],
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

const _: () = {
    let mut i = 0;
    while i < SPECS.len() {
        let n = SPECS[i].wheels.len();
        assert!(n == 2 || n == 4 || n == MAX_WHEELS);
        i += 1;
    }
};

/// По порядку [`VehicleKind`].
static SPECS: [VehicleSpec; 16] = [
    VehicleSpec {
        id: "car_medium",
        name: "Легковая",
        body: Vec3::new(2.005, 1.639, 4.968),
        wheels: &[
            w(-0.872, -0.711, -1.458, 0.465),
            w(0.872, -0.711, -1.458, 0.465),
            w(-0.872, -0.711, 1.484, 0.465),
            w(0.872, -0.711, 1.484, 0.465),
        ],
        wheel_width: 0.308,
        steering: Vec3::new(-0.431, 0.111, -0.540),
        rows: &[0.0, 1.05],
        mass: 1200.0,
        accel: 5.4,
        max_speed: 30.0,
        fuel_tank: 40.0,
        fuel_per_km: 1.0,
        durability: 300.0,
    },
    VehicleSpec {
        id: "ambulance",
        name: "Скорая",
        body: Vec3::new(2.602, 2.511, 6.451),
        wheels: &[
            w(-0.940, -1.115, -2.479, 0.408),
            w(0.940, -1.115, -2.479, 0.408),
            w(-0.916, -1.115, 1.522, 0.408),
            w(0.916, -1.115, 1.522, 0.408),
        ],
        wheel_width: 0.65,
        steering: Vec3::new(-0.431, -0.165, -1.734),
        rows: &[0.0, 2.2],
        mass: 3500.0,
        accel: 4.0,
        max_speed: 30.0,
        fuel_tank: 70.0,
        fuel_per_km: 1.6,
        durability: 500.0,
    },
    VehicleSpec {
        id: "army_truck",
        name: "Армейский грузовик",
        body: Vec3::new(2.446, 2.657, 7.926),
        wheels: &[
            w(-0.995, -1.090, -3.013, 0.615),
            w(0.995, -1.090, -3.013, 0.615),
            w(-0.991, -1.090, 1.446, 0.600),
            w(0.991, -1.090, 1.446, 0.600),
            w(-0.991, -1.090, 2.972, 0.600),
            w(0.991, -1.090, 2.972, 0.600),
        ],
        wheel_width: 0.562,
        steering: Vec3::new(-0.431, 0.135, -2.114),
        rows: &[0.0],
        mass: 7000.0,
        accel: 3.0,
        max_speed: 22.0,
        fuel_tank: 120.0,
        fuel_per_km: 2.5,
        durability: 900.0,
    },
    VehicleSpec {
        id: "big_rig",
        name: "Тягач",
        body: Vec3::new(2.817, 4.166, 9.394),
        wheels: &[
            w(-1.115, -1.635, -3.857, 0.556),
            w(1.115, -1.635, -3.857, 0.556),
            w(-0.900, -1.647, 2.471, 0.556),
            w(0.900, -1.647, 2.471, 0.556),
            w(-0.900, -1.647, 3.955, 0.556),
            w(0.900, -1.647, 3.955, 0.556),
        ],
        wheel_width: 0.741,
        steering: Vec3::new(-0.449, 0.083, -2.291),
        rows: &[0.0],
        mass: 8000.0,
        accel: 3.0,
        max_speed: 25.0,
        fuel_tank: 150.0,
        fuel_per_km: 3.0,
        durability: 1000.0,
    },
    VehicleSpec {
        id: "buggy",
        name: "Багги",
        body: Vec3::new(2.162, 1.726, 4.206),
        wheels: &[
            w(-0.879, -0.700, -1.405, 0.516),
            w(0.878, -0.700, -1.405, 0.516),
            w(-0.879, -0.700, 1.198, 0.516),
            w(0.878, -0.700, 1.198, 0.516),
        ],
        wheel_width: 0.410,
        steering: Vec3::new(-0.323, 0.269, -0.580),
        rows: &[0.0],
        mass: 800.0,
        accel: 6.5,
        max_speed: 30.0,
        fuel_tank: 25.0,
        fuel_per_km: 0.8,
        durability: 200.0,
    },
    VehicleSpec {
        id: "camper",
        name: "Автодом",
        body: Vec3::new(2.385, 2.825, 7.065),
        wheels: &[
            w(-0.918, -1.259, -2.777, 0.398),
            w(0.918, -1.259, -2.777, 0.398),
            w(-0.918, -1.259, 1.149, 0.398),
            w(0.918, -1.259, 1.149, 0.398),
        ],
        wheel_width: 0.298,
        steering: Vec3::new(-0.431, -0.373, -2.401),
        rows: &[0.0, 1.3],
        mass: 3500.0,
        accel: 3.5,
        max_speed: 24.0,
        fuel_tank: 80.0,
        fuel_per_km: 2.0,
        durability: 600.0,
    },
    VehicleSpec {
        id: "golf_cart",
        name: "Гольф-кар",
        body: Vec3::new(1.306, 1.837, 2.944),
        wheels: &[
            w(-0.521, -0.836, -1.151, 0.313),
            w(0.521, -0.836, -1.151, 0.313),
            w(-0.521, -0.836, 0.940, 0.313),
            w(0.521, -0.836, 0.940, 0.313),
        ],
        wheel_width: 0.234,
        steering: Vec3::new(-0.363, 0.090, -0.209),
        rows: &[0.0],
        mass: 400.0,
        accel: 2.5,
        max_speed: 7.0,
        fuel_tank: 10.0,
        fuel_per_km: 0.3,
        durability: 120.0,
    },
    VehicleSpec {
        id: "hot_rod",
        name: "Хот-род",
        body: Vec3::new(2.367, 1.690, 4.533),
        wheels: &[
            w(-0.956, -0.580, -1.964, 0.485),
            w(0.956, -0.580, -1.964, 0.485),
            w(-1.231, -0.513, 1.418, 0.582),
            w(1.231, -0.513, 1.418, 0.582),
        ],
        wheel_width: 0.469,
        steering: Vec3::new(-0.323, 0.215, -0.406),
        rows: &[0.0],
        mass: 1100.0,
        accel: 7.0,
        max_speed: 36.0,
        fuel_tank: 40.0,
        fuel_per_km: 1.4,
        durability: 280.0,
    },
    VehicleSpec {
        id: "ice_cream",
        name: "Фургон мороженого",
        body: Vec3::new(2.230, 2.488, 4.734),
        wheels: &[
            w(-0.906, -1.086, -1.437, 0.408),
            w(0.906, -1.086, -1.437, 0.408),
            w(-0.906, -1.086, 1.277, 0.408),
            w(0.906, -1.086, 1.277, 0.408),
        ],
        wheel_width: 0.306,
        steering: Vec3::new(-0.534, -0.034, -1.095),
        rows: &[0.0],
        mass: 2500.0,
        accel: 3.5,
        max_speed: 22.0,
        fuel_tank: 60.0,
        fuel_per_km: 1.5,
        durability: 450.0,
    },
    VehicleSpec {
        id: "muscle",
        name: "Маслкар",
        body: Vec3::new(2.102, 1.734, 5.645),
        wheels: &[
            w(-1.037, -1.116, -1.793, 0.551),
            w(1.037, -1.116, -1.793, 0.551),
            w(-1.037, -1.116, 1.514, 0.551),
            w(1.037, -1.116, 1.514, 0.551),
        ],
        wheel_width: 0.449,
        steering: Vec3::new(-0.462, -0.072, -0.404),
        rows: &[0.0, 1.0],
        mass: 1500.0,
        accel: 7.0,
        max_speed: 36.0,
        fuel_tank: 60.0,
        fuel_per_km: 1.6,
        durability: 350.0,
    },
    VehicleSpec {
        id: "news_van",
        name: "Фургон новостей",
        body: Vec3::new(2.228, 2.137, 5.294),
        wheels: &[
            w(-0.918, -0.915, -1.892, 0.398),
            w(0.918, -0.915, -1.892, 0.398),
            w(-0.918, -0.915, 1.420, 0.398),
            w(0.918, -0.915, 1.420, 0.398),
        ],
        wheel_width: 0.298,
        steering: Vec3::new(-0.431, -0.060, -1.154),
        rows: &[0.0, 1.3],
        mass: 2500.0,
        accel: 4.0,
        max_speed: 27.0,
        fuel_tank: 60.0,
        fuel_per_km: 1.4,
        durability: 450.0,
    },
    VehicleSpec {
        id: "prison_bus",
        name: "Тюремный автобус",
        body: Vec3::new(2.883, 2.994, 8.089),
        wheels: &[
            w(-1.185, -1.197, -3.125, 0.539),
            w(1.200, -1.197, -3.125, 0.539),
            w(-1.000, -1.199, 1.898, 0.539),
            w(1.015, -1.199, 1.898, 0.539),
        ],
        wheel_width: 0.636,
        steering: Vec3::new(-0.948, 0.291, -2.019),
        rows: &[0.0, 1.5, 2.5, 3.5, 4.5],
        mass: 11000.0,
        accel: 2.5,
        max_speed: 22.0,
        fuel_tank: 150.0,
        fuel_per_km: 3.0,
        durability: 1000.0,
    },
    VehicleSpec {
        id: "ute",
        name: "Пикап",
        body: Vec3::new(2.160, 2.011, 5.294),
        wheels: &[
            w(-0.939, -0.825, -1.769, 0.591),
            w(0.939, -0.825, -1.769, 0.591),
            w(-0.939, -0.825, 1.321, 0.591),
            w(0.939, -0.825, 1.321, 0.591),
        ],
        wheel_width: 0.470,
        steering: Vec3::new(-0.442, 0.274, -0.719),
        rows: &[0.0],
        mass: 1800.0,
        accel: 5.0,
        max_speed: 32.0,
        fuel_tank: 60.0,
        fuel_per_km: 1.3,
        durability: 400.0,
    },
    VehicleSpec {
        id: "moped",
        name: "Мопед",
        body: Vec3::new(0.461, 0.891, 1.600),
        wheels: &[w(0.0, -0.345, -0.863, 0.261), w(0.0, -0.345, 0.630, 0.261)],
        wheel_width: 0.190,
        // Ступни водителя: седло на 0.29 над центром кузова.
        steering: Vec3::new(0.0, -0.16, -0.15),
        rows: &[0.0, 0.5],
        mass: 90.0,
        accel: 3.0,
        max_speed: 13.0,
        fuel_tank: 6.0,
        fuel_per_km: 0.25,
        durability: 100.0,
    },
    VehicleSpec {
        id: "motorbike",
        name: "Мотоцикл",
        body: Vec3::new(0.631, 0.939, 1.855),
        wheels: &[w(0.0, -0.300, -1.363, 0.375), w(0.0, -0.273, 0.598, 0.400)],
        wheel_width: 0.203,
        steering: Vec3::new(0.0, -0.20, -0.05),
        rows: &[0.0, 0.5],
        mass: 200.0,
        accel: 6.0,
        max_speed: 38.0,
        fuel_tank: 15.0,
        fuel_per_km: 0.5,
        durability: 150.0,
    },
    VehicleSpec {
        id: "motorbike_apoco",
        name: "Мотоцикл (апокалипсис)",
        body: Vec3::new(0.631, 0.939, 2.057),
        wheels: &[w(0.0, -0.300, -1.464, 0.375), w(0.0, -0.273, 0.497, 0.399)],
        wheel_width: 0.201,
        steering: Vec3::new(0.0, -0.22, -0.05),
        rows: &[0.0, 0.5],
        mass: 230.0,
        accel: 5.5,
        max_speed: 34.0,
        fuel_tank: 18.0,
        fuel_per_km: 0.6,
        durability: 180.0,
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    /// Таблица по порядку вида, и все виды есть в меню.
    #[test]
    fn table_matches_kinds() {
        for (i, spec) in SPECS.iter().enumerate() {
            let kind = VehicleKind::ALL.iter().find(|k| **k as usize == i);
            assert!(kind.is_some(), "{} нет в VehicleKind::ALL", spec.id);
        }
        assert_eq!(VehicleKind::CarMedium.spec().id, "car_medium");
        assert_eq!(VehicleKind::Ute.spec().id, "ute");
        assert_eq!(VehicleKind::PrisonBus.spec().id, "prison_bus");
    }
}
