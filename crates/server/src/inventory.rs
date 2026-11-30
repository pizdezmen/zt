//! Инвентарь на сервере: выполняет просьбы игроков и шлёт каждому его
//! инвентарь. Сохраняется он вместе с игроком, см. [`crate::saves`].
//!
//! Хранилища в домах (шкафы и т. п., [`shared::loot`]): игрок просит открыть
//! (`Open`), сервер проверяет, что он рядом, катает лут по зерну при первом
//! открытии, а то, что осталось после перекладывания, записывает в изменения
//! мира ([`WorldChanges`], `Thing::Furniture`). Пока
//! хранилище открыто ([`Looking`]), перекладывание работает и с его
//! ячейками, а всем, у кого оно открыто, после каждого изменения уходит его
//! содержимое ([`ContainerSync`]).

use bevy::prelude::*;
use lightyear::prelude::server::ClientOf;
use lightyear::prelude::*;
use std::collections::HashSet;

use crate::changes::{Change, Thing, WorldChanges};

use shared::inventory::{Bags, Container, EquipSlot, Inventory, ItemCatalog, ItemStack, MoveError};
use shared::inventory_net::{ContainerSync, InventoryChannel, InventoryRequest, InventorySync, Outfit};
use shared::loot::{CLOSE_DISTANCE, ContainerKey, OPEN_DISTANCE, distance_to, find_container, loot_seed, roll_loot};
use shared::movement::SimPosition;
use shared::terrain::Plan;

pub struct InventoryPlugin;

/// Отправка инвентаря хозяину (после всех изменений за кадр).
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct SendInventory;

/// У игрока открыто это хранилище.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Looking(pub ContainerKey);

/// Хранилища, изменённые за кадр: их содержимое уходит всем, у кого они открыты.
#[derive(Resource, Default)]
struct ChangedContainers(HashSet<ContainerKey>);

impl Plugin for InventoryPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<ChangedContainers>()
            .add_systems(
                Update,
                (
                    handle_requests,
                    close_when_far,
                    send_containers,
                    (send_to_owner, update_outfit).in_set(SendInventory),
                )
                    .chain(),
            );
    }
}

/// Выполнить одну просьбу игрока с инвентарём и открытым хранилищем (если
/// открыто). При ошибке ничего не меняется. Открыть и закрыть хранилище
/// здесь нельзя (это [`handle_requests`]): такие просьбы дают `NoSlot`.
pub fn apply(
    inv: &mut Inventory,
    container: Option<&mut Container>,
    catalog: &ItemCatalog,
    request: InventoryRequest,
) -> Result<(), MoveError> {
    match request {
        InventoryRequest::Move { from, to, count } => {
            Bags::new(inv, container).move_items(catalog, from, to, count).map(drop)
        }
        InventoryRequest::QuickMove { from } => Bags::new(inv, container).quick_move(catalog, from).map(drop),
        InventoryRequest::Select(index) => inv.select(index).then_some(()).ok_or(MoveError::NoSlot),
        InventoryRequest::Open(_) | InventoryRequest::Close => Err(MoveError::NoSlot),
    }
}

/// Где хранится изменение хранилища: угол его дома и номер.
fn change_key(plan: &Plan, key: ContainerKey) -> Option<(Vec2, Thing)> {
    let house = plan.houses.get(key.house as usize)?;
    Some((
        Vec2::new(house.x, house.z),
        Thing::Furniture {
            house: key.house,
            index: key.furniture,
        },
    ))
}

/// Что сейчас в хранилище: из изменений мира, а если его не трогали, по
/// зерну. `None`: такого хранилища нет или мебель сломана.
pub fn contents(
    changes: Option<&mut WorldChanges>,
    plan: &Plan,
    catalog: &ItemCatalog,
    key: ContainerKey,
) -> Option<Container> {
    let (house, _, def) = find_container(plan, key)?;
    if let (Some(changes), Some((at, thing))) = (changes, change_key(plan, key)) {
        match changes.get(at, &thing) {
            Some(Change::Contents(c)) => return Some(c.clone()),
            Some(Change::Gone) => return None,
            None => {}
        }
    }
    Some(roll_loot(catalog, def, loot_seed(house, key.furniture)))
}

