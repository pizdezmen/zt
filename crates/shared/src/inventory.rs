//! Инвентарь: предметы, ячейки и правила перекладывания.
//!
//! Здесь только данные и правила, без сети и без экрана. Решает сервер:
//! клиент присылает запрос «переложить из ячейки А в ячейку Б», сервер
//! проверяет его этими же функциями и меняет инвентарь.
//!
//! Устройство:
//! - [`ItemCatalog`]: какие предметы бывают (файл `assets/items.ron`).
//! - [`ItemStack`]: стопка одинаковых предметов в одной ячейке.
//! - [`Inventory`]: у игрока 9 быстрых слотов и 8 слотов снаряжения.
//!   Ячейки рюкзака принадлежат самому рюкзаку (он лежит в слоте
//!   [`EquipSlot::Back`]), поэтому снятый рюкзак уносит вещи с собой,
//!   а без рюкзака ячеек нет.
//! - [`Container`]: хранилище в мире (шкаф, ящик).
//! - [`Bags`]: инвентарь игрока плюс открытое им хранилище. На нём
//!   работают все правила: [`Bags::move_items`], [`Bags::quick_move`],
//!   [`Bags::take_all`], [`Bags::add`].

use std::collections::HashMap;

use bevy::prelude::*;
use serde::{Deserialize, Serialize};

use crate::item_defs::GunDef;

/// Номер предмета в каталоге. По сети и в сохранениях идёт только он.
pub type ItemId = u16;

/// Число быстрых слотов.
pub const HOTBAR_SLOTS: usize = 9;

/// Слот снаряжения на персонаже.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EquipSlot {
    Head,
    Face,
    Body,
    Vest,
    Back,
    Hands,
    Legs,
    Feet,
}

impl EquipSlot {
    pub const ALL: [EquipSlot; 8] = [
        EquipSlot::Head,
        EquipSlot::Face,
        EquipSlot::Body,
        EquipSlot::Vest,
        EquipSlot::Back,
        EquipSlot::Hands,
        EquipSlot::Legs,
        EquipSlot::Feet,
    ];

    pub fn index(self) -> usize {
        self as usize
    }

    /// Название слота на экране.
    pub fn label(self) -> &'static str {
        match self {
            EquipSlot::Head => "Голова",
            EquipSlot::Face => "Лицо",
            EquipSlot::Body => "Тело",
            EquipSlot::Vest => "Жилет",
            EquipSlot::Back => "Рюкзак",
            EquipSlot::Hands => "Руки",
            EquipSlot::Legs => "Ноги",
            EquipSlot::Feet => "Обувь",
        }
    }
}

// ---------------------------------------------------------------- каталог

/// Описание предмета из `assets/items.ron`.
#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct ItemDef {
    pub id: ItemId,
    pub key: String,
    pub name: String,
    /// Сколько штук помещается в одну ячейку.
    #[serde(default = "one")]
    pub stack: u16,
    /// В какой слот снаряжения надевается.
    #[serde(default)]
    pub equip: Option<EquipSlot>,
    /// Сколько ячеек даёт (рюкзак).
    #[serde(default)]
    pub cells: u16,
    /// Огнестрельное оружие: как стреляет (см. [`crate::weapon`]).
    #[serde(default)]
    pub gun: Option<GunDef>,
    /// Холодное оружие: как бьёт (см. [`crate::melee`]).
    #[serde(default)]
    pub melee: Option<crate::melee::MeleeDef>,
    /// Сколько сытости даёт, если съесть (см. [`crate::needs`]).
    #[serde(default)]
    pub food: f32,
    /// Сколько воды даёт, если выпить.
    #[serde(default)]
    pub water: f32,
    /// Сколько здоровья возвращает (бинт, аптечка), см. [`crate::injuries`].
    #[serde(default)]
    pub heal: f32,
    /// Какие травмы лечит.
    #[serde(default)]
    pub cures: Vec<crate::injuries::Injury>,
}

fn one() -> u16 {
    1
}

/// Список предметов из `assets/items.ron`.
pub fn plugin(app: &mut App) {
    app.init_resource::<ItemCatalog>();
}

/// Все предметы игры. Один и тот же у сервера и клиента.
#[derive(Resource, Debug, Clone)]
pub struct ItemCatalog {
    items: Vec<ItemDef>,
    by_id: HashMap<ItemId, usize>,
}

