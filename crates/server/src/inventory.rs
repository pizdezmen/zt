//! Инвентарь на сервере: выполняет просьбы игроков, шлёт каждому его
//! инвентарь и сохраняет его в папку мира.
//!
//! Игрок сохраняется в `saves/<мир>/players/<кто>.ron`:
//! - в своей игре хозяин мира = `host`;
//! - друг через Steam = `steam_<Steam ID>`;
//! - вход по IP без Steam пока не сохраняется (выделенный сервер тоже
//!   переведём на Steam, тогда у всех будет Steam ID).
//!
//! Сохраняем, когда игрок уходит, раз в минуту и при закрытии программы.

use std::path::{Path, PathBuf};

use bevy::prelude::*;
use lightyear::connection::host::HostClient;
use lightyear::prelude::server::ClientOf;
use lightyear::prelude::*;
use shared::inventory::{Bags, EquipSlot, Inventory, ItemCatalog, ItemStack, MoveError};
use shared::inventory_net::{InventoryChannel, InventoryRequest, InventorySync, MyInventory, Outfit};

/// Как часто сохранять инвентари всех игроков, секунд.
const AUTOSAVE_SECS: f32 = 60.0;

/// Папка, куда сохраняются игроки этого мира. Без неё сервер не сохраняет
/// (так работают тесты).
#[derive(Resource, Clone, Debug)]
pub struct PlayerSaves(pub PathBuf);

impl PlayerSaves {
    pub fn for_world(name: &str) -> Self {
        Self(crate::world::world_dir(name).join("players"))
    }
}

/// Под каким именем сохраняется игрок. `None`: не сохраняется.
#[derive(Component, Clone, Debug, PartialEq, Eq)]
pub struct SaveKey(pub Option<String>);

impl SaveKey {
    pub fn of(peer: PeerId, is_host: bool) -> Self {
        if is_host {
            return Self(Some("host".into()));
        }
        Self(match peer {
            PeerId::Steam(id) => Some(format!("steam_{id}")),
            _ => None,
        })
    }
}

pub struct InventoryPlugin;

/// Отправка инвентаря хозяину (после всех изменений за кадр).
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct SendInventory;

impl Plugin for InventoryPlugin {
    fn build(&self, app: &mut App) {
        app.add_observer(save_on_leave).add_systems(
            Update,
            (
                handle_requests,
                (send_to_owner, update_outfit, mirror_for_host).in_set(SendInventory),
                autosave,
            )
                .chain(),
        )
        .add_systems(Last, save_on_exit);
    }
}

/// Инвентарь нового персонажа: сохранённый, если он есть, иначе пустой.
pub fn starting_inventory(saves: Option<&PlayerSaves>, key: &SaveKey) -> Inventory {
    match (saves, &key.0) {
        (Some(saves), Some(key)) => load(&saves.0, key),
        _ => Inventory::default(),
    }
}

fn file(dir: &Path, key: &str) -> PathBuf {
    dir.join(format!("{key}.ron"))
}

/// Загрузить игрока. Нет файла: пустой инвентарь. Файл битый: тоже пустой,
/// а битый файл откладывается в сторону (`.broken`), чтобы его не затёрло.
pub fn load(dir: &Path, key: &str) -> Inventory {
    let path = file(dir, key);
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Inventory::default();
    };
    match ron::from_str(&text) {
        Ok(inv) => inv,
        Err(e) => {
            error!("Не читается {}: {e}. Игрок начнёт с пустым инвентарём.", path.display());
            let _ = std::fs::rename(&path, path.with_extension("ron.broken"));
            Inventory::default()
        }
    }
}

/// Сохранить игрока: сначала во временный файл, потом переименование.
pub fn save(dir: &Path, key: &str, inv: &Inventory) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let text = ron::ser::to_string_pretty(inv, ron::ser::PrettyConfig::default())
        .map_err(std::io::Error::other)?;
    let path = file(dir, key);
    let tmp = path.with_extension("ron.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, &path)
}

fn save_one(saves: &PlayerSaves, key: &SaveKey, inv: &Inventory) {
    if let Some(key) = &key.0
        && let Err(e) = save(&saves.0, key, inv)
    {
        error!("Не удалось сохранить игрока {key}: {e}");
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
        InventoryRequest::GiveTestItems => {
            give_test_items(inv, catalog);
            Ok(())
        }
    }
}

