//! Зомби для нагрузочной проверки: сколько их выдержат сервер, сеть и экран.
//!
//! Игрок нажимает клавишу (см. клиент, `zombie.rs`), клиент шлёт серверу
//! [`SpawnZombies`] с нужным числом. Сервер ставит зомби вокруг этого игрока
//! (или убирает лишних), каждый зомби это сущность с [`Zombie`], её lightyear
//! передаёт всем клиентам. Пока зомби стоят на месте: поведения ещё нет.

use bevy::prelude::*;
use lightyear::prelude::*;
use serde::{Deserialize, Serialize};

/// Сколько зомби можно поставить клавишами.
pub const SPAWN_COUNTS: [u32; 4] = [1_000, 5_000, 10_000, 50_000];

/// Плотность толпы: зомби на квадратный метр. Чем больше зомби, тем шире круг.
pub const ZOMBIES_PER_SQUARE_METER: f32 = 0.5;

/// Зомби: где стоит, куда смотрит и какая у него модель (номер в `zombies.glb`).
#[derive(Component, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Zombie {
    pub position: Vec3,
    pub yaw: f32,
    pub variant: u8,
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
    app.component::<Zombie>().replicate();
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
