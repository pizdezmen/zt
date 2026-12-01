//! Урон игроку, смерть и появление заново (только на сервере).
//!
//! Кто ранит игрока (удар зомби, кровотечение, голод), шлёт [`DamagePlayer`]
//! в фазе `Hits` или раньше. Здесь, в фазе `Damage`, урон снимается со
//! здоровья, и только здесь решается, что игрок умер.
//!
//! Погибший сразу появляется заново у места появления мира с полным
//! здоровьем. Об этом уходит [`PlayerRespawned`]: другие механики (голод,
//! травмы) по нему сами возвращают своё к началу. Сидящий в машине ждёт,
//! пока выйдет (зомби в машине не бьют, так что пока так не бывает).

use bevy::prelude::*;
use shared::player_health::{self, PlayerHealth};
use shared::seat::Seated;
use shared::terrain::{Plan, Terrain};
use shared::tick::Tick;
use shared::{MotionState, Player, PreviousSim, SimPosition, Velocity};

/// Отчего урон: другие механики решают по этому, что ещё сделать (удар
/// зомби может ранить, см. `injuries`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DamageCause {
    ZombieHit,
    Bleeding,
    Hunger,
}

/// Игроку нанесён урон. `player` здесь сущность персонажа: событие живёт
/// один тик внутри сервера, по сети и в файлы не идёт.
#[derive(Message, Clone, Copy, Debug)]
pub struct DamagePlayer {
    pub player: Entity,
    pub amount: f32,
    pub cause: DamageCause,
}

/// Игрок умер и появился заново (здоровье уже полное, место уже новое).
#[derive(Message, Clone, Copy, Debug)]
pub struct PlayerRespawned {
    pub player: Entity,
}

pub(crate) fn plugin(app: &mut App) {
    app.add_message::<DamagePlayer>()
        .add_message::<PlayerRespawned>()
        .add_systems(FixedUpdate, (apply_damage, respawn_dead).chain().in_set(Tick::Damage));
}

/// Снять урон со здоровья. Умирает игрок здесь и только здесь.
fn apply_damage(mut damage: MessageReader<DamagePlayer>, mut players: Query<&mut PlayerHealth>) {
    for hit in damage.read() {
        let Ok(mut health) = players.get_mut(hit.player) else { continue };
        if player_health::damage(&mut health, hit.amount) {
            info!("Игрок {:?} погиб ({:?})", hit.player, hit.cause);
        }
    }
}

/// Персонаж погибшего игрока, который нужно поставить заново.
#[derive(bevy::ecs::query::QueryData)]
#[query_data(mutable)]
struct Respawnable {
    entity: Entity,
    health: &'static mut PlayerHealth,
    position: &'static mut SimPosition,
    velocity: &'static mut Velocity,
    previous: &'static mut PreviousSim,
    state: &'static mut MotionState,
}

/// Погибший сразу появляется заново у места появления мира.
fn respawn_dead(
    terrain: Option<Res<Terrain>>,
    plan: Option<Res<Plan>>,
    mut players: Query<Respawnable, (With<Player>, Without<Seated>)>,
    mut respawned: MessageWriter<PlayerRespawned>,
) {
    for mut p in &mut players {
        if !p.health.is_dead() {
            continue;
        }
        let spawn = plan.as_ref().map_or((0.0, 0.0), |p| p.spawn);
        let y = terrain.as_ref().map_or(0.0, |t| t.height(spawn.0, spawn.1));
        p.position.0 = Vec3::new(spawn.0, y, spawn.1);
        p.velocity.0 = Vec3::ZERO;
        p.previous.position = p.position.0;
        *p.state = MotionState::default();
        let max = p.health.max;
        let deaths = p.health.deaths.wrapping_add(1);
        *p.health = PlayerHealth { current: max, deaths, ..*p.health };
        respawned.write(PlayerRespawned { player: p.entity });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, shared::tick::plugin, plugin))
            .init_resource::<Respawns>()
            .add_systems(
                FixedUpdate,
                (|mut r: MessageReader<PlayerRespawned>, mut n: ResMut<Respawns>| n.0 += r.read().count())
                    .in_set(Tick::Effects),
            );
        app
    }

    #[derive(Resource, Default)]
    struct Respawns(usize);

    fn tick(app: &mut App) {
        app.world_mut().run_schedule(FixedUpdate);
    }

    fn player(app: &mut App) -> Entity {
        app.world_mut()
            .spawn((Player, SimPosition(Vec3::new(5.0, 0.0, 5.0)), PlayerHealth::default()))
            .id()
    }

    fn hit(app: &mut App, player: Entity, amount: f32) {
        app.world_mut().write_message(DamagePlayer { player, amount, cause: DamageCause::ZombieHit });
    }

    #[test]
    fn damage_lowers_health() {
        let mut app = app();
        let p = player(&mut app);
        hit(&mut app, p, 30.0);
        tick(&mut app);
        assert_eq!(app.world().get::<PlayerHealth>(p).unwrap().current, 70.0);
        assert_eq!(app.world().resource::<Respawns>().0, 0);
    }

    #[test]
    fn dies_once_and_respawns_full() {
        let mut app = app();
        let p = player(&mut app);
        hit(&mut app, p, 80.0);
        hit(&mut app, p, 80.0);
        hit(&mut app, p, 80.0);
        tick(&mut app);
        let health = *app.world().get::<PlayerHealth>(p).unwrap();
        assert_eq!(health.current, health.max);
        assert_eq!(health.deaths, 1);
        assert_eq!(app.world().get::<SimPosition>(p).unwrap().0, Vec3::ZERO);
        assert_eq!(app.world().resource::<Respawns>().0, 1);
    }
}