/// Каталог, встроенный в игру при сборке.
const BUILTIN_ITEMS: &str = include_str!("../../../assets/items.ron");

impl Default for ItemCatalog {
    fn default() -> Self {
        Self::builtin()
    }
}

impl ItemCatalog {
    /// Каталог из `assets/items.ron`. Файл встроен в игру, поэтому сервер и
    /// клиент одной версии всегда знают одни и те же предметы.
    pub fn builtin() -> Self {
        Self::from_ron(BUILTIN_ITEMS).unwrap_or_else(|e| panic!("assets/items.ron: {e}"))
    }

    pub fn from_ron(text: &str) -> Result<Self, String> {
        let items: Vec<ItemDef> = ron::from_str(text).map_err(|e| e.to_string())?;
        let mut by_id = HashMap::new();
        let mut keys = HashMap::new();
        for (i, def) in items.iter().enumerate() {
            if by_id.insert(def.id, i).is_some() {
                return Err(format!("номер {} повторяется", def.id));
            }
            if keys.insert(def.key.as_str(), i).is_some() {
                return Err(format!("имя {} повторяется", def.key));
            }
            if def.stack == 0 {
                return Err(format!("{}: stack должен быть не меньше 1", def.key));
            }
            if def.equip.is_some() && def.stack != 1 {
                return Err(format!("{}: снаряжение не складывается, stack: 1", def.key));
            }
            if def.cells > 0 && def.equip != Some(EquipSlot::Back) {
                return Err(format!(
                    "{}: ячейки бывают только у рюкзака (equip: Some(Back))",
                    def.key
                ));
            }
            if let Some(gun) = &def.gun {
                if def.stack != 1 {
                    return Err(format!("{}: оружие не складывается, stack: 1", def.key));
                }
                if !items.iter().any(|d| d.key == gun.ammo) {
                    return Err(format!("{}: нет патронов {}", def.key, gun.ammo));
                }
            }
        }
        Ok(Self { items, by_id })
    }

    pub fn get(&self, id: ItemId) -> Option<&ItemDef> {
        self.by_id.get(&id).map(|&i| &self.items[i])
    }

    pub fn by_key(&self, key: &str) -> Option<&ItemDef> {
        self.items.iter().find(|d| d.key == key)
    }

    pub fn iter(&self) -> impl Iterator<Item = &ItemDef> {
        self.items.iter()
    }
}

// ---------------------------------------------------------------- ячейки

/// Ячейка: пустая или со стопкой.
pub type Slot = Option<ItemStack>;

/// Стопка одинаковых предметов в одной ячейке.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ItemStack {
    pub item: ItemId,
    pub count: u16,
    /// Ячейки внутри предмета (у рюкзака). У остальных пусто.
    /// Поле пишется всегда: по сети идёт формат без имён полей, и
    /// пропущенное поле сдвинуло бы всё, что идёт после него.
    #[serde(default)]
    pub cells: Vec<Slot>,
    /// Сколько патронов внутри (у оружия). У остальных 0.
    #[serde(default)]
    pub loaded: u16,
}

impl ItemStack {
    /// Новая стопка. У рюкзака сразу появляются пустые ячейки.
    pub fn new(def: &ItemDef, count: u16) -> Self {
        Self {
            item: def.id,
            count,
            cells: vec![None; def.cells as usize],
            loaded: 0,
        }
    }
}

/// Инвентарь игрока.
#[derive(Component, Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct Inventory {
    pub hotbar: [Slot; HOTBAR_SLOTS],
    /// По порядку [`EquipSlot::ALL`].
    pub equipment: [Slot; 8],
    /// Выбранный быстрый слот (0..9).
    pub selected: u8,
}

impl Inventory {
    pub fn equipped(&self, slot: EquipSlot) -> Option<&ItemStack> {
        self.equipment[slot.index()].as_ref()
    }

    /// Ячейки надетого рюкзака. Без рюкзака пусто.
    pub fn backpack(&self) -> &[Slot] {
        self.equipped(EquipSlot::Back).map_or(&[], |b| &b.cells)
    }

    /// Выбрать быстрый слот. Номер за пределами 0..9 не принимается.
    pub fn select(&mut self, index: u8) -> bool {
        if (index as usize) < HOTBAR_SLOTS {
            self.selected = index;
            true
        } else {
            false
        }
    }

