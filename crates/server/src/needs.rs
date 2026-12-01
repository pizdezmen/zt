//! Голод, жажда и травмы на сервере: сытость и вода убывают со временем,
//! кровотечение и голод на нуле отнимают здоровье. Вещь в руках (еда, вода,
//! бинт, аптечка) используется по просьбе [`Consume`]. Хозяину шлём
//! [`NeedsStatus`], когда число на полосе поменялось. Выносливость
//! считается в движении (`shared`), травмы от ударов в `zombie_brain`.

use bevy::prelude::*;

use crate::inbox::Inbox;
use lightyear::prelude::server::ClientOf;
use lightyear::prelude::*;
use shared::inventory::{Inventory, ItemCatalog};
use shared::inventory_net::InventoryChannel;
use shared::injuries::{Injuries, hunger_rate};
use shared::needs::{Consume, Needs, NeedsStatus, consumable, use_item, worth_using};
use shared::player_health::{self, PlayerHealth};
use shared::tick::Tick;

pub struct NeedsPlugin;

impl Plugin for NeedsPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(crate::inbox::plugin::<Consume>).add_systems(
            FixedUpdate,
            (
                // Съеденная вещь уходит из инвентаря; инвентарь уйдёт хозяину
                // в фазе рассылки.
                consume.in_set(Tick::Input),
                (drain, hurt).chain().in_set(Tick::Effects),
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

/// Кровотечение и голод с жаждой на нуле отнимают здоровье.
fn hurt(time: Res<Time>, mut players: Query<(&Needs, &Injuries, &mut PlayerHealth)>) {
    let dt = time.delta_secs();
    for (needs, injuries, mut health) in &mut players {
        let rate = injuries.bleed_rate() + hunger_rate(needs.food, needs.water);
        if rate > 0.0 && player_health::damage(&mut health, rate * dt) {
            info!("Игрок погиб от ран или голода");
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