/// Может ли игрок (ступни в `feet`) открыть хранилище: оно есть и рядом.
fn can_open(plan: &Plan, key: ContainerKey, feet: Vec3) -> bool {
    find_container(plan, key).is_some_and(|(house, f, _)| distance_to(house, &f, feet) <= OPEN_DISTANCE)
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
    mut receivers: Query<(Entity, &mut MessageReceiver<InventoryRequest>, Option<&crate::PlayerEntity>), With<ClientOf>>,
    mut players: Query<(&mut Inventory, &SimPosition, Option<&Looking>)>,
    mut senders: Query<&mut MessageSender<ContainerSync>, With<ClientOf>>,
    catalog: Res<ItemCatalog>,
    plan: Option<Res<Plan>>,
    mut changes: Option<ResMut<WorldChanges>>,
    mut changed: ResMut<ChangedContainers>,
    mut commands: Commands,
) {
    for (client, mut receiver, me) in &mut receivers {
        let requests: Vec<InventoryRequest> = receiver.receive().collect();
        if requests.is_empty() {
            continue;
        }
        let Some(me) = me else { continue };
        let Ok((mut inv, position, looking)) = players.get_mut(me.0) else {
            continue;
        };
        let mut looking = looking.map(|l| l.0);
        // Инвентарь помечается изменённым даже при отказе: клиент получит
        // его заново и вернёт вещь на место.
        let inv = &mut *inv;
        for request in requests {
            match request {
                InventoryRequest::Open(key) => {
                    let opened = plan.as_deref().is_some_and(|plan| {
                        can_open(plan, key, position.0)
                            && contents(changes.as_deref_mut(), plan, &catalog, key).is_some()
                    });
                    if opened {
                        looking = Some(key);
                        commands.entity(me.0).insert(Looking(key));
                        changed.0.insert(key);
                    } else {
                        debug!("Хранилище {key:?}: открыть нельзя");
                        looking = None;
                        commands.entity(me.0).remove::<Looking>();
                        if let Ok(mut sender) = senders.get_mut(client) {
                            sender.send::<InventoryChannel>(ContainerSync(None));
                        }
                    }
                }
                InventoryRequest::Close => {
                    looking = None;
                    commands.entity(me.0).remove::<Looking>();
                    if let Ok(mut sender) = senders.get_mut(client) {
                        sender.send::<InventoryChannel>(ContainerSync(None));
                    }
                }
                _ => {
                    // Открытое хранилище: берём его содержимое, а после
                    // перекладывания записываем, если оно поменялось.
                    let mut container = match (looking, plan.as_deref()) {
                        (Some(k), Some(plan)) => contents(changes.as_deref_mut(), plan, &catalog, k),
                        _ => None,
                    };
                    let before = container.clone();
                    if let Err(e) = apply(inv, container.as_mut(), &catalog, request) {
                        debug!("Инвентарь: отказ {request:?}: {e:?}");
                    }
                    if let (Some(k), Some(c), Some(plan)) = (looking, container, plan.as_deref())
                        && Some(&c) != before.as_ref()
                    {
                        if let (Some(changes), Some((at, thing))) = (changes.as_deref_mut(), change_key(plan, k)) {
                            changes.set(at, thing, Change::Contents(c));
                        }
                        changed.0.insert(k);
                    }
                }
            }
        }
    }
}

/// Отошёл от открытого хранилища: оно закрывается.
fn close_when_far(
    players: Query<(Entity, &SimPosition, &Looking, &ControlledBy)>,
    plan: Option<Res<Plan>>,
    mut senders: Query<&mut MessageSender<ContainerSync>, With<ClientOf>>,
    mut commands: Commands,
) {
    for (player, position, looking, owner) in &players {
        let near = plan
            .as_deref()
            .and_then(|plan| find_container(plan, looking.0))
            .is_some_and(|(house, f, _)| distance_to(house, &f, position.0) <= CLOSE_DISTANCE);
        if !near {
            commands.entity(player).remove::<Looking>();
            if let Ok(mut sender) = senders.get_mut(owner.owner) {
                sender.send::<InventoryChannel>(ContainerSync(None));
            }
        }
    }
}

/// Изменённые хранилища: содержимое всем, у кого они открыты.
fn send_containers(
    mut changed: ResMut<ChangedContainers>,
    plan: Option<Res<Plan>>,
    catalog: Res<ItemCatalog>,
    mut changes: Option<ResMut<WorldChanges>>,
    players: Query<(&Looking, &ControlledBy)>,
    mut senders: Query<&mut MessageSender<ContainerSync>, With<ClientOf>>,
) {
    if changed.0.is_empty() {
        return;
    }
    for (looking, owner) in &players {
        if changed.0.contains(&looking.0)
            && let Some(plan) = plan.as_deref()
            && let Some(c) = contents(changes.as_deref_mut(), plan, &catalog, looking.0)
            && let Ok(mut sender) = senders.get_mut(owner.owner)
        {
            sender.send::<InventoryChannel>(ContainerSync(Some((looking.0, c))));
        }
    }
    changed.0.clear();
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

    /// Нетронутое хранилище считается по зерну, взятое записывается в
    /// изменения мира и потом читается оттуда.
    #[test]
    fn taken_loot_is_remembered() {
        let c = ItemCatalog::builtin();
        let (terrain, world) = worldgen::plan::build_world(42, 4096);
        let plan = Plan::new(world, &terrain);
        // Первое непустое хранилище в мире.
        let key = (0..plan.houses.len() as u32)
            .flat_map(|house| (0..40u16).map(move |furniture| ContainerKey { house, furniture }))
            .find(|&k| contents(None, &plan, &c, k).is_some_and(|c| c.slots.iter().any(Option::is_some)))
            .expect("хоть где-то есть лут");
        let mut changes = WorldChanges::in_memory();
        let fresh = contents(Some(&mut changes), &plan, &c, key).unwrap();
        assert_eq!(Some(&fresh), contents(None, &plan, &c, key).as_ref());

        let mut inv = Inventory::default();
        give_test_items(&mut inv, &c);
        let mut box_ = fresh.clone();
        let from = SlotRef::new(Section::Container, box_.slots.iter().position(Option::is_some).unwrap() as u16);
        apply(&mut inv, Some(&mut box_), &c, InventoryRequest::QuickMove { from }).unwrap();
        assert_ne!(box_, fresh);
        let (at, thing) = change_key(&plan, key).unwrap();
        changes.set(at, thing, Change::Contents(box_.clone()));
        assert_eq!(contents(Some(&mut changes), &plan, &c, key), Some(box_));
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
        assert_eq!(apply(&mut inv, None, &c, to_head), Err(MoveError::NotAllowed));
        let to_feet = InventoryRequest::Move {
            from: SlotRef::new(Section::Hotbar, 0),
            to: SlotRef::new(Section::Equipment, EquipSlot::Feet as u16),
            count: 1,
        };
        assert_eq!(apply(&mut inv, None, &c, to_feet), Ok(()));
        assert_eq!(apply(&mut inv, None, &c, InventoryRequest::Select(4)), Ok(()));
        assert_eq!(apply(&mut inv, None, &c, InventoryRequest::Select(9)), Err(MoveError::NoSlot));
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
