//! Ближний бой на сервере: в момент удара (см. `shared::melee`) находим
//! зомби перед игроком и шлём им урон (`zombie_damage`). Решает только сервер, по своим
//! положениям зомби: клиент ничего не заявляет.

use bevy::prelude::*;
use shared::inventory::{Inventory, ItemCatalog};
use shared::melee::{pick_targets, struck_this_tick};
use shared::obstacle::Obstacles;
use shared::zombie::{Health, ZombieBody};
use shared::{Facing, MotionState, Player, SimPosition};

use crate::zombie_damage::DamageZombie;
use shared::tick::Tick;

/// Высота, на которой проверяем, нет ли стены между игроком и зомби, м.
const CHEST: f32 = 1.2;

pub struct MeleePlugin;

impl Plugin for MeleePlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(
            FixedUpdate,
            strike.in_set(Tick::Hits),
        );
    }
}

/// Удар дошёл: урон зомби, до которых достаёт и которых не закрывает стена.
fn strike(
    time: Res<Time>,
    catalog: Res<ItemCatalog>,
    obstacles: Obstacles,
    players: Query<(&MotionState, &SimPosition, &Facing, &Inventory), With<Player>>,
    zombies: Query<(Entity, &ZombieBody, &SimPosition, &Health)>,
    mut damage: MessageWriter<DamageZombie>,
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
            let Ok((_, body, _, _)) = zombies.get(entity) else {
                continue;
            };
            damage.write(DamageZombie {
                id: body.id,
                amount: def.damage,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::time::TimeUpdateStrategy;
    use shared::inventory::ItemStack;
    use shared::physics::WorldPhysicsPlugin;
    use shared::terrain::{Terrain, TerrainSettings, generate};
    use shared::zombie::ZombieId;
    use shared::{Action, ActiveAction};

    #[derive(Resource, Default)]
    struct Hits(Vec<ZombieId>);

    /// Ближний бой отдельно: физика (для стен), фазы тика и этот плагин.
    fn app() -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, shared::tick::plugin, WorldPhysicsPlugin, MeleePlugin))
            .add_message::<DamageZombie>()
            .insert_resource(Time::<Fixed>::from_hz(shared::TICK_HZ))
            .insert_resource(TimeUpdateStrategy::ManualDuration(shared::TICK_DURATION))
            .insert_resource(Terrain::new(generate(&TerrainSettings::new(31337, 512))))
            .init_resource::<ItemCatalog>()
            .init_resource::<Hits>()
            .add_systems(
                FixedUpdate,
                (
                    // Шага движения здесь нет: время удара идёт вручную.
                    (|time: Res<Time>, mut q: Query<&mut MotionState>| {
                        for mut s in &mut q {
                            if let Some(a) = s.action.as_mut() {
                                a.elapsed += time.delta_secs();
                            }
                        }
                    })
                    .in_set(Tick::Move),
                    (|mut r: MessageReader<DamageZombie>, mut h: ResMut<Hits>| h.0.extend(r.read().map(|d| d.id)))
                        .in_set(Tick::Damage),
                ),
            );
        app.finish();
        app.cleanup();
        app
    }

    #[test]
    fn bat_hits_zombie_in_front_not_behind() {
        let mut app = app();
        let catalog = app.world().resource::<ItemCatalog>();
        let bat = catalog.by_key("bat_01").expect("бита в items.ron");
        let mut inv = Inventory::default();
        inv.hotbar[0] = Some(ItemStack::new(bat, 1));
        let y = app.world().resource::<Terrain>().height(0.0, 0.0);
        let feet = Vec3::new(0.0, y, 0.0);
        let state = MotionState {
            action: Some(ActiveAction { action: Action::Swing, elapsed: 0.0, seq: 1 }),
            ..default()
        };
        app.world_mut().spawn((Player, SimPosition(feet), Facing(Vec2::Y), state, inv));
        let front = ZombieId(1);
        let back = ZombieId(2);
        let at = |dz: f32| feet + Vec3::new(0.0, 0.0, dz);
        app.world_mut().spawn((ZombieBody { id: front, variant: 0 }, SimPosition(at(1.0))));
        app.world_mut().spawn((ZombieBody { id: back, variant: 0 }, SimPosition(at(-1.0))));
        for _ in 0..30 {
            app.update();
        }
        assert_eq!(app.world().resource::<Hits>().0, vec![front]);
    }
}
