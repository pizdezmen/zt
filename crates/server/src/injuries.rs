//! Травмы игрока на сервере: удар зомби иногда ранит, кровотечение отнимает
//! здоровье, появился заново без травм. Что такое травма и как лечится,
//! описано в `shared::injuries`.
//!
//! Здоровье здесь не меняется: кровотечение шлёт [`DamagePlayer`], урон и
//! смерть считает `player_damage`.

use bevy::prelude::*;
use shared::injuries::{Dice, Injuries};
use shared::player_health::PlayerHealth;
use shared::tick::Tick;

use crate::player_damage::{DamageCause, DamagePlayer, PlayerRespawned};

pub(crate) fn plugin(app: &mut App) {
    app.add_message::<DamagePlayer>()
        .add_message::<PlayerRespawned>()
        .add_systems(
            FixedUpdate,
            (
                bleed.in_set(Tick::Hits),
                wound.in_set(Tick::Damage),
                heal_on_respawn.in_set(Tick::Effects),
            ),
        );
}

/// Кровотечение отнимает здоровье, пока его не остановят.
fn bleed(time: Res<Time>, players: Query<(Entity, &Injuries)>, mut damage: MessageWriter<DamagePlayer>) {
    let dt = time.delta_secs();
    for (player, injuries) in &players {
        let rate = injuries.bleed_rate();
        if rate > 0.0 {
            damage.write(DamagePlayer { player, amount: rate * dt, cause: DamageCause::Bleeding });
        }
    }
}

/// Удар зомби может ранить: кровотечение или перелом.
fn wound(
    mut damage: MessageReader<DamagePlayer>,
    mut dice: Local<Dice>,
    mut players: Query<(&mut Injuries, &PlayerHealth)>,
) {
    for hit in damage.read().filter(|h| h.cause == DamageCause::ZombieHit) {
        let Ok((mut injuries, health)) = players.get_mut(hit.player) else { continue };
        if health.is_dead() {
            continue;
        }
        let (bleed, fracture) = (dice.roll(), dice.roll());
        injuries.zombie_hit(bleed, fracture);
    }
}

/// Появился заново: без травм.
fn heal_on_respawn(mut respawned: MessageReader<PlayerRespawned>, mut players: Query<&mut Injuries>) {
    for r in respawned.read() {
        if let Ok(mut injuries) = players.get_mut(r.player) {
            *injuries = Injuries::default();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::player_damage;
    use shared::{Player, SimPosition};

    fn app() -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, shared::tick::plugin, player_damage::plugin, plugin));
        app
    }

    fn tick(app: &mut App) {
        app.world_mut().run_schedule(FixedUpdate);
    }

    #[test]
    fn many_zombie_hits_wound() {
        let mut app = app();
        let p = app
            .world_mut()
            .spawn((Player, SimPosition(Vec3::ZERO), PlayerHealth { current: 1e6, max: 1e6, deaths: 0 }, Injuries::default()))
            .id();
        for _ in 0..50 {
            app.world_mut().write_message(DamagePlayer { player: p, amount: 1.0, cause: DamageCause::ZombieHit });
            tick(&mut app);
        }
        assert!(app.world().get::<Injuries>(p).unwrap().bleeding);
    }

    #[test]
    fn respawn_heals_injuries() {
        let mut app = app();
        let p = app
            .world_mut()
            .spawn((
                Player,
                SimPosition(Vec3::ZERO),
                PlayerHealth::default(),
                Injuries { bleeding: true, fracture: true },
            ))
            .id();
        app.world_mut().write_message(DamagePlayer { player: p, amount: 500.0, cause: DamageCause::Hunger });
        tick(&mut app);
        assert_eq!(*app.world().get::<Injuries>(p).unwrap(), Injuries::default());
        assert_eq!(app.world().get::<PlayerHealth>(p).unwrap().deaths, 1);
    }
}
