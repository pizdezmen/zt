//! Поставить зомби: номера и место (меню разработчика, нагрузочная проверка).

use bevy::prelude::*;
use shared::terrain::Terrain;
use shared::zombie::{self, ZombieBody};
use shared::{Facing, SimPosition};

use crate::zombie_brain;

pub fn plugin(app: &mut App) {
    app.init_resource::<NextZombieId>();
}

/// Номер следующего зомби (общий для всех, кто ставит зомби).
#[derive(Resource, Default)]
pub struct NextZombieId(pub u32);

/// Поставить `count` зомби в круг радиуса `radius` вокруг `center`, не
/// вплотную к центру. `variant`: модель, `None` = случайные.
#[allow(clippy::too_many_arguments)]
pub fn place_zombies(
    commands: &mut Commands,
    rng: &mut zombie::Rng,
    next_id: &mut NextZombieId,
    terrain: Option<&Terrain>,
    center: Vec2,
    radius: f32,
    count: usize,
    variant: Option<u8>,
) {
    for _ in 0..count {
        let mut p = zombie::random_in_circle(rng, center, radius);
        // Не вплотную к игроку.
        if p.distance(center) < 3.0 {
            p = center + (p - center).normalize_or(Vec2::X) * 3.0;
        }
        if let Some(t) = terrain {
            p = t.clamp_to_map(p);
        }
        let y = terrain.map_or(0.0, |t| t.height(p.x, p.y));
        let position = Vec3::new(p.x, y, p.y);
        let yaw = rng.unit() * core::f32::consts::TAU;
        next_id.0 = next_id.0.wrapping_add(1);
        commands.spawn((
            Name::new("Zombie"),
            ZombieBody {
                id: next_id.0,
                variant: variant.unwrap_or((rng.next_u64() % 256) as u8),
            },
            SimPosition(position),
            Facing(zombie::facing_of(yaw)),
            zombie_brain::ZombieMind::default(),
        ));
    }
}
