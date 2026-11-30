//! Лут в мебели домов.
//!
//! Хранилище в доме (шкаф, холодильник и т. п., у вида мебели `cells > 0`
//! в `assets/furniture.ron`) называется по номеру дома и номеру мебели
//! ([`ContainerKey`]). Пока его никто не открывал, его содержимое целиком
//! задаётся зерном: [`roll_loot`] даёт одно и то же при каждом вызове.
//! Сервер катает лут при первом открытии и дальше хранит то, что осталось.
//!
//! Открыть можно только стоя рядом ([`OPEN_DISTANCE`]); отошёл дальше
//! [`CLOSE_DISTANCE`], и хранилище закрывается само.

use bevy::math::Vec3;
use serde::{Deserialize, Serialize};
use worldgen::building::generate_house;
use worldgen::furniture::{Furniture, FurnitureCatalog, FurnitureDef, furnish};
use worldgen::noise::{Rng, mix};
use worldgen::plan::{PlanHouse, WorldPlan};

use crate::inventory::{Container, ItemCatalog};

/// Открыть хранилище можно, если до него (до края) не дальше, м.
pub const OPEN_DISTANCE: f32 = 1.5;
/// Отошёл от открытого хранилища дальше, м: оно закрывается.
pub const CLOSE_DISTANCE: f32 = 3.0;

/// Какое хранилище: номер дома в плане мира и номер мебели в доме.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ContainerKey {
    pub house: u32,
    pub furniture: u16,
}

/// Хранилище по ключу: дом, мебель и её вид. `None`, если такого нет или
/// эта мебель не открывается.
pub fn find_container(
    plan: &WorldPlan,
    key: ContainerKey,
) -> Option<(&PlanHouse, Furniture, &'static FurnitureDef)> {
    let house = plan.houses.get(key.house as usize)?;
    let f = *furnish(&generate_house(house.seed)).get(key.furniture as usize)?;
    let def = FurnitureCatalog::builtin().kinds.get(f.kind as usize)?;
    (def.cells > 0).then_some((house, f, def))
}

/// Расстояние от точки (ступни персонажа) до мебели: по горизонтали до края
/// мебели, а если точка не на этаже дома, бесконечность.
pub fn distance_to(house: &PlanHouse, f: &Furniture, p: Vec3) -> f32 {
    if (p.y - house.floor).abs() > 1.5 {
        return f32::INFINITY;
    }
    let (u, v) = house.to_local(p.x, p.z);
    let du = ((u - f.x).abs() - f.size_x / 2.0).max(0.0);
    let dv = ((v - f.z).abs() - f.size_z / 2.0).max(0.0);
    (du * du + dv * dv).sqrt()
}

/// Зерно лута одной мебели.
pub fn loot_seed(house: &PlanHouse, furniture: u16) -> u64 {
    mix(house.seed ^ 0x4C6F_6F74 ^ (furniture as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15))
}

/// Что лежит в нетронутом хранилище. Предметы, которых нет в каталоге, пропускаются.
pub fn roll_loot(catalog: &ItemCatalog, def: &FurnitureDef, seed: u64) -> Container {
    let mut container = Container::new(def.cells as usize);
    let Some(table) = &def.loot else {
        return container;
    };
    let mut rng = Rng::new(seed);
    if rng.chance(table.empty) {
        return container;
    }
    let total: u32 = table.items.iter().map(|i| i.1).sum();
    if total == 0 {
        return container;
    }
    let rolls = rng.range(table.rolls.0, table.rolls.1);
    // Сначала к таким же вещам, потом в пустые ячейки.
    let place = |item: &crate::inventory::ItemDef, count: u16, c: &mut Container| {
        let mut left = count;
        for slot in c.slots.iter_mut() {
            if left == 0 {
                break;
            }
            match slot {
                Some(s) if s.item == item.id && s.count < item.stack => {
                    let n = left.min(item.stack - s.count);
                    s.count += n;
                    left -= n;
                }
                None => {
                    let n = left.min(item.stack);
                    *slot = Some(crate::inventory::ItemStack::new(item, n));
                    left -= n;
                }
                _ => {}
            }
        }
    };
    for _ in 0..rolls {
        let mut pick = rng.range(0, total - 1);
        let Some(entry) = table.items.iter().find(|i| {
            if pick < i.1 {
                true
            } else {
                pick -= i.1;
                false
            }
        }) else {
            continue;
        };
        let count = rng.range(entry.2, entry.3) as u16;
        if let Some(item) = catalog.by_key(&entry.0) {
            place(item, count.max(1), &mut container);
        }
    }
    container
}

#[cfg(test)]
mod tests {
    use super::*;
    use worldgen::furniture::FurnitureCatalog;

    /// Все предметы из таблиц есть в каталоге, лут одинаков по зерну, иногда не пустой.
    #[test]
    fn loot_tables_are_valid() {
        let items = ItemCatalog::builtin();
        let furniture = FurnitureCatalog::builtin();
        for def in furniture.kinds.iter().filter(|d| d.loot.is_some()) {
            for (key, ..) in &def.loot.as_ref().unwrap().items {
                assert!(
                    items.by_key(key).is_some(),
                    "{}: нет предмета {key}",
                    def.key
                );
            }
            let mut found = 0;
            for seed in 0..200 {
                let a = roll_loot(&items, def, seed);
                assert_eq!(a, roll_loot(&items, def, seed));
                assert_eq!(a.slots.len(), def.cells as usize);
                found += a.slots.iter().flatten().count();
            }
            assert!(found > 0, "{} всегда пустой", def.key);
        }
    }
}