    /// Что в руках (выбранный быстрый слот).
    pub fn in_hands(&self) -> Option<&ItemStack> {
        self.hotbar[self.selected as usize].as_ref()
    }

    pub fn in_hands_mut(&mut self) -> Option<&mut ItemStack> {
        self.hotbar[self.selected as usize].as_mut()
    }

    /// Ячейки, из которых можно брать вещи: быстрые слоты и рюкзак.
    fn carried_mut(&mut self) -> impl Iterator<Item = &mut Slot> {
        let back = self.equipment[EquipSlot::Back.index()]
            .as_mut()
            .map(|b| b.cells.iter_mut());
        self.hotbar.iter_mut().chain(back.into_iter().flatten())
    }

    /// Сколько штук предмета в быстрых слотах и рюкзаке.
    pub fn count_item(&self, item: ItemId) -> u32 {
        self.hotbar
            .iter()
            .chain(self.backpack())
            .flatten()
            .filter(|s| s.item == item)
            .map(|s| s.count as u32)
            .sum()
    }

    /// Забрать до `count` штук предмета из быстрых слотов и рюкзака
    /// (сначала из рюкзака). Возвращает, сколько забрали.
    pub fn take_item(&mut self, item: ItemId, count: u16) -> u16 {
        let mut left = count;
        let mut slots: Vec<&mut Slot> = self.carried_mut().collect();
        // Рюкзак раньше быстрых слотов: они идут после быстрых.
        let hotbar = HOTBAR_SLOTS.min(slots.len());
        slots.rotate_left(hotbar);
        for slot in slots {
            if left == 0 {
                break;
            }
            if let Some(s) = slot.as_mut()
                && s.item == item
            {
                let n = left.min(s.count);
                s.count -= n;
                left -= n;
                if s.count == 0 {
                    *slot = None;
                }
            }
        }
        count - left
    }
}

/// Хранилище в мире: шкаф, ящик и т. п.
#[derive(Component, Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Container {
    pub slots: Vec<Slot>,
}

impl Container {
    pub fn new(cells: usize) -> Self {
        Self {
            slots: vec![None; cells],
        }
    }
}

/// Раздел, в котором лежит ячейка.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Section {
    /// Ячейки надетого рюкзака.
    Backpack,
    Hotbar,
    /// Номер ячейки = [`EquipSlot::index`].
    Equipment,
    /// Открытое хранилище.
    Container,
}

/// Адрес ячейки.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SlotRef {
    pub section: Section,
    pub index: u16,
}

impl SlotRef {
    pub const fn new(section: Section, index: u16) -> Self {
        Self { section, index }
    }
}

/// Почему перекладывание не получилось. Ничего при этом не меняется.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveError {
    /// Такой ячейки нет (например, рюкзак не надет или хранилище не открыто).
    NoSlot,
    /// В ячейке, откуда берём, пусто.
    Empty,
    /// Из ячейки в неё же.
    SameSlot,
    /// Столько штук там нет, или поменять местами можно только всю стопку.
    BadCount,
    /// Предмета нет в каталоге.
    UnknownItem,
    /// Эта вещь сюда не кладётся (не тот слот снаряжения, рюкзак в рюкзак).
    NotAllowed,
    /// Места нет.
    Full,
}

// ---------------------------------------------------------------- правила

/// Инвентарь игрока и открытое им хранилище (если открыто).
pub struct Bags<'a> {
    pub inv: &'a mut Inventory,
    pub container: Option<&'a mut Container>,
}

impl<'a> Bags<'a> {
    pub fn new(inv: &'a mut Inventory, container: Option<&'a mut Container>) -> Self {
        Self { inv, container }
    }

    /// Сколько ячеек в разделе.
    pub fn len(&self, section: Section) -> usize {
        match section {
            Section::Backpack => self.inv.backpack().len(),
            Section::Hotbar => HOTBAR_SLOTS,
            Section::Equipment => EquipSlot::ALL.len(),
            Section::Container => self.container.as_ref().map_or(0, |c| c.slots.len()),
        }
    }

