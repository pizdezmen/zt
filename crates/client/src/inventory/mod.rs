//! Экран инвентаря (Tab, клавиша меняется в настройках).
//!
//! Три области слева направо: 1 сторонний инвентарь (хранилище, торговец,
//! механизм), 2 снаряжение, модель персонажа и 9 быстрых слотов,
//! 3 рюкзак. Область 1 пока не рисуется (хранилищ в мире ещё нет), её место
//! остаётся пустым, чтобы области 2 и 3 не прыгали.
//!
//! Экран только показывает то, что прислал сервер ([`MyInventory`]), и
//! просит сервер переложить вещь ([`InventoryRequest`]). Сам ничего не
//! меняет: решает сервер.
//!
//! Пока экран открыт, игра идёт: персонаж ходит, но камера не крутится,
//! курсор свободен, удары и прочие действия не срабатывают.
//!
//! Мышь: ЛКМ перетащить стопку, ПКМ перетащить половину стопки,
//! Shift + ЛКМ быстро переложить (рюкзак ↔ быстрые слоты).
//! F10: выдать пробные вещи, пока в игре нет лута.
//!
//! Во время игры быстрые слоты видны внизу экрана ([`hotbar`]).

mod hotbar;
mod screen;

use bevy::prelude::*;
use bevy::ui::RelativeCursorPosition;
use lightyear::prelude::{Client, MessageSender};
use shared::inventory::{EquipSlot, Inventory, ItemStack, Section, SlotRef};
use shared::inventory_net::{InventoryChannel, InventoryRequest, MyInventory};

use crate::net::GameState;
use crate::settings::{Control, Settings};
use crate::ui::Screen;

/// Клавиша пробного набора вещей (как F6–F9 у зомби, в настройки не выносим).
const GIVE_TEST_ITEMS_KEY: KeyCode = KeyCode::F10;

/// Открыт ли экран инвентаря.
#[derive(Resource, Default, Debug, PartialEq, Eq)]
pub struct InventoryOpen(pub bool);

/// Что сейчас тащим мышью: откуда и сколько штук.
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq, Eq)]
struct Drag(Option<(SlotRef, u16)>);

/// Ячейка на экране.
#[derive(Component, Clone, Copy)]
struct SlotNode(SlotRef);

pub struct InventoryUiPlugin;

impl Plugin for InventoryUiPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<InventoryOpen>()
            .init_resource::<Drag>()
            .add_systems(
                Update,
                (
                    close_outside_game,
                    toggle,
                    give_test_items,
                    select_slot,
                    mouse,
                    screen::rebuild.run_if(screen::needs_rebuild),
                    screen::move_ghost,
                    hotbar::rebuild.run_if(hotbar::needs_rebuild),
                )
                    .chain(),
            );
    }
}

/// Меню открыто или игра закончилась: экран закрывается.
fn close_outside_game(
    screen: Res<Screen>,
    state: Res<State<GameState>>,
    mut open: ResMut<InventoryOpen>,
    mut drag: ResMut<Drag>,
) {
    let in_game = *screen == Screen::None && *state.get() == GameState::InGame;
    if !in_game && open.0 {
        open.0 = false;
    }
    if !open.0 && drag.0.is_some() {
        drag.0 = None;
    }
}

fn toggle(
    keys: Res<ButtonInput<KeyCode>>,
    mouse: Res<ButtonInput<MouseButton>>,
    settings: Res<Settings>,
    screen: Res<Screen>,
    state: Res<State<GameState>>,
    mut open: ResMut<InventoryOpen>,
    mut dev_menu: ResMut<crate::dev_menu::DevMenuOpen>,
) {
    let in_game = *screen == Screen::None && *state.get() == GameState::InGame;
    if in_game && settings.bindings.just_pressed(Control::Inventory, &keys, &mouse) {
        open.0 = !open.0;
        // Два окна сразу не открываем.
        if open.0 && dev_menu.0 {
            dev_menu.0 = false;
        }
    }
}

