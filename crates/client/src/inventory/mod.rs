//! Экран инвентаря (Tab, клавиша меняется в настройках).
//!
//! Три области слева направо: 1 сторонний инвентарь (хранилище, торговец,
//! механизм), 2 снаряжение, модель персонажа и 9 быстрых слотов,
//! 3 рюкзак. Область 1 видна, когда открыто хранилище в доме (E рядом с ним,
//! см. `crate::loot`), иначе её место пустое, чтобы области 2 и 3 не прыгали.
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
//! Пробные вещи (F10) выдаёт меню разработчика (`dev_menu.rs`).
//!
//! Во время игры быстрые слоты видны внизу экрана ([`hotbar`]).

mod hotbar;
mod screen;

use bevy::prelude::*;
use bevy::ui::RelativeCursorPosition;
use lightyear::prelude::{Client, MessageSender};
use shared::inventory::{Container, EquipSlot, Inventory, ItemStack, Section, SlotRef};
use lightyear::prelude::{MessageReceiver, MessageSystems};
use shared::inventory_net::{InventoryChannel, InventoryRequest, InventorySync};

use crate::focus::{Focus, Panel};
use crate::settings::{Control, Settings};

/// Что сейчас тащим мышью: откуда и сколько штук.
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq, Eq)]
struct Drag(Option<(SlotRef, u16)>);

/// Ячейка на экране.
#[derive(Component, Clone, Copy)]
struct SlotNode(SlotRef);

pub struct InventoryUiPlugin;

/// Свой инвентарь у клиента: последнее, что прислал сервер.
/// `None`, пока сервер ничего не прислал.
#[derive(Resource, Default, Debug)]
pub struct MyInventory(pub Option<Inventory>);

/// Запомнить свой инвентарь, присланный сервером.
fn receive_inventory(
    mut receivers: Query<&mut MessageReceiver<InventorySync>, With<Client>>,
    mut mine: ResMut<MyInventory>,
) {
    for mut receiver in &mut receivers {
        for InventorySync(inv) in receiver.receive() {
            mine.0 = Some(inv);
        }
    }
}

/// Игра остановлена: инвентаря прошлого мира больше нет.
fn forget_inventory(mut ended: MessageReader<crate::net::SessionEnded>, mut mine: ResMut<MyInventory>) {
    if ended.read().count() > 0 {
        *mine = MyInventory::default();
    }
}

impl Plugin for InventoryUiPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<MyInventory>()
            .add_systems(PreUpdate, (forget_inventory, receive_inventory).chain().after(MessageSystems::Receive))
            .init_resource::<Drag>()
            .add_systems(Startup, screen::spawn_hover_name)
            .add_systems(
                Update,
                (
                    drop_drag,
                    toggle,
                    select_slot,
                    mouse,
                    screen::rebuild.run_if(screen::needs_rebuild),
                    screen::move_ghost,
                    screen::hover_name,
                    hotbar::rebuild.run_if(hotbar::needs_rebuild),
                )
                    .chain(),
            );
    }
}

/// Экран закрыт (в том числе сам, при выходе в меню): тащить нечего.
fn drop_drag(panel: Res<Panel>, mut drag: ResMut<Drag>) {
    if *panel != Panel::Inventory && drag.0.is_some() {
        drag.0 = None;
    }
}

fn toggle(
    keys: Res<ButtonInput<KeyCode>>,
    mouse: Res<ButtonInput<MouseButton>>,
    settings: Res<Settings>,
    screen: Res<crate::ui::Screen>,
    state: Res<State<crate::net::GameState>>,
    mut panel: ResMut<Panel>,
) {
    if crate::focus::in_game(&screen, state.get())
        && settings.bindings.just_pressed(Control::Inventory, &keys, &mouse)
    {
        panel.toggle(Panel::Inventory);
    }
}

/// Клавиши 1–9: выбрать быстрый слот (то, что в нём, берётся в руки).
fn select_slot(
    keys: Res<ButtonInput<KeyCode>>,
    mouse: Res<ButtonInput<MouseButton>>,
    settings: Res<Settings>,
    focus: Focus,
    mine: Res<MyInventory>,
    mut senders: Query<&mut MessageSender<InventoryRequest>, With<Client>>,
) {
    if !focus.in_game() {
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
fn stack_at<'a>(inv: &'a Inventory, container: Option<&'a Container>, r: SlotRef) -> Option<&'a ItemStack> {
    let i = r.index as usize;
    match r.section {
        Section::Backpack => inv.backpack().get(i)?.as_ref(),
        Section::Hotbar => inv.hotbar.get(i)?.as_ref(),
        Section::Equipment => inv.equipment.get(i)?.as_ref(),
        Section::Container => container?.slots.get(i)?.as_ref(),
    }
}

/// Перетаскивание и быстрое перекладывание.
fn mouse(
    panel: Res<Panel>,
    buttons: Res<ButtonInput<MouseButton>>,
    keys: Res<ButtonInput<KeyCode>>,
    mine: Res<MyInventory>,
    open: Res<crate::loot::MyContainer>,
    slots: Query<(&SlotNode, &RelativeCursorPosition)>,
    mut drag: ResMut<Drag>,
    mut senders: Query<&mut MessageSender<InventoryRequest>, With<Client>>,
) {
    if *panel != Panel::Inventory {
        return;
    }
    let Some(inv) = &mine.0 else { return };
    let under_cursor = || slots.iter().find(|(_, c)| c.cursor_over()).map(|(s, _)| s.0);

    let left = buttons.just_pressed(MouseButton::Left);
    let right = buttons.just_pressed(MouseButton::Right);
    if drag.0.is_none()
        && (left || right)
        && let Some(from) = under_cursor()
        && let Some(stack) = stack_at(inv, open.contents(), from)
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
