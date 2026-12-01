//! Урон зомби и их смерть: одно место для пули, удара и машины.
//!
//! Кто задел зомби (`weapon`, `melee`, `vehicle_wear`), шлёт [`DamageZombie`]
//! в фазе `Hits` (или раньше). Здесь, в фазе `Damage`, урон снимается со
//! здоровья: у тела ([`ZombieBody`]) или у зомби мира, который сейчас
//! записью (`population`). Умер: тело убирается и уходит [`ZombieKilled`].
//! Его слушают зомби мира (больше не появится) и рассылка (сказать игрокам).

use bevy::platform::collections::{HashMap, HashSet};
use bevy::prelude::*;
use shared::tick::Tick;
use shared::zombie::{Health, ZombieBody};

use crate::population::Population;

/// Урон зомби с номером `id` ([`ZombieBody::id`]).
#[derive(Message, Clone, Copy, Debug, PartialEq)]
pub struct DamageZombie {
    pub id: u32,
    pub amount: f32,
}

/// Зомби с номером `id` убит (тело уже убирается).
#[derive(Message, Clone, Copy, Debug, PartialEq, Eq)]
pub struct ZombieKilled {
    pub id: u32,
}

/// Тело зомби по номеру.
#[derive(Resource, Default)]
pub struct ZombieIndex(pub HashMap<u32, Entity>);

pub fn plugin(app: &mut App) {
    app.init_resource::<ZombieIndex>()
        .add_message::<DamageZombie>()
        .add_message::<ZombieKilled>()
        .add_observer(index_zombie)
        .add_observer(unindex_zombie)
        .add_systems(FixedUpdate, apply_damage.in_set(Tick::Damage));
}

fn index_zombie(trigger: On<Add<ZombieBody>>, bodies: Query<&ZombieBody>, mut index: ResMut<ZombieIndex>) {
    if let Ok(body) = bodies.get(trigger.entity) {
        index.0.insert(body.id, trigger.entity);
    }
}

fn unindex_zombie(trigger: On<Remove<ZombieBody>>, bodies: Query<&ZombieBody>, mut index: ResMut<ZombieIndex>) {
    if let Ok(body) = bodies.get(trigger.entity) {
        index.0.remove(&body.id);
    }
}

/// Снять урон; умерших убрать и сообщить о них. Зомби, умерший на этом
/// тике, второй раз не умирает, сколько бы урона ещё ни пришло.
fn apply_damage(
    mut damage: MessageReader<DamageZombie>,
    mut killed: MessageWriter<ZombieKilled>,
    index: Res<ZombieIndex>,
    mut bodies: Query<&mut Health, With<ZombieBody>>,
    mut population: Option<ResMut<Population>>,
    mut commands: Commands,
) {
    let mut dead = HashSet::new();
    for hit in damage.read() {
        if dead.contains(&hit.id) {
            continue;
        }
        let died = match index.0.get(&hit.id) {
            Some(&entity) => match bodies.get_mut(entity) {
                Ok(mut health) if health.0 > 0.0 => {
                    health.0 -= hit.amount;
                    if health.0 <= 0.0 {
                        commands.entity(entity).despawn();
                        true
                    } else {
                        false
                    }
                }
                _ => false,
            },
            // Тела нет: зомби мира, который сейчас записью.
            None => population.as_mut().is_some_and(|p| p.wound(hit.id, hit.amount)),
        };
        if died {
            dead.insert(hit.id);
            killed.write(ZombieKilled { id: hit.id });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> App {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .add_plugins(shared::tick::plugin)
            .add_plugins(plugin)
            .init_resource::<Killed>()
            .add_systems(
                FixedUpdate,
                (|mut r: MessageReader<ZombieKilled>, mut k: ResMut<Killed>| k.0.extend(r.read().map(|z| z.id)))
                    .in_set(Tick::Effects),
            );
        app
    }

    #[derive(Resource, Default)]
    struct Killed(Vec<u32>);

    fn tick(app: &mut App) {
        app.world_mut().run_schedule(FixedUpdate);
    }

    #[test]
    fn damage_kills_once() {
        let mut app = app();
        let zombie = app.world_mut().spawn((ZombieBody { id: 7, variant: 0 }, shared::SimPosition(Vec3::ZERO))).id();
        app.world_mut().write_message(DamageZombie { id: 7, amount: 40.0 });
        tick(&mut app);
        assert_eq!(app.world().get::<Health>(zombie).unwrap().0, 60.0);
        assert!(app.world().resource::<Killed>().0.is_empty());

        // Три смертельных удара за один тик: умирает один раз.
        for _ in 0..3 {
            app.world_mut().write_message(DamageZombie { id: 7, amount: 100.0 });
        }
        tick(&mut app);
        assert_eq!(app.world().resource::<Killed>().0, vec![7]);
        assert!(app.world().get_entity(zombie).is_err(), "тело убрано");
        assert!(app.world().resource::<ZombieIndex>().0.is_empty());
    }

    #[test]
    fn unknown_zombie_is_ignored() {
        let mut app = app();
        app.world_mut().write_message(DamageZombie { id: 99, amount: 1000.0 });
        tick(&mut app);
        assert!(app.world().resource::<Killed>().0.is_empty());
    }
}
