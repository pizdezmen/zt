//! Инвентарь на сервере: выполняет просьбы игроков и шлёт каждому его
//! инвентарь. Сохраняется он вместе с игроком, см. [`crate::saves`].

use bevy::prelude::*;
use lightyear::prelude::server::ClientOf;
use lightyear::prelude::*;
use shared::inventory::{Bags, EquipSlot, Inventory, ItemCatalog, ItemStack, MoveError};
use shared::inventory_net::{InventoryChannel, InventoryRequest, InventorySync, Outfit};

pub struct InventoryPlugin;

/// Отправка инвентаря хозяину (после всех изменений за кадр).
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct SendInventory;

impl Plugin for InventoryPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(
            Update,
            (handle_requests, (send_to_owner, update_outfit).in_set(SendInventory)).chain(),
        );
    }
}

/// Выполнить одну просьбу игрока. При ошибке инвентарь не меняется.
pub fn apply(inv: &mut Inventory, catalog: &ItemCatalog, request: InventoryRequest) -> Result<(), MoveError> {
    match request {
        InventoryRequest::Move { from, to, count } => {
            Bags::new(inv, None).move_items(catalog, from, to, count).map(drop)
        }
        InventoryRequest::QuickMove { from } => Bags::new(inv, None).quick_move(catalog, from).map(drop),
        InventoryRequest::Select(index) => inv.select(index).then_some(()).ok_or(MoveError::NoSlot),
    }
}

/// Пробный набор (F10, меню разработчика, см. `dev`), пока в игре нет лута: рюкзак, если его нет, и
/// по несколько штук разных вещей. Что не влезло, пропадает.
const TEST_ITEMS: [(&str, u16); 18] = [
    ("water", 3),
    ("canned_food", 2),
    ("bandage", 5),
    ("medkit", 1),
    ("ammo_9mm", 60),
    ("ammo_45", 18),
    ("ammo_556", 60),
    ("ammo_762", 15),
    ("ammo_12g", 18),
    ("flashlight", 1),
    ("matches", 2),
    ("nails", 40),
    ("cloth", 4),
    ("cap", 1),
    ("jacket", 1),
    ("gloves", 1),
    ("boots", 1),
    ("backpack_small", 1),
];

const TEST_GUNS: [&str; 6] = ["pistol_01", "revolver_01", "smg_01", "rifle_01", "hunting_rifle_01", "shotgun_01"];

pub fn give_test_items(inv: &mut Inventory, catalog: &ItemCatalog) {
    let back = &mut inv.equipment[EquipSlot::Back.index()];
    if back.is_none()
        && let Some(def) = catalog.by_key("backpack_hiking")
    {
        *back = Some(ItemStack::new(def, 1));
    }
    // Всё оружие сразу в быстрые слоты 1–6 (клавиши 1–6), чтобы было из чего стрелять.
    for (slot, key) in TEST_GUNS.into_iter().enumerate() {
        if inv.hotbar[slot].is_none()
            && let Some(def) = catalog.by_key(key)
        {
            inv.hotbar[slot] = Some(ItemStack::new(def, 1));
        }
    }
    let mut bags = Bags::new(inv, None);
    for (key, count) in TEST_ITEMS {
        if let Some(def) = catalog.by_key(key) {
            let _ = bags.add(catalog, def.id, count);
        }
    }
}

fn handle_requests(
    mut receivers: Query<(&mut MessageReceiver<InventoryRequest>, Option<&crate::PlayerEntity>), With<ClientOf>>,
    mut players: Query<&mut Inventory>,
    catalog: Res<ItemCatalog>,
) {
    for (mut receiver, me) in &mut receivers {
        let requests: Vec<InventoryRequest> = receiver.receive().collect();
        if requests.is_empty() {
            continue;
        }
        let Some(mut inv) = me.and_then(|me| players.get_mut(me.0).ok()) else {
            continue;
        };
        // Инвентарь помечается изменённым даже при отказе: клиент получит
        // его заново и вернёт вещь на место.
        let inv = &mut *inv;
        for request in requests {
            if let Err(e) = apply(inv, &catalog, request) {
                debug!("Инвентарь: отказ {request:?}: {e:?}");
            }
        }
    }
}

/// После каждого изменения шлём хозяину его инвентарь целиком. Своему игроку
/// в одиночной игре тоже сообщением: lightyear доставляет его без сети.
fn send_to_owner(
    players: Query<(&Inventory, &ControlledBy), Changed<Inventory>>,
    mut senders: Query<&mut MessageSender<InventorySync>, With<ClientOf>>,
) {
    for (inv, owner) in &players {
        if let Ok(mut sender) = senders.get_mut(owner.owner) {
            sender.send::<InventoryChannel>(InventorySync(inv.clone()));
        }
    }
}

fn update_outfit(mut players: Query<(&Inventory, &mut Outfit), Changed<Inventory>>) {
    for (inv, mut outfit) in &mut players {
        outfit.set_if_neq(Outfit::of(inv));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shared::inventory::{Section, SlotRef};

    #[test]
    fn requests_follow_the_rules() {
        let c = ItemCatalog::builtin();
        let mut inv = Inventory::default();
        inv.hotbar[0] = Some(ItemStack::new(c.by_key("boots").unwrap(), 1));
        let to_head = InventoryRequest::Move {
            from: SlotRef::new(Section::Hotbar, 0),
            to: SlotRef::new(Section::Equipment, EquipSlot::Head as u16),
            count: 1,
        };
        assert_eq!(apply(&mut inv, &c, to_head), Err(MoveError::NotAllowed));
        let to_feet = InventoryRequest::Move {
            from: SlotRef::new(Section::Hotbar, 0),
            to: SlotRef::new(Section::Equipment, EquipSlot::Feet as u16),
            count: 1,
        };
        assert_eq!(apply(&mut inv, &c, to_feet), Ok(()));
        assert_eq!(apply(&mut inv, &c, InventoryRequest::Select(4)), Ok(()));
        assert_eq!(apply(&mut inv, &c, InventoryRequest::Select(9)), Err(MoveError::NoSlot));
        assert_eq!(inv.selected, 4);
    }

    #[test]
    fn test_items_come_with_backpack() {
        let c = ItemCatalog::builtin();
        let mut inv = Inventory::default();
        give_test_items(&mut inv, &c);
        assert_eq!(inv.equipped(EquipSlot::Back).unwrap().item, c.by_key("backpack_hiking").unwrap().id);
        // Оружие сразу в первых быстрых слотах. Сумка (тоже рюкзак) в рюкзак
        // не кладётся и уходит в следующий свободный быстрый слот.
        assert_eq!(inv.backpack().iter().flatten().count(), TEST_ITEMS.len() - 1);
        for (slot, key) in TEST_GUNS.into_iter().enumerate() {
            assert_eq!(inv.hotbar[slot].as_ref().unwrap().item, c.by_key(key).unwrap().id);
        }
        let bag = inv.hotbar[TEST_GUNS.len()].as_ref().unwrap();
        assert_eq!(bag.item, c.by_key("backpack_small").unwrap().id);
        // Второй раз: рюкзак тот же, вещи докладываются.
        give_test_items(&mut inv, &c);
        let bandages: u16 = inv
            .backpack()
            .iter()
            .chain(&inv.hotbar)
            .flatten()
            .filter(|s| s.item == c.by_key("bandage").unwrap().id)
            .map(|s| s.count)
            .sum();
        assert_eq!(bandages, 10);
    }
}