fn give_test_items(
    keys: Res<ButtonInput<KeyCode>>,
    screen: Res<Screen>,
    state: Res<State<GameState>>,
    mut senders: Query<&mut MessageSender<InventoryRequest>, With<Client>>,
) {
    if keys.just_pressed(GIVE_TEST_ITEMS_KEY)
        && *screen == Screen::None
        && *state.get() == GameState::InGame
    {
        send(&mut senders, InventoryRequest::GiveTestItems);
    }
}

/// Клавиши 1–9: выбрать быстрый слот (то, что в нём, берётся в руки).
fn select_slot(
    keys: Res<ButtonInput<KeyCode>>,
    mouse: Res<ButtonInput<MouseButton>>,
    settings: Res<Settings>,
    screen: Res<Screen>,
    state: Res<State<GameState>>,
    mine: Res<MyInventory>,
    mut senders: Query<&mut MessageSender<InventoryRequest>, With<Client>>,
) {
    if *screen != Screen::None || *state.get() != GameState::InGame {
        return;
    }
    let pressed = Control::SLOTS.iter().position(|&c| settings.bindings.just_pressed(c, &keys, &mouse));
    if let Some(index) = pressed
        && mine.0.as_ref().is_none_or(|inv| inv.selected as usize != index)
    {
        send(&mut senders, InventoryRequest::Select(index as u8));
    }
}

fn send(senders: &mut Query<&mut MessageSender<InventoryRequest>, With<Client>>, request: InventoryRequest) {
    for mut sender in senders {
        sender.send::<InventoryChannel>(request);
    }
}

/// Что лежит в ячейке (по последнему инвентарю от сервера).
fn stack_at(inv: &Inventory, r: SlotRef) -> Option<&ItemStack> {
    let i = r.index as usize;
    match r.section {
        Section::Backpack => inv.backpack().get(i)?.as_ref(),
        Section::Hotbar => inv.hotbar.get(i)?.as_ref(),
        Section::Equipment => inv.equipment.get(i)?.as_ref(),
        Section::Container => None,
    }
}

/// Перетаскивание и быстрое перекладывание.
fn mouse(
    open: Res<InventoryOpen>,
    buttons: Res<ButtonInput<MouseButton>>,
    keys: Res<ButtonInput<KeyCode>>,
    mine: Res<MyInventory>,
    slots: Query<(&SlotNode, &RelativeCursorPosition)>,
    mut drag: ResMut<Drag>,
    mut senders: Query<&mut MessageSender<InventoryRequest>, With<Client>>,
) {
    if !open.0 {
        return;
    }
    let Some(inv) = &mine.0 else { return };
    let under_cursor = || slots.iter().find(|(_, c)| c.cursor_over()).map(|(s, _)| s.0);

    let left = buttons.just_pressed(MouseButton::Left);
    let right = buttons.just_pressed(MouseButton::Right);
    if drag.0.is_none()
        && (left || right)
        && let Some(from) = under_cursor()
        && let Some(stack) = stack_at(inv, from)
    {
        let shift = keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]);
        if left && shift {
            send(&mut senders, InventoryRequest::QuickMove { from });
        } else if left {
            drag.0 = Some((from, stack.count));
        } else if stack.count > 1 {
            drag.0 = Some((from, stack.count / 2));
        } else {
            drag.0 = Some((from, 1));
        }
        return;
    }

    let released = buttons.just_released(MouseButton::Left) || buttons.just_released(MouseButton::Right);
    if released && let Some((from, count)) = drag.0 {
        drag.0 = None;
        if let Some(to) = under_cursor()
            && to != from
        {
            send(&mut senders, InventoryRequest::Move { from, to, count });
        }
    }
}

/// Подписи слотов снаряжения: слева и справа от модели, как в макете.
const LEFT_SLOTS: [EquipSlot; 4] = [EquipSlot::Head, EquipSlot::Face, EquipSlot::Body, EquipSlot::Hands];
const RIGHT_SLOTS: [EquipSlot; 4] = [EquipSlot::Vest, EquipSlot::Back, EquipSlot::Legs, EquipSlot::Feet];
