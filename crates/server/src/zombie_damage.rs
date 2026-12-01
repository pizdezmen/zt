//! Урон зомби и их смерть: одно место для пули, удара и машины.
//!
//! Кто задел зомби (`weapon`, `melee`, `vehicles::wear`), шлёт [`DamageZombie`]
//! в фазе `Hits` (или раньше). Здесь, в фазе `Damage`, урон снимается со
//! здоровья тела ([`ZombieBody`]). Умер: тело убирается и уходит
//! [`ZombieKilled`]. Его слушают зомби мира (больше не появится) и рассылка
//! (сказать игрокам). У зомби мира, который сейчас записью, тела нет: его
//! здоровье лежит в [`BodilessHealth`] (кладут и забирают зомби мира,
//! `population`), но урон и смерть считаются тоже только здесь.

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

/// Здоровье зомби, у которых сейчас нет тела (зомби мира записью): номер →
/// здоровье. Есть запись здесь = зомби жив. Кладут и забирают зомби мира,
/// снимает урон только [`apply_damage`].
#[derive(Resource, Default)]
pub struct BodilessHealth(pub HashMap<ZombieId, f32>);

pub fn plugin(app: &mut App) {
    app.init_resource::<ZombieIndex>()
        .init_resource::<BodilessHealth>()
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
    mut bodiless: ResMut<BodilessHealth>,
    mut bodies: Query<&mut Health, With<ZombieBody>>,
    mut commands: Commands,
) {
    let mut dead = HashSet::new();
    for hit in damage.read() {
        if dead.contains(&hit.id) {
            continue;
        }
        let died = match index.0.get(&hit.id) {
            // Тело есть: урон телу, умер = тело убрать.
            Some(&entity) => match bodies.get_mut(entity) {
                Ok(mut health) if health.0 > 0.0 => {
                    health.0 -= hit.amount;
                    let died = health.0 <= 0.0;
                    if died {
                        commands.entity(entity).despawn();
                    }
                    died
                }
                _ => false,
            },
            // Тела нет: зомби записью (или его уже нет совсем).
            None => match bodiless.0.get_mut(&hit.id) {
                Some(health) => {
                    *health -= hit.amount;
                    let died = *health <= 0.0;
                    if died {
                        bodiless.0.remove(&hit.id);
                    }
                    died
                }
                None => false,
            },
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

    #[test]
    fn bodiless_zombie_dies_here_too() {
        let mut app = app();
        app.world_mut().resource_mut::<BodilessHealth>().0.insert(ZombieId(9), 50.0);
        app.world_mut().write_message(DamageZombie { id: ZombieId(9), amount: 30.0 });
        tick(&mut app);
        assert_eq!(app.world().resource::<BodilessHealth>().0[&ZombieId(9)], 20.0);
        app.world_mut().write_message(DamageZombie { id: ZombieId(9), amount: 30.0 });
        tick(&mut app);
        assert!(!app.world().resource::<BodilessHealth>().0.contains_key(&ZombieId(9)));
        assert_eq!(app.world().resource::<Killed>().0, vec![ZombieId(9)]);
    }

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
