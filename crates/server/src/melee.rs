//! Ближний бой на сервере: в момент удара (см. `shared::melee`) находим
//! зомби перед игроком и отнимаем здоровье. Решает только сервер, по своим
//! положениям зомби: клиент ничего не заявляет.

use bevy::prelude::*;
use shared::inventory::{Inventory, ItemCatalog};
use shared::melee::{pick_targets, struck_this_tick};
use shared::obstacle::Obstacles;
use shared::zombie::{Health, ZombieBody};
use shared::{Facing, MotionState, Player, SimPosition};

use crate::zombie_net::ZombieKills;

/// Высота, на которой проверяем, нет ли стены между игроком и зомби, м.
const CHEST: f32 = 1.2;

pub struct MeleePlugin;

impl Plugin for MeleePlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(
            FixedUpdate,
            strike
                .after(shared::simulate_characters)
                .after(shared::crowd::push_bodies),
        );
    }
}

/// Удар дошёл: урон зомби, до которых достаёт и которых не закрывает стена.
fn strike(
    time: Res<Time>,
    catalog: Res<ItemCatalog>,
    obstacles: Obstacles,
    players: Query<(&MotionState, &SimPosition, &Facing, &Inventory), With<Player>>,
    mut zombies: Query<(Entity, &ZombieBody, &SimPosition, &mut Health)>,
    mut kills: ResMut<ZombieKills>,
    mut commands: Commands,
) {
    let dt = time.delta_secs();
    for (state, feet, facing, inv) in &players {
        let Some(action) = struck_this_tick(state, dt) else {
            continue;
        };
        // Бьёт тем, что в руках, и только тем ударом, который у этого оружия.
        let Some(def) = inv
            .in_hands()
            .and_then(|s| catalog.get(s.item))
            .and_then(|d| d.melee.as_ref())
            .filter(|m| m.style.action() == action)
        else {
            continue;
        };
        let chest = feet.0 + Vec3::Y * CHEST;
        // Сначала грубо по расстоянию, потом стены (луч дороже).
        let near = (def.reach + 1.0).powi(2);
        let candidates: Vec<(Entity, Vec3)> = zombies
            .iter()
            .filter(|(_, _, at, hp)| hp.0 > 0.0 && at.0.xz().distance_squared(feet.0.xz()) <= near)
            .filter(|(_, _, at, _)| obstacles.first_hit(chest, at.0 + Vec3::Y * CHEST).is_none())
            .map(|(entity, _, at, _)| (entity, at.0))
            .collect();
        for entity in pick_targets(feet.0, facing.0, def, candidates) {
            let Ok((_, body, _, mut health)) = zombies.get_mut(entity) else {
                continue;
            };
            health.0 -= def.damage;
            if health.0 <= 0.0 {
                kills.0.push(body.id);
                commands.entity(entity).despawn();
            }
        }
    }
}
