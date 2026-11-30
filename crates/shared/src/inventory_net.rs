//! Инвентарь по сети.
//!
//! Решает сервер. Клиент шлёт просьбу ([`InventoryRequest`]), сервер
//! проверяет её правилами из [`crate::inventory`] и, если всё в порядке,
//! меняет инвентарь. После каждого изменения (и при входе) сервер шлёт
//! хозяину инвентарь целиком ([`InventorySync`]): он маленький, несколько
//! сотен байт. Чужой инвентарь клиент не получает никогда.
//!
//! Что видно всем (одежда, вещь в руках), идёт компонентом [`Outfit`] на
//! персонаже: по нему другие игроки увидят, во что ты одет.
//!
//! В одиночной игре свой игрок получает инвентарь тем же сообщением:
//! lightyear доставляет его внутри процесса, без сети.

use bevy::prelude::*;
use lightyear::prelude::*;
use serde::{Deserialize, Serialize};

use crate::inventory::{Container, EquipSlot, Inventory, ItemId, SlotRef};
use crate::loot::ContainerKey;

/// Канал инвентаря: надёжный и по порядку, в обе стороны.
pub struct InventoryChannel;

/// Просьба клиента что-то сделать с его инвентарём.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum InventoryRequest {
    /// Переложить `count` штук из `from` в `to` (перетаскивание мышью).
    Move { from: SlotRef, to: SlotRef, count: u16 },
    /// Быстро переложить в соседнюю область (Shift + ЛКМ).
    QuickMove { from: SlotRef },
    /// Выбрать быстрый слот (клавиши 1–9), номер 0..9.
    Select(u8),
    /// Открыть хранилище в доме (стоя рядом). Пока оно открыто, его ячейки
    /// это [`crate::inventory::Section::Container`].
    Open(ContainerKey),
    /// Закрыть открытое хранилище.
    Close,
}

/// Открытое хранилище, от сервера тому, кто его открыл: после открытия и
/// каждого изменения. `None`: хранилище закрыто (сам закрыл, отошёл или
/// открыть нельзя).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContainerSync(pub Option<(ContainerKey, Container)>);

/// Инвентарь целиком, от сервера хозяину.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InventorySync(pub Inventory);

/// Свой инвентарь у клиента: последнее, что прислал сервер.
/// `None`, пока сервер ничего не прислал.
#[derive(Resource, Default, Debug)]
pub struct MyInventory(pub Option<Inventory>);

/// Что на персонаже видно другим: надетые вещи и вещь в руках.
#[derive(Component, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outfit {
    /// По порядку [`EquipSlot::ALL`].
    pub equipment: [Option<ItemId>; 8],
    pub in_hands: Option<ItemId>,
}

impl Outfit {
    pub fn of(inv: &Inventory) -> Self {
        Self {
            equipment: inv.equipment.each_ref().map(|s| s.as_ref().map(|s| s.item)),
            in_hands: inv.in_hands().map(|s| s.item),
        }
    }

    pub fn worn(&self, slot: EquipSlot) -> Option<ItemId> {
        self.equipment[slot.index()]
    }
}

pub fn register(app: &mut App) {
    app.add_channel::<InventoryChannel>(ChannelSettings {
        mode: ChannelMode::OrderedReliable(ReliableSettings::default()),
        ..default()
    })
    .add_direction(NetworkDirection::Bidirectional);
    app.register_message::<InventoryRequest>()
        .add_direction(NetworkDirection::ClientToServer);
    app.register_message::<InventorySync>()
        .add_direction(NetworkDirection::ServerToClient);
    app.register_message::<ContainerSync>()
        .add_direction(NetworkDirection::ServerToClient);
    app.component::<Outfit>().replicate();
}

/// Клиент: запоминает свой инвентарь, присланный сервером.
pub fn receive_inventory(
    mut receivers: Query<&mut MessageReceiver<InventorySync>, With<Client>>,
    mut mine: ResMut<MyInventory>,
) {
    for mut receiver in &mut receivers {
        for InventorySync(inv) in receiver.receive() {
            mine.0 = Some(inv);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inventory::{ItemCatalog, ItemStack};

    #[test]
    fn outfit_shows_worn_items_and_hands() {
        let c = ItemCatalog::builtin();
        let mut inv = Inventory::default();
        let cap = c.by_key("cap").unwrap();
        let light = c.by_key("flashlight").unwrap();
        inv.equipment[EquipSlot::Head.index()] = Some(ItemStack::new(cap, 1));
        inv.hotbar[2] = Some(ItemStack::new(light, 1));
        inv.select(2);
        let outfit = Outfit::of(&inv);
        assert_eq!(outfit.worn(EquipSlot::Head), Some(cap.id));
        assert_eq!(outfit.worn(EquipSlot::Feet), None);
        assert_eq!(outfit.in_hands, Some(light.id));
    }
}
