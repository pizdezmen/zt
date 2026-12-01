//! Изменения мира по кускам: что игроки поменяли в сгенерированном мире.
//!
//! Мир каждый раз одинаково считается из зерна и плана, поэтому на диск идёт
//! только разница: «в этом шкафу теперь лежит вот это», «этого зомби больше
//! нет». То, чего игроки не трогали, не хранится.
//!
//! Записи лежат кусками ([`REGION_SIZE`] на [`REGION_SIZE`] метров), каждый
//! кусок в своём файле `saves/<мир>/changes/<x>_<z>.ron`. Кусок читается с
//! диска, когда к нему первый раз обращаются, и пишется обратно, только если
//! в нём что-то поменялось.
//!
//! Как пользоваться (код лута, зомби и т. п.):
//! - запись находится по месту ([`Vec2`], X и Z в метрах) и по тому, что это
//!   ([`Thing`]); место должно быть всегда одно и то же для одной вещи
//!   (у мебели, например, угол её дома из плана), по нему выбирается кусок;
//! - [`WorldChanges::get`]: есть ли изменение (нет = как сгенерировано);
//! - [`WorldChanges::set`]: записать новое состояние;
//! - сохраняет [`crate::saves`] сам, раз в минуту и при выходе.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use bevy::prelude::*;
use serde::{Deserialize, Serialize};
use shared::inventory::Container;

use crate::ron_file::{read_ron, write_ron};

/// Сторона куска изменений, м (8×8 кусков земли по 64 м).
pub const REGION_SIZE: f32 = 512.0;

/// Что поменялось. Номер однозначно указывает на вещь в мире, который
/// считается из плана.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Thing {
    /// Мебель с вещами: дом по номеру в плане мира и номер мебели в доме.
    Furniture { house: u32, index: u16 },
    /// Зомби мира по его постоянному номеру.
    Zombie(u64),
    /// Машина мира по номеру места ([`crate::world_cars::CarSpot::id`]).
    /// `Gone`: её тронули, теперь она обычная машина в `vehicles.ron`.
    ParkedCar(u64),
}

/// Какой вещь стала.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub enum Change {
    /// Что сейчас лежит внутри (взятое уже убрано). Все ячейки пустые =
    /// всё вынесли, заново лут там не появится.
    Contents(Container),
    /// Вещи больше нет: зомби убит, мебель сломана.
    Gone,
}

/// Номер куска по месту.
pub type RegionKey = (i32, i32);

pub fn region_of(at: Vec2) -> RegionKey {
    (
        (at.x / REGION_SIZE).floor() as i32,
        (at.y / REGION_SIZE).floor() as i32,
    )
}

/// Один кусок: записи по порядку, чтобы файл не менялся без причины.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
struct Region(BTreeMap<Thing, Change>);

/// Все изменения мира. Ресурс есть, когда мир загружен
/// ([`crate::saves::insert_saves`]).
#[derive(Resource, Debug, Default)]
pub struct WorldChanges {
    /// Папка `changes/`. `None`: только в памяти, на диск не пишется.
    dir: Option<PathBuf>,
    regions: HashMap<RegionKey, Region>,
    /// Куски, которые поменялись после последнего сохранения.
    dirty: HashSet<RegionKey>,
}

impl WorldChanges {
    /// Изменения мира в папке `dir` (читаются по мере надобности).
    pub fn on_disk(dir: PathBuf) -> Self {
        Self {
            dir: Some(dir),
            ..default()
        }
    }

    /// Только в памяти (тесты, мир без папки).
    pub fn in_memory() -> Self {
        Self::default()
    }

    /// Что стало с вещью. `None`: её не трогали, она как сгенерирована.
    pub fn get(&mut self, at: Vec2, thing: &Thing) -> Option<&Change> {
        self.region(region_of(at)).0.get(thing)
    }

    /// Записать, какой вещь стала.
    pub fn set(&mut self, at: Vec2, thing: Thing, change: Change) {
        let key = region_of(at);
        let region = self.region(key);
        if region.0.get(&thing) == Some(&change) {
            return;
        }
        region.0.insert(thing, change);
        self.dirty.insert(key);
    }

    /// Записать на диск куски, которые поменялись.
    pub fn save(&mut self) -> std::io::Result<()> {
        let Some(dir) = &self.dir else {
            self.dirty.clear();
            return Ok(());
        };
        let mut keys: Vec<RegionKey> = self.dirty.iter().copied().collect();
        keys.sort();
        for key in keys {
            write_ron(&file(dir, key), &self.regions[&key])?;
            self.dirty.remove(&key);
        }
        Ok(())
    }

    fn region(&mut self, key: RegionKey) -> &mut Region {
        let dir = self.dir.as_deref();
        self.regions
            .entry(key)
            .or_insert_with(|| dir.and_then(|d| read_ron(&file(d, key))).unwrap_or_default())
    }
}

fn file(dir: &Path, (x, z): RegionKey) -> PathBuf {
    dir.join(format!("{x}_{z}.ron"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use shared::inventory::{ItemCatalog, ItemStack};

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("zt-changes-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn regions_by_place() {
        assert_eq!(region_of(Vec2::new(0.0, 0.0)), (0, 0));
        assert_eq!(region_of(Vec2::new(511.9, 512.0)), (0, 1));
        assert_eq!(region_of(Vec2::new(-0.1, 1300.0)), (-1, 2));
    }

    #[test]
    fn survive_restart() {
        let c = ItemCatalog::builtin();
        let dir = temp_dir("restart");
        let shelf = Thing::Furniture { house: 17, index: 3 };
        let house = Vec2::new(700.0, 1200.0);
        let mut left = Container::new(4);
        left.slots[1] = Some(ItemStack::new(c.by_key("bandage").unwrap(), 2));

        let mut changes = WorldChanges::on_disk(dir.clone());
        assert_eq!(changes.get(house, &shelf), None);
        changes.set(house, shelf.clone(), Change::Contents(left.clone()));
        changes.set(Vec2::new(-30.0, 5.0), Thing::Zombie(42), Change::Gone);
        changes.save().unwrap();
        // Два куска = два файла.
        assert!(dir.join("1_2.ron").exists());
        assert!(dir.join("-1_0.ron").exists());

        // Мир загружен заново.
        let mut again = WorldChanges::on_disk(dir.clone());
        assert_eq!(again.get(house, &shelf), Some(&Change::Contents(left)));
        assert_eq!(again.get(Vec2::new(-30.0, 5.0), &Thing::Zombie(42)), Some(&Change::Gone));
        assert_eq!(again.get(Vec2::new(-30.0, 5.0), &Thing::Zombie(43)), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn writes_only_changed_regions() {
        let dir = temp_dir("dirty");
        let mut changes = WorldChanges::on_disk(dir.clone());
        changes.set(Vec2::ZERO, Thing::Zombie(1), Change::Gone);
        changes.save().unwrap();
        let path = dir.join("0_0.ron");
        std::fs::remove_file(&path).unwrap();
        // Ничего не поменялось (то же самое ещё раз): файл не пишется.
        changes.set(Vec2::ZERO, Thing::Zombie(1), Change::Gone);
        changes.save().unwrap();
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn broken_region_is_kept_aside() {
        let dir = temp_dir("broken");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("0_0.ron"), "не ron").unwrap();
        let mut changes = WorldChanges::on_disk(dir.clone());
        assert_eq!(changes.get(Vec2::ONE, &Thing::Zombie(1)), None);
        assert!(dir.join("0_0.ron.broken").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
