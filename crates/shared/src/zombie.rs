//! Зомби для нагрузочной проверки: сколько их выдержат сервер, сеть и экран.
//!
//! Игрок нажимает клавишу (см. клиент, `zombie.rs`), клиент шлёт серверу
//! [`SpawnZombies`] с нужным числом. Сервер ставит зомби вокруг этого игрока
//! (или убирает лишних).
//!
//! Зомби на сервере это персонаж ([`Character`]) с телом, как игрок: его
//! двигает тот же [`crate::simulate_characters`], он стоит на земле, падает с
//! высоты, стоит на склоне. Кнопки за него жмёт сервер ([`BotInput`]), пока
//! никуда: поведения ещё нет, так что зомби стоит и спит ([`Rest`]).
//!
//! У зомби на сервере есть здоровье ([`Health`]). Пули отнимают его (см.
//! `shared::weapon`), на нуле зомби умирает: сервер убирает его насовсем и
//! сообщает клиентам, что он убит (они оставляют труп).
//!
//! Клиентам зомби идут своим сжатым каналом (см. [`crate::zombie_net`]), у
//! клиента каждый зомби это сущность с [`Zombie`]: где стоит, куда смотрит,
//! какая модель и что делает.

use bevy::prelude::*;
use lightyear::prelude::*;
use serde::{Deserialize, Serialize};

use crate::movement::{BotInput, Character, Gait, Rest};

/// Сколько зомби можно поставить клавишами.
pub const SPAWN_COUNTS: [u32; 4] = [1_000, 5_000, 10_000, 50_000];

/// Плотность толпы: зомби на квадратный метр. Чем больше зомби, тем шире круг.
pub const ZOMBIES_PER_SQUARE_METER: f32 = 0.5;

/// Зомби у клиента: где стоит, куда смотрит, какая у него модель (номер в
/// `zombies.glb`) и что делает (по этому клиент выбирает анимацию).
#[derive(Component, Clone, Copy, Debug, PartialEq)]
pub struct Zombie {
    pub position: Vec3,
    pub yaw: f32,
    pub variant: u8,
    /// Идёт или бежит. `None` = стоит.
    pub gait: Option<Gait>,
    /// Ноги не на земле (падает).
    pub airborne: bool,
    /// Скорость по горизонтали, м/с.
    pub speed: f32,
}

impl Zombie {
    /// Новый зомби, который стоит.
    pub fn standing(position: Vec3, yaw: f32, variant: u8) -> Self {
        Self {
            position,
            yaw,
            variant,
            gait: None,
            airborne: false,
            speed: 0.0,
        }
    }
}

/// Здоровье зомби целиком.
pub const ZOMBIE_HEALTH: f32 = 100.0;

/// Здоровье (только на сервере). На нуле зомби умирает.
#[derive(Component, Debug, Clone, Copy, PartialEq)]
pub struct Health(pub f32);

impl Default for Health {
    fn default() -> Self {
        Self(ZOMBIE_HEALTH)
    }
}

/// Номер зомби у клиента (тот же, что [`ZombieBody::id`] на сервере).
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct ZombieId(pub u32);

/// Зомби на сервере: персонаж, которого двигает сервер.
#[derive(Component, Debug, Clone, Copy, PartialEq)]
#[require(Character, BotInput, Rest, Health)]
pub struct ZombieBody {
    /// Номер зомби: по нему клиент узнаёт, какой это зомби.
    pub id: u32,
    /// Модель (номер в `zombies.glb`).
    pub variant: u8,
}

/// Куда смотрит зомби (угол поворота модели) по взгляду персонажа.
pub fn yaw_of(facing: Vec2) -> f32 {
    facing.x.atan2(facing.y)
}

/// Взгляд персонажа по углу поворота модели.
pub fn facing_of(yaw: f32) -> Vec2 {
    Vec2::new(yaw.sin(), yaw.cos())
}

/// Просьба клиента: пусть зомби на карте станет ровно `count`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SpawnZombies {
    pub count: u32,
}

pub struct ZombieChannel;

pub fn register(app: &mut App) {
    app.add_channel::<ZombieChannel>(ChannelSettings {
        mode: ChannelMode::OrderedReliable(ReliableSettings::default()),
        ..default()
    })
    .add_direction(NetworkDirection::ClientToServer);
    app.register_message::<SpawnZombies>()
        .add_direction(NetworkDirection::ClientToServer);
    crate::zombie_net::register(app);
}

/// Радиус круга, в котором стоят `count` зомби.
pub fn crowd_radius(count: u32) -> f32 {
    (count as f32 / (core::f32::consts::PI * ZOMBIES_PER_SQUARE_METER)).sqrt()
}

/// Простой генератор случайных чисел (splitmix64), чтобы не тянуть зависимость.
pub struct Rng(pub u64);

impl Rng {
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Число от 0 до 1.
    pub fn unit(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 24) as f32
    }
}

/// Случайная точка (X, Z) в круге радиуса `radius` вокруг `center`.
pub fn random_in_circle(rng: &mut Rng, center: Vec2, radius: f32) -> Vec2 {
    let r = radius * rng.unit().sqrt();
    let angle = rng.unit() * core::f32::consts::TAU;
    center + Vec2::from_angle(angle) * r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yaw_and_facing_agree() {
        for yaw in [0.0f32, 0.5, 1.7, -2.9, 3.1] {
            let back = yaw_of(facing_of(yaw));
            assert!((back - yaw).abs() < 1e-5, "{yaw} -> {back}");
        }
    }

    #[test]
    fn points_stay_in_circle() {
        let mut rng = Rng(1);
        for _ in 0..10_000 {
            let p = random_in_circle(&mut rng, Vec2::new(5.0, -3.0), 20.0);
            assert!(p.distance(Vec2::new(5.0, -3.0)) <= 20.0 + 1e-3);
        }
    }

    #[test]
    fn radius_grows_with_count() {
        assert!(crowd_radius(50_000) > crowd_radius(1_000));
        // 10 000 зомби при 0.5 на м² занимают круг около 80 м.
        assert!((crowd_radius(10_000) - 79.8).abs() < 0.5);
    }
}