    pub fn slot(&self, r: SlotRef) -> Result<&Slot, MoveError> {
        let i = r.index as usize;
        let slot = match r.section {
            Section::Backpack => self.inv.backpack().get(i),
            Section::Hotbar => self.inv.hotbar.get(i),
            Section::Equipment => self.inv.equipment.get(i),
            Section::Container => self.container.as_ref().and_then(|c| c.slots.get(i)),
        };
        slot.ok_or(MoveError::NoSlot)
    }

    fn slot_mut(&mut self, r: SlotRef) -> Result<&mut Slot, MoveError> {
        let i = r.index as usize;
        let slot = match r.section {
            Section::Backpack => self.inv.equipment[EquipSlot::Back.index()]
                .as_mut()
                .and_then(|b| b.cells.get_mut(i)),
            Section::Hotbar => self.inv.hotbar.get_mut(i),
            Section::Equipment => self.inv.equipment.get_mut(i),
            Section::Container => self.container.as_mut().and_then(|c| c.slots.get_mut(i)),
        };
        slot.ok_or(MoveError::NoSlot)
    }

    /// Можно ли положить эту вещь в эту ячейку (место не проверяется).
    pub fn accepts(r: SlotRef, def: &ItemDef) -> bool {
        match r.section {
            // Рюкзак в рюкзак не кладём: иначе вещи могли бы оказаться
            // внутри самих себя.
            Section::Backpack => def.cells == 0,
            Section::Equipment => EquipSlot::ALL
                .get(r.index as usize)
                .is_some_and(|&slot| def.equip == Some(slot)),
            Section::Hotbar | Section::Container => true,
        }
    }

    /// Переложить `count` штук из `from` в `to`.
    ///
    /// В пустую ячейку вещь кладётся (часть стопки отделяется). На такую же
    /// вещь докладывается до предела стопки. С другой вещью ячейки меняются
    /// местами, если перекладывается вся стопка и обе вещи подходят к новым
    /// местам. Возвращает, сколько штук переложено. При ошибке ничего не
    /// меняется.
    pub fn move_items(
        &mut self,
        catalog: &ItemCatalog,
        from: SlotRef,
        to: SlotRef,
        count: u16,
    ) -> Result<u16, MoveError> {
        if from == to {
            return Err(MoveError::SameSlot);
        }
        let src = self.slot(from)?.clone().ok_or(MoveError::Empty)?;
        let dst = self.slot(to)?.clone();
        if count == 0 || count > src.count {
            return Err(MoveError::BadCount);
        }
        let def = catalog.get(src.item).ok_or(MoveError::UnknownItem)?;

        let (new_src, new_dst, moved) = match dst {
            None => {
                if !Self::accepts(to, def) {
                    return Err(MoveError::NotAllowed);
                }
                if count == src.count {
                    (None, Some(src), count)
                } else {
                    let rest = ItemStack {
                        count: src.count - count,
                        ..src.clone()
                    };
                    (Some(rest), Some(ItemStack { count, ..src }), count)
                }
            }
            Some(d) if d.item == src.item && def.stack > 1 => {
                let n = count.min(def.stack.saturating_sub(d.count));
                if n == 0 {
                    return Err(MoveError::Full);
                }
                let left = src.count - n;
                let rest = (left > 0).then_some(ItemStack { count: left, ..src });
                (
                    rest,
                    Some(ItemStack {
                        count: d.count + n,
                        ..d
                    }),
                    n,
                )
            }
            Some(d) => {
                if count != src.count {
                    return Err(MoveError::BadCount);
                }
                let ddef = catalog.get(d.item).ok_or(MoveError::UnknownItem)?;
                if !Self::accepts(to, def) || !Self::accepts(from, ddef) {
                    return Err(MoveError::NotAllowed);
                }
                (Some(d), Some(src), count)
            }
        };

        // Рюкзак ни в рюкзак, ни из рюкзака на его же место попасть не может
        // (см. `accepts`), поэтому запись в одну ячейку не сдвигает другую.
        *self.slot_mut(from)? = new_src;
        *self.slot_mut(to)? = new_dst;
        Ok(moved)
    }

    /// Куда уходит вещь при быстром перекладывании (Shift + ЛКМ).
    fn quick_targets(&self, from: Section) -> Vec<Section> {
        match from {
            Section::Container => vec![Section::Backpack, Section::Hotbar],
            _ if self.container.is_some() => vec![Section::Container],
            Section::Backpack => vec![Section::Hotbar],
            Section::Hotbar => vec![Section::Backpack],
            Section::Equipment => vec![Section::Backpack, Section::Hotbar],
        }
    }

