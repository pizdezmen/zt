//! Голод и жажда на сервере: убывают со временем, пополняются едой и водой
//! из рук (просьба [`Consume`]). Хозяину шлём [`NeedsStatus`], когда число
//! на полосе поменялось. Выносливость считается в движении (`shared`).

use bevy::prelude::*;
use lightyear::prelude::server::ClientOf;
use lightyear::prelude::*;
use shared::inventory::{Inventory, ItemCatalog};
use shared::inventory_net::InventoryChannel;
use shared::needs::{Consume, Needs, NeedsStatus, consumable};

pub struct NeedsPlugin;

impl Plugin for NeedsPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(FixedUpdate, drain)
            .add_systems(
                Update,
                // Съеденная вещь уходит из инвентаря: после этого инвентарь
                // отправляется хозяину (`SendInventory`).
                consume.before(crate::inventory::SendInventory),
            )
            .add_systems(Update, send_to_owner.after(consume));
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

fn consume(
    mut receivers: Query<(&mut MessageReceiver<Consume>, Option<&crate::PlayerEntity>), With<ClientOf>>,
    mut players: Query<(&mut Inventory, &mut Needs)>,
    catalog: Res<ItemCatalog>,
) {
    for (mut receiver, me) in &mut receivers {
        let count = receiver.receive().count();
        let Some((mut inv, mut needs)) = me.and_then(|me| players.get_mut(me.0).ok()) else {
            continue;
        };
        for _ in 0..count {
            let Some(stack) = inv.in_hands() else { continue };
            let Some(def) = catalog.get(stack.item) else { continue };
            // Не еда, или есть незачем: вещь остаётся.
            if !consumable(def) || !needs.wants(def) {
                continue;
            }
            needs.consume(def);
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