/// Пробный набор (F10), пока в игре нет лута: рюкзак, если его нет, и
/// по несколько штук разных вещей. Что не влезло, пропадает.
const TEST_ITEMS: [(&str, u16); 14] = [
    ("water", 3),
    ("canned_food", 2),
    ("bandage", 5),
    ("medkit", 1),
    ("ammo_9mm", 30),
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

pub fn give_test_items(inv: &mut Inventory, catalog: &ItemCatalog) {
    let back = &mut inv.equipment[EquipSlot::Back.index()];
    if back.is_none()
        && let Some(def) = catalog.by_key("backpack_hiking")
    {
        *back = Some(ItemStack::new(def, 1));
    }
    // Пистолет сразу в быстрый слот 1 (клавиша 1), чтобы было из чего стрелять.
    if inv.hotbar[0].is_none()
        && let Some(def) = catalog.by_key("pistol_01")
    {
        inv.hotbar[0] = Some(ItemStack::new(def, 1));
    }
    let mut bags = Bags::new(inv, None);
    for (key, count) in TEST_ITEMS {
        if let Some(def) = catalog.by_key(key) {
            let _ = bags.add(catalog, def.id, count);
        }
    }
}

fn handle_requests(
    mut receivers: Query<(Entity, &mut MessageReceiver<InventoryRequest>), With<ClientOf>>,
    mut players: Query<(&mut Inventory, &ControlledBy)>,
    catalog: Res<ItemCatalog>,
) {
    for (client, mut receiver) in &mut receivers {
        let requests: Vec<InventoryRequest> = receiver.receive().collect();
        if requests.is_empty() {
            continue;
        }
        let Some((mut inv, _)) = players.iter_mut().find(|(_, owner)| owner.owner == client) else {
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

/// После каждого изменения шлём хозяину его инвентарь целиком.
fn send_to_owner(
    players: Query<(&Inventory, &ControlledBy), Changed<Inventory>>,
    mut senders: Query<&mut MessageSender<InventorySync>, (With<ClientOf>, Without<HostClient>)>,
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

/// Своя игра: клиент живёт в одном процессе с сервером, копируем напрямую.
fn mirror_for_host(
    players: Query<(&Inventory, &ControlledBy), Changed<Inventory>>,
    hosts: Query<(), With<HostClient>>,
    mine: Option<ResMut<MyInventory>>,
) {
    let Some(mut mine) = mine else { return };
    for (inv, owner) in &players {
        if hosts.contains(owner.owner) {
            mine.0 = Some(inv.clone());
        }
    }
}

fn autosave(
    time: Res<Time>,
    mut since: Local<f32>,
    saves: Option<Res<PlayerSaves>>,
    players: Query<(&Inventory, &SaveKey)>,
) {
    *since += time.delta_secs();
    if *since < AUTOSAVE_SECS {
        return;
    }
    *since = 0.0;
    let Some(saves) = saves else { return };
    for (inv, key) in &players {
        save_one(&saves, key, inv);
    }
}

/// Игрок ушёл (персонаж удаляется): сохраняем.
fn save_on_leave(
    trigger: On<Remove<Inventory>>,
    players: Query<(&Inventory, &SaveKey)>,
    saves: Option<Res<PlayerSaves>>,
) {
    if let (Some(saves), Ok((inv, key))) = (saves, players.get(trigger.entity)) {
        save_one(&saves, key, inv);
    }
}

/// Программу закрывают, а персонажи ещё на месте: сохраняем всех.
fn save_on_exit(
    mut exit: MessageReader<AppExit>,
    saves: Option<Res<PlayerSaves>>,
    players: Query<(&Inventory, &SaveKey)>,
) {
    if exit.read().next().is_none() {
        return;
    }
    let Some(saves) = saves else { return };
    for (inv, key) in &players {
        save_one(&saves, key, inv);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shared::inventory::{Section, SlotRef};

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("zt-inv-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn who_is_saved() {
        assert_eq!(SaveKey::of(PeerId::Local(0), true).0.as_deref(), Some("host"));
        assert_eq!(SaveKey::of(PeerId::Steam(76561198), false).0.as_deref(), Some("steam_76561198"));
        assert_eq!(SaveKey::of(PeerId::Netcode(42), false).0, None);
    }

    #[test]
    fn save_and_load_player() {
        let c = ItemCatalog::builtin();
        let dir = temp_dir("save");
        let mut inv = Inventory::default();
        inv.equipment[EquipSlot::Back.index()] = Some(ItemStack::new(c.by_key("backpack_small").unwrap(), 1));
        Bags::new(&mut inv, None).add(&c, c.by_key("bandage").unwrap().id, 7).unwrap();
        save(&dir, "steam_1", &inv).unwrap();
        assert_eq!(load(&dir, "steam_1"), inv);
        // Кого нет, тот начинает с пустого.
        assert_eq!(load(&dir, "steam_2"), Inventory::default());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn broken_file_is_kept_aside() {
        let dir = temp_dir("broken");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("host.ron"), "не ron").unwrap();
        assert_eq!(load(&dir, "host"), Inventory::default());
        assert!(dir.join("host.ron.broken").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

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
        assert_eq!(apply(&mut inv, &c, InventoryRequest::GiveTestItems), Ok(()));
        assert_eq!(inv.equipped(EquipSlot::Back).unwrap().item, c.by_key("backpack_hiking").unwrap().id);
        // Пистолет сразу в первом быстром слоте. Сумка (тоже рюкзак) в рюкзак
        // не кладётся и уходит в следующий быстрый слот.
        assert_eq!(inv.backpack().iter().flatten().count(), TEST_ITEMS.len() - 1);
        assert_eq!(inv.hotbar[0].as_ref().unwrap().item, c.by_key("pistol_01").unwrap().id);
        assert_eq!(inv.hotbar[1].as_ref().unwrap().item, c.by_key("backpack_small").unwrap().id);
        // Второй раз: рюкзак тот же, вещи докладываются.
        apply(&mut inv, &c, InventoryRequest::GiveTestItems).unwrap();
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