    /// Быстро переложить всю стопку в соседнюю область: из хранилища к себе,
    /// от себя в открытое хранилище, иначе между рюкзаком и быстрыми слотами.
    /// Сначала докладывается к таким же вещам, потом в пустые ячейки.
    /// Возвращает, сколько штук переложено (может быть меньше стопки).
    pub fn quick_move(&mut self, catalog: &ItemCatalog, from: SlotRef) -> Result<u16, MoveError> {
        let src = self.slot(from)?.clone().ok_or(MoveError::Empty)?;
        let def = catalog.get(src.item).ok_or(MoveError::UnknownItem)?;
        let targets = self.quick_targets(from.section);
        let mut left = src.count;

        for fill_empty in [false, true] {
            for &section in &targets {
                for i in 0..self.len(section) {
                    if left == 0 {
                        return Ok(src.count);
                    }
                    let to = SlotRef::new(section, i as u16);
                    let fits = match self.slot(to)? {
                        Some(d) => !fill_empty && d.item == src.item && def.stack > 1,
                        None => fill_empty && Self::accepts(to, def),
                    };
                    if fits && let Ok(n) = self.move_items(catalog, from, to, left) {
                        left -= n;
                    }
                }
            }
        }
        if left == src.count {
            Err(MoveError::Full)
        } else {
            Ok(src.count - left)
        }
    }

    /// «Взять всё» из открытого хранилища. Возвращает, сколько штук взято.
    pub fn take_all(&mut self, catalog: &ItemCatalog) -> Result<u16, MoveError> {
        let n = self.len(Section::Container);
        if self.container.is_none() {
            return Err(MoveError::NoSlot);
        }
        let mut taken = 0;
        for i in 0..n {
            let r = SlotRef::new(Section::Container, i as u16);
            if self.slot(r)?.is_some() {
                taken += self.quick_move(catalog, r).unwrap_or(0);
            }
        }
        Ok(taken)
    }

