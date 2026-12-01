//! Урон зомби и их смерть: одно место для пули, удара и машины.
//!
//! Кто задел зомби (`weapon`, `melee`, `vehicle_wear`), шлёт [`DamageZombie`]
//! в фазе `Hits` (или раньше). Здесь, в фазе `Damage`, урон снимается со
//! здоровья тела ([`ZombieBody`]). Умер: тело убирается и уходит
//! [`ZombieKilled`]. Его слушают зомби мира (больше не появится) и рассылка
//! (сказать игрокам). Урон зомби мира, у которого сейчас нет тела (он
//! записью), снимают сами зомби мира (`population`) и тоже шлют
//! [`ZombieKilled`].

use bevy::platform::collections::{HashMap, HashSet};
use bevy::prelude::*;
use shared::tick::Tick;
use shared::zombie::{Health, ZombieBody, ZombieId};

/// Урон зомби с номером `id` ([`ZombieBody::id`]).
#[derive(Message, Clone, Copy, Debug, PartialEq)]
pub struct DamageZombie {
    pub id: ZombieId,
    pub amount: f32,
}

/// Зомби с номером `id` убит (тело уже убирается).
#[derive(Message, Clone, Copy, Debug, PartialEq, Eq)]
pub struct ZombieKilled {
    pub id: ZombieId,
}

/// Тело зомби по номеру.
#[derive(Resource, Default)]
pub struct ZombieIndex(pub HashMap<ZombieId, Entity>);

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
    mut commands: Commands,
) {
    let mut dead = HashSet::new();
    for hit in damage.read() {
        if dead.contains(&hit.id) {
            continue;
        }
        // Тела нет: это не здесь (зомби мира записью или уже убран).
        let Some(&entity) = index.0.get(&hit.id) else { continue };
        let died = match bodies.get_mut(entity) {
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
    struct Killed(Vec<ZombieId>);

    fn tick(app: &mut App) {
        app.world_mut().run_schedule(FixedUpdate);
    }

    #[test]
    fn damage_kills_once() {
        let mut app = app();
        let zombie = app.world_mut().spawn((ZombieBody { id: ZombieId(7), variant: 0 }, shared::SimPosition(Vec3::ZERO))).id();
        app.world_mut().write_message(DamageZombie { id: ZombieId(7), amount: 40.0 });
        tick(&mut app);
        assert_eq!(app.world().get::<Health>(zombie).unwrap().0, 60.0);
        assert!(app.world().resource::<Killed>().0.is_empty());

        // Три смертельных удара за один тик: умирает один раз.
        for _ in 0..3 {
            app.world_mut().write_message(DamageZombie { id: ZombieId(7), amount: 100.0 });
        }
        tick(&mut app);
        assert_eq!(app.world().resource::<Killed>().0, vec![ZombieId(7)]);
        assert!(app.world().get_entity(zombie).is_err(), "тело убрано");
        assert!(app.world().resource::<ZombieIndex>().0.is_empty());
    }

    #[test]
    fn unknown_zombie_is_ignored() {
        let mut app = app();
        app.world_mut().write_message(DamageZombie { id: ZombieId(99), amount: 1000.0 });
        tick(&mut app);
        assert!(app.world().resource::<Killed>().0.is_empty());
    }
}
