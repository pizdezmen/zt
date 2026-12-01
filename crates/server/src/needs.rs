//! Голод и жажда на сервере: сытость и вода убывают со временем, на нуле
//! отнимают здоровье (событием [`DamagePlayer`], урон считает
//! `player_damage`). Вещь в руках (еда, вода, бинт, аптечка) используется по
//! просьбе [`Consume`]. Хозяину шлём [`NeedsStatus`], когда число на полосе
//! поменялось. Выносливость считается в движении (`shared`), травмы в
//! `injuries`. Появился заново: сытый и напоенный.

use bevy::prelude::*;

use crate::inbox::Inbox;
use lightyear::prelude::server::ClientOf;
use lightyear::prelude::*;
use shared::inventory::{Inventory, ItemCatalog};
use shared::inventory_net::InventoryChannel;
use crate::player_damage::{DamageCause, DamagePlayer, PlayerRespawned};
use shared::injuries::{Injuries, hunger_rate};
use shared::needs::{Consume, Needs, NeedsStatus, consumable, use_item, worth_using};
use shared::player_health::PlayerHealth;
use shared::tick::Tick;

pub struct NeedsPlugin;

impl Plugin for NeedsPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(crate::inbox::plugin::<Consume>)
            .add_message::<DamagePlayer>()
            .add_message::<PlayerRespawned>()
            .add_systems(
                FixedUpdate,
                (
                    // Съеденная вещь уходит из инвентаря; инвентарь уйдёт
                    // хозяину в фазе рассылки.
                    consume.in_set(Tick::Input),
                    starve.in_set(Tick::Hits),
                    (drain, reset_on_respawn).in_set(Tick::Effects),
                    send_to_owner.in_set(Tick::Send),
                ),
            );
    }
}

/// Что последний раз отправили хозяину.
#[derive(Component, Default)]
struct SentNeeds(Option<NeedsStatus>);

fn drain(time: Res<Time>, mut players: Query<&mut Needs>) {
    let dt = time.delta_secs();
    for mut needs in &mut players {
        needs.tick(dt);
    }
}

/// Голод и жажда на нуле отнимают здоровье.
fn starve(time: Res<Time>, players: Query<(Entity, &Needs)>, mut damage: MessageWriter<DamagePlayer>) {
    let dt = time.delta_secs();
    for (player, needs) in &players {
        let rate = hunger_rate(needs.food, needs.water);
        if rate > 0.0 {
            damage.write(DamagePlayer { player, amount: rate * dt, cause: DamageCause::Hunger });
        }
    }
}

/// Появился заново: сытый и напоенный.
fn reset_on_respawn(mut respawned: MessageReader<PlayerRespawned>, mut players: Query<&mut Needs>) {
    for r in respawned.read() {
        if let Ok(mut needs) = players.get_mut(r.player) {
            *needs = Needs::default();
        }
    }
}

fn consume(
    mut receivers: Query<(&mut Inbox<Consume>, Option<&crate::PlayerEntity>), With<ClientOf>>,
    mut players: Query<(&mut Inventory, &mut Needs, Option<&mut PlayerHealth>, Option<&mut Injuries>)>,
    catalog: Res<ItemCatalog>,
) {
    for (mut receiver, me) in &mut receivers {
        let count = receiver.drain().count();
        let Some((mut inv, mut needs, mut health, mut injuries)) = me.and_then(|me| players.get_mut(me.0).ok()) else {
            continue;
        };
        for _ in 0..count {
            let Some(stack) = inv.in_hands() else { continue };
            let Some(def) = catalog.get(stack.item) else { continue };
            // Не еда и не лекарство, или незачем: вещь остаётся.
            if !consumable(def) || !worth_using(def, &needs, health.as_deref(), injuries.as_deref()) {
                continue;
            }
            use_item(def, &mut needs, health.as_deref_mut(), injuries.as_deref_mut());
            let selected = inv.selected as usize;
            let slot = &mut inv.hotbar[selected];
            if let Some(stack) = slot {
                stack.count -= 1;
                if stack.count == 0 {
                    *slot = None;
                }
            }
        }
    }
}

fn send_to_owner(
    mut commands: Commands,
    mut players: Query<(Entity, &Needs, &ControlledBy, Option<&mut SentNeeds>)>,
    mut senders: Query<&mut MessageSender<NeedsStatus>, With<ClientOf>>,
) {
    for (entity, needs, owner, sent) in &mut players {
        let status = needs.status();
        let Some(mut sent) = sent else {
            commands.entity(entity).insert(SentNeeds::default());
            continue;
        };
        if sent.0 == Some(status) {
            continue;
        }
        if let Ok(mut sender) = senders.get_mut(owner.owner) {
            sender.send::<InventoryChannel>(status);
            sent.0 = Some(status);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shared::{Player, SimPosition};

    /// Голод отдельно, вместе с уроном игроку (кто снимает здоровье).
    fn app() -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, shared::tick::plugin, crate::player_damage::plugin, NeedsPlugin))
            .init_resource::<ItemCatalog>();
        app
    }

    fn tick(app: &mut App, secs: f32) {
        app.world_mut()
            .resource_mut::<Time>()
            .advance_by(core::time::Duration::from_secs_f32(secs));
        app.world_mut().run_schedule(FixedUpdate);
    }

    #[test]
    fn hunger_hurts_and_respawn_feeds() {
        let mut app = app();
        let p = app
            .world_mut()
            .spawn((Player, SimPosition(Vec3::ZERO), PlayerHealth::default(), Needs { food: 0.0, water: 0.0 }))
            .id();
        tick(&mut app, 1.0);
        let health = *app.world().get::<PlayerHealth>(p).unwrap();
        assert!(health.current < health.max, "голод не отнимает здоровье");
        // Очень долго голодает: умирает, появляется заново сытым.
        app.world_mut().get_mut::<PlayerHealth>(p).unwrap().current = 0.001;
        tick(&mut app, 1.0);
        assert_eq!(app.world().get::<PlayerHealth>(p).unwrap().deaths, 1);
        let needs = *app.world().get::<Needs>(p).unwrap();
        assert!(needs.food > 99.0 && needs.water > 99.0, "{needs:?}");
    }
}