    /// Положить новые вещи игроку: сначала к таким же, потом в пустые ячейки,
    /// рюкзак раньше быстрых слотов. Возвращает, сколько не поместилось.
    pub fn add(
        &mut self,
        catalog: &ItemCatalog,
        item: ItemId,
        count: u16,
    ) -> Result<u16, MoveError> {
        let def = catalog.get(item).ok_or(MoveError::UnknownItem)?;
        let mut left = count;
        for fill_empty in [false, true] {
            for section in [Section::Backpack, Section::Hotbar] {
                for i in 0..self.len(section) {
                    if left == 0 {
                        return Ok(0);
                    }
                    let r = SlotRef::new(section, i as u16);
                    let accepts = Self::accepts(r, def);
                    let slot = self.slot_mut(r)?;
                    if let Some(d) = slot.as_mut() {
                        if !fill_empty && d.item == item && d.count < def.stack {
                            let n = left.min(def.stack - d.count);
                            d.count += n;
                            left -= n;
                        }
                    } else if fill_empty && accepts {
                        let n = left.min(def.stack);
                        *slot = Some(ItemStack::new(def, n));
                        left -= n;
                    }
                }
            }
        }
        Ok(left)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cat() -> ItemCatalog {
        ItemCatalog::builtin()
    }

    fn id(c: &ItemCatalog, key: &str) -> ItemId {
        c.by_key(key).unwrap().id
    }

    fn stack(c: &ItemCatalog, key: &str, n: u16) -> ItemStack {
        ItemStack::new(c.by_key(key).unwrap(), n)
    }

    /// Игрок с походным рюкзаком (30 ячеек).
    fn player(c: &ItemCatalog) -> Inventory {
        let mut inv = Inventory::default();
        inv.equipment[EquipSlot::Back.index()] = Some(stack(c, "backpack_hiking", 1));
        inv
    }

    const fn bp(i: u16) -> SlotRef {
        SlotRef::new(Section::Backpack, i)
    }
    const fn hb(i: u16) -> SlotRef {
        SlotRef::new(Section::Hotbar, i)
    }
    const fn eq(s: EquipSlot) -> SlotRef {
        SlotRef::new(Section::Equipment, s as u16)
    }
    const fn ct(i: u16) -> SlotRef {
        SlotRef::new(Section::Container, i)
    }

    fn count(b: &Bags, r: SlotRef) -> u16 {
        b.slot(r).unwrap().as_ref().map_or(0, |s| s.count)
    }

    #[test]
    fn builtin_catalog_loads() {
        let c = cat();
        assert!(c.iter().count() >= 10);
        assert_eq!(c.by_key("backpack_hiking").unwrap().cells, 30);
        assert_eq!(c.get(id(&c, "water")).unwrap().name, "Вода 0,5 л");
    }

    #[test]
    fn catalog_rejects_mistakes() {
        let dup = r#"[(id: 1, key: "a", name: "A"), (id: 1, key: "b", name: "B")]"#;
        assert!(ItemCatalog::from_ron(dup).is_err());
        let cells = r#"[(id: 1, key: "a", name: "A", cells: 5)]"#;
        assert!(ItemCatalog::from_ron(cells).is_err());
        let gear = r#"[(id: 1, key: "a", name: "A", stack: 5, equip: Some(Head))]"#;
        assert!(ItemCatalog::from_ron(gear).is_err());
    }

    #[test]
    fn add_fills_stacks_then_empty_cells() {
        let c = cat();
        let mut inv = player(&c);
        let mut b = Bags::new(&mut inv, None);
        assert_eq!(b.add(&c, id(&c, "bandage"), 7), Ok(0));
        assert_eq!(b.add(&c, id(&c, "bandage"), 7), Ok(0));
        assert_eq!(count(&b, bp(0)), 10);
        assert_eq!(count(&b, bp(1)), 4);
    }

    #[test]
    fn add_without_backpack_uses_hotbar_and_reports_leftover() {
        let c = cat();
        let mut inv = Inventory::default();
        let mut b = Bags::new(&mut inv, None);
        assert_eq!(b.len(Section::Backpack), 0);
        // 9 слотов по 5 банок = 45, остальное не влезает.
        assert_eq!(b.add(&c, id(&c, "canned_food"), 50), Ok(5));
        assert_eq!(count(&b, hb(8)), 5);
    }

    #[test]
    fn move_whole_and_split() {
        let c = cat();
        let mut inv = player(&c);
        let mut b = Bags::new(&mut inv, None);
        b.add(&c, id(&c, "nails"), 30).unwrap();
        assert_eq!(b.move_items(&c, bp(0), bp(5), 10), Ok(10));
        assert_eq!((count(&b, bp(0)), count(&b, bp(5))), (20, 10));
        assert_eq!(b.move_items(&c, bp(0), hb(0), 20), Ok(20));
        assert_eq!(b.slot(bp(0)), Ok(&None));
        assert_eq!(count(&b, hb(0)), 20);
    }

    #[test]
    fn merge_stops_at_stack_limit() {
        let c = cat();
        let mut inv = player(&c);
        inv.hotbar[0] = Some(stack(&c, "water", 4));
        inv.hotbar[1] = Some(stack(&c, "water", 3));
        let mut b = Bags::new(&mut inv, None);
        assert_eq!(b.move_items(&c, hb(1), hb(0), 3), Ok(1));
        assert_eq!((count(&b, hb(0)), count(&b, hb(1))), (5, 2));
        assert_eq!(b.move_items(&c, hb(1), hb(0), 2), Err(MoveError::Full));
    }

    #[test]
    fn different_items_swap_only_as_whole_stacks() {
        let c = cat();
        let mut inv = player(&c);
        inv.hotbar[0] = Some(stack(&c, "water", 4));
        inv.hotbar[1] = Some(stack(&c, "bandage", 2));
        let mut b = Bags::new(&mut inv, None);
        assert_eq!(b.move_items(&c, hb(0), hb(1), 2), Err(MoveError::BadCount));
        assert_eq!(b.move_items(&c, hb(0), hb(1), 4), Ok(4));
        assert_eq!(b.inv.hotbar[0].as_ref().unwrap().item, id(&c, "bandage"));
        assert_eq!(b.inv.hotbar[1].as_ref().unwrap().item, id(&c, "water"));
    }

    #[test]
    fn equipment_takes_only_matching_items() {
        let c = cat();
        let mut inv = player(&c);
        inv.hotbar[0] = Some(stack(&c, "boots", 1));
        inv.hotbar[1] = Some(stack(&c, "water", 1));
        let mut b = Bags::new(&mut inv, None);
        assert_eq!(
            b.move_items(&c, hb(0), eq(EquipSlot::Head), 1),
            Err(MoveError::NotAllowed)
        );
        assert_eq!(
            b.move_items(&c, hb(1), eq(EquipSlot::Feet), 1),
            Err(MoveError::NotAllowed)
        );
        assert_eq!(b.move_items(&c, hb(0), eq(EquipSlot::Feet), 1), Ok(1));
        // Воду на место ботинок не поменять: она не обувь.
        assert_eq!(
            b.move_items(&c, hb(1), eq(EquipSlot::Feet), 1),
            Err(MoveError::NotAllowed)
        );
    }

    #[test]
    fn backpack_carries_its_items() {
        let c = cat();
        let mut inv = player(&c);
        let mut b = Bags::new(&mut inv, None);
        b.add(&c, id(&c, "medkit"), 1).unwrap();
        // Снять рюкзак в быстрый слот: вещи уходят вместе с ним.
        assert_eq!(b.move_items(&c, eq(EquipSlot::Back), hb(0), 1), Ok(1));
        assert_eq!(b.len(Section::Backpack), 0);
        assert_eq!(b.slot(bp(0)), Err(MoveError::NoSlot));
        assert_eq!(
            b.inv.hotbar[0].as_ref().unwrap().cells[0]
                .as_ref()
                .unwrap()
                .item,
            id(&c, "medkit")
        );
        // Надеть обратно: вещи снова на месте.
        assert_eq!(b.move_items(&c, hb(0), eq(EquipSlot::Back), 1), Ok(1));
        assert_eq!(count(&b, bp(0)), 1);
    }

    #[test]
    fn backpack_never_goes_into_backpack() {
        let c = cat();
        let mut inv = player(&c);
        inv.hotbar[0] = Some(stack(&c, "backpack_small", 1));
        let mut b = Bags::new(&mut inv, None);
        assert_eq!(
            b.move_items(&c, hb(0), bp(0), 1),
            Err(MoveError::NotAllowed)
        );
        assert_eq!(
            b.move_items(&c, eq(EquipSlot::Back), bp(0), 1),
            Err(MoveError::NotAllowed)
        );
    }

    #[test]
    fn swapping_backpacks_keeps_both_contents() {
        let c = cat();
        let mut inv = player(&c);
        inv.hotbar[0] = Some(stack(&c, "backpack_small", 1));
        let mut b = Bags::new(&mut inv, None);
        b.add(&c, id(&c, "cloth"), 3).unwrap();
        assert_eq!(b.move_items(&c, hb(0), eq(EquipSlot::Back), 1), Ok(1));
        assert_eq!(b.len(Section::Backpack), 12);
        assert_eq!(b.slot(bp(0)), Ok(&None));
        let old = b.inv.hotbar[0].as_ref().unwrap();
        assert_eq!(old.item, id(&c, "backpack_hiking"));
        assert_eq!(old.cells[0].as_ref().unwrap().count, 3);
    }

    #[test]
    fn quick_move_between_backpack_and_hotbar() {
        let c = cat();
        let mut inv = player(&c);
        inv.hotbar[3] = Some(stack(&c, "bandage", 8));
        inv.equipment[EquipSlot::Back.index()]
            .as_mut()
            .unwrap()
            .cells[0] = Some(stack(&c, "bandage", 6));
        let mut b = Bags::new(&mut inv, None);
        // 6 из рюкзака: 2 докладываются к 8 в быстром слоте, 4 идут в пустой.
        assert_eq!(b.quick_move(&c, bp(0)), Ok(6));
        assert_eq!(count(&b, hb(3)), 10);
        assert_eq!(count(&b, hb(0)), 4);
        assert_eq!(b.slot(bp(0)), Ok(&None));
    }

    #[test]
    fn quick_move_with_open_container() {
        let c = cat();
        let mut inv = player(&c);
        let mut shelf = Container::new(4);
        shelf.slots[2] = Some(stack(&c, "water", 2));
        let mut b = Bags::new(&mut inv, Some(&mut shelf));
        b.add(&c, id(&c, "water"), 1).unwrap();
        // От себя: к такой же вещи в шкафу.
        assert_eq!(b.quick_move(&c, bp(0)), Ok(1));
        assert_eq!(count(&b, ct(2)), 3);
        // Из шкафа: к себе в рюкзак.
        assert_eq!(b.quick_move(&c, ct(2)), Ok(3));
        assert_eq!(count(&b, bp(0)), 3);
    }

    #[test]
    fn take_all_stops_when_full() {
        let c = cat();
        let mut inv = Inventory::default(); // без рюкзака: только 9 слотов
        let mut shelf = Container::new(12);
        for i in 0..12 {
            shelf.slots[i] = Some(stack(&c, "medkit", 1));
        }
        let mut b = Bags::new(&mut inv, Some(&mut shelf));
        assert_eq!(b.take_all(&c), Ok(9));
        assert_eq!(
            b.container.as_ref().unwrap().slots.iter().flatten().count(),
            3
        );
    }

    #[test]
    fn missing_slots_and_bad_requests_change_nothing() {
        let c = cat();
        let mut inv = player(&c);
        inv.hotbar[0] = Some(stack(&c, "water", 2));
        let before = inv.clone();
        let mut b = Bags::new(&mut inv, None);
        assert_eq!(b.move_items(&c, hb(0), ct(0), 1), Err(MoveError::NoSlot));
        assert_eq!(b.move_items(&c, hb(0), bp(30), 1), Err(MoveError::NoSlot));
        assert_eq!(b.move_items(&c, hb(0), hb(0), 1), Err(MoveError::SameSlot));
        assert_eq!(b.move_items(&c, hb(0), hb(1), 3), Err(MoveError::BadCount));
        assert_eq!(b.move_items(&c, hb(0), hb(1), 0), Err(MoveError::BadCount));
        assert_eq!(b.move_items(&c, hb(1), hb(2), 1), Err(MoveError::Empty));
        assert_eq!(*b.inv, before);
    }

    #[test]
    fn hotbar_selection() {
        let c = cat();
        let mut inv = player(&c);
        inv.hotbar[4] = Some(stack(&c, "flashlight", 1));
        assert!(inv.select(4));
        assert!(!inv.select(9));
        assert_eq!(inv.in_hands().unwrap().item, id(&c, "flashlight"));
    }

    #[test]
    fn inventory_survives_save_and_load() {
        let c = cat();
        let mut inv = player(&c);
        Bags::new(&mut inv, None)
            .add(&c, id(&c, "ammo_9mm"), 24)
            .unwrap();
        inv.equipment[EquipSlot::Head.index()] = Some(stack(&c, "cap", 1));
        let text = ron::to_string(&inv).unwrap();
        let back: Inventory = ron::from_str(&text).unwrap();
        assert_eq!(back, inv);
    }

    #[test]
    fn take_ammo_from_backpack_first() {
        let c = cat();
        let ammo = id(&c, "ammo_9mm");
        let mut inv = player(&c);
        inv.hotbar[0] = Some(stack(&c, "ammo_9mm", 10));
        inv.equipment[EquipSlot::Back.index()]
            .as_mut()
            .unwrap()
            .cells[3] = Some(stack(&c, "ammo_9mm", 6));
        assert_eq!(inv.count_item(ammo), 16);
        assert_eq!(inv.take_item(ammo, 8), 8);
        // Рюкзак опустел первым, остальное из быстрого слота.
        assert!(inv.backpack()[3].is_none());
        assert_eq!(inv.hotbar[0].as_ref().unwrap().count, 8);
        assert_eq!(inv.take_item(ammo, 20), 8);
        assert_eq!(inv.count_item(ammo), 0);
        assert!(inv.hotbar[0].is_none());
    }

    #[test]
    fn pistol_is_a_gun() {
        let c = cat();
        let pistol = c.by_key("pistol_01").unwrap();
        let gun = pistol.gun.as_ref().unwrap();
        assert_eq!(pistol.stack, 1);
        assert!(c.by_key(&gun.ammo).is_some());
        // Старое сохранение без поля `loaded` читается, патронов 0.
        let old = format!("(item: {}, count: 1, cells: [])", pistol.id);
        let s: ItemStack = ron::from_str(&old).unwrap();
        assert_eq!(s.loaded, 0);
    }
}
