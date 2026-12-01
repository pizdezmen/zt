//! Меню разработчика (F1, клавиша меняется в настройках): выдать себе любую
//! вещь, поставить зомби или машину перед собой.
//!
//! Списки меню строятся сами из того, что есть в игре:
//! - вещи из каталога предметов ([`ItemCatalog`], `assets/items.ron`),
//!   по группам: оружие, снаряжение, остальное;
//! - зомби из моделей в `zombies.glb` (по одной кнопке на модель);
//! - машины: по кнопке на вид машины ([`VehicleKind::ALL`]);
//! - нагрузочная проверка: всего зомби на карте 1 000 … 50 000 (клавиши
//!   F6–F9) и пробный набор вещей (F10). Клавиши работают и с закрытым
//!   меню, но это те же просьбы к серверу, с той же проверкой.
//!
//! Новая вещь в `items.ron`, новая модель в `zombies.glb` или новый вид машины
//! появляются в меню сами, без правок этого файла.
//!
//! Меню только просит сервер ([`DevRequest`]), выполняет сервер. Сервер
//! слушает хозяина игры, а на выделенном сервере всех, только если тот
//! запущен с `--dev` (см. `shared::dev`).
//!
//! Пока меню открыто, игра идёт: курсор свободен, камера не крутится, как с
//! открытым инвентарём.

#![allow(deprecated)] // Interaction в Bevy 0.20 помечен устаревшим.

use bevy::prelude::*;
use lightyear::prelude::{Client, MessageSender};
use shared::dev::{DevChannel, DevRequest};
use shared::inventory::{ItemCatalog, ItemDef};
use shared::vehicle::VehicleKind;
use shared::zombie::SPAWN_COUNTS;

use crate::focus::{Focus, Panel, in_game};
use crate::net::GameState;
use crate::settings::{Control, Settings};
use crate::ui::{ButtonColors, Screen, UiFont};
use crate::zombie::ZombieAssets;

/// Клавиши нагрузочной проверки, по порядку [`SPAWN_COUNTS`], и пробного
/// набора (в настройки не выносим).
const ZOMBIE_TOTAL_KEYS: [KeyCode; 4] = [KeyCode::F6, KeyCode::F7, KeyCode::F8, KeyCode::F9];
const TEST_KIT_KEY: KeyCode = KeyCode::F10;

/// Сколько штук выдавать или ставить за один клик, на выбор.
const COUNTS: [u16; 4] = [1, 10, 100, 1000];

const DIM_BG: Color = Color::srgba(0.0, 0.0, 0.0, 0.35);
const PANEL: Color = Color::srgba(0.05, 0.06, 0.08, 0.92);
const PANEL_LINE: Color = Color::srgba(1.0, 1.0, 1.0, 0.09);
const BUTTON: Color = Color::srgb(0.17, 0.19, 0.23);
const TEXT: Color = Color::srgb(0.92, 0.93, 0.95);
const DIM: Color = Color::srgb(0.55, 0.58, 0.63);

/// Сколько штук за клик (номер в [`COUNTS`]).
#[derive(Resource, Default, Debug, PartialEq, Eq)]
struct CountChoice(usize);

/// Что делает кнопка меню.
#[derive(Component, Clone, Copy)]
enum DevButton {
    Count(usize),
    Item(shared::inventory::ItemId),
    /// Зомби с моделью (номер в `zombies.glb`), `None` = случайные.
    Zombie(Option<u8>),
    Vehicle(VehicleKind),
    /// Всего зомби на карте (нагрузочная проверка).
    ZombieTotal(u32),
    TestKit,
}

#[derive(Component)]
struct DevRoot;

pub struct DevMenuPlugin;

impl Plugin for DevMenuPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<CountChoice>()
            .add_systems(
                Update,
                (toggle, hotkeys, press, rebuild.run_if(needs_rebuild)).chain(),
            );
    }
}

fn toggle(
    keys: Res<ButtonInput<KeyCode>>,
    mouse: Res<ButtonInput<MouseButton>>,
    settings: Res<Settings>,
    screen: Res<Screen>,
    state: Res<State<GameState>>,
    mut panel: ResMut<Panel>,
) {
    if in_game(&screen, state.get()) && settings.bindings.just_pressed(Control::DevMenu, &keys, &mouse) {
        panel.toggle(Panel::DevMenu);
    }
}

fn send(senders: &mut Query<&mut MessageSender<DevRequest>, With<Client>>, request: DevRequest) {
    info!("Меню разработчика: {request:?}");
    for mut sender in senders.iter_mut() {
        sender.send::<DevChannel>(request);
    }
}

/// F6–F9 и F10 в игре, с открытым меню или без.
fn hotkeys(
    keys: Res<ButtonInput<KeyCode>>,
    focus: Focus,
    mut senders: Query<&mut MessageSender<DevRequest>, With<Client>>,
) {
    if !focus.in_game() {
        return;
    }
    for (key, count) in ZOMBIE_TOTAL_KEYS.iter().zip(SPAWN_COUNTS) {
        if keys.just_pressed(*key) {
            send(&mut senders, DevRequest::SetZombieCount { count });
        }
    }
    if keys.just_pressed(TEST_KIT_KEY) {
        send(&mut senders, DevRequest::GiveTestKit);
    }
}

fn press(
    buttons: Query<(&Interaction, &DevButton), Changed<Interaction>>,
    mut choice: ResMut<CountChoice>,
    mut senders: Query<&mut MessageSender<DevRequest>, With<Client>>,
) {
    let count = COUNTS[choice.0];
    for (interaction, button) in &buttons {
        if *interaction != Interaction::Pressed {
            continue;
        }
        let request = match *button {
            DevButton::Count(i) => {
                choice.0 = i;
                continue;
            }
            DevButton::Item(item) => DevRequest::GiveItem { item, count },
            DevButton::Zombie(variant) => DevRequest::SpawnZombies { variant, count },
            DevButton::Vehicle(kind) => DevRequest::SpawnVehicle { kind },
            DevButton::ZombieTotal(count) => DevRequest::SetZombieCount { count },
            DevButton::TestKit => DevRequest::GiveTestKit,
        };
        send(&mut senders, request);
    }
}

fn needs_rebuild(
    panel: Res<Panel>,
    choice: Res<CountChoice>,
    zombies: Option<Res<ZombieAssets>>,
    settings: Res<Settings>,
) -> bool {
    panel.is_changed()
        || (*panel == Panel::DevMenu && (choice.is_changed() || settings.is_changed() || zombies.is_some_and(|z| z.is_added())))
}

/// Группы вещей: по тому, что вещь умеет (из каталога).
fn group_of(def: &ItemDef) -> usize {
    if def.gun.is_some() {
        0
    } else if def.equip.is_some() {
        1
    } else {
        2
    }
}
const GROUPS: [&str; 3] = ["Оружие", "Снаряжение", "Остальное"];

fn rebuild(
    mut commands: Commands,
    roots: Query<Entity, With<DevRoot>>,
    panel: Res<Panel>,
    choice: Res<CountChoice>,
    font: Res<UiFont>,
    catalog: Res<ItemCatalog>,
    zombies: Option<Res<ZombieAssets>>,
    settings: Res<Settings>,
) {
    for root in &roots {
        commands.entity(root).despawn();
    }
    if *panel != Panel::DevMenu {
        return;
    }
    let font = &*font;
    let key = settings
        .bindings
        .get(Control::DevMenu)
        .into_iter()
        .flatten()
        .next()
        .map_or("—".to_string(), |b| b.label());
    commands
        .spawn((
            DevRoot,
            Node {
                position_type: PositionType::Absolute,
                width: percent(100),
                height: percent(100),
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                ..default()
            },
            BackgroundColor(DIM_BG),
            GlobalZIndex(5),
        ))
        .with_children(|root| {
            root.spawn((
                Node {
                    width: px(980),
                    max_width: percent(96),
                    max_height: percent(94),
                    flex_direction: FlexDirection::Column,
                    row_gap: px(10),
                    padding: UiRect::axes(px(18), px(14)),
                    border: UiRect::all(px(1)),
                    border_radius: BorderRadius::all(px(6)),
                    overflow: Overflow::clip(),
                    ..default()
                },
                BackgroundColor(PANEL),
                BorderColor::all(PANEL_LINE),
            ))
            .with_children(|panel| {
                // Заголовок и выбор числа.
                panel
                    .spawn(Node {
                        flex_direction: FlexDirection::Row,
                        align_items: AlignItems::Center,
                        column_gap: px(8),
                        ..default()
                    })
                    .with_children(|row| {
                        row.spawn((Text::new("Меню разработчика"), font.bold(20.0), TextColor(TEXT)));
                        row.spawn((
                            Text::new("Сколько за клик:"),
                            font.text(14.0),
                            TextColor(DIM),
                            Node {
                                margin: UiRect::left(Val::Auto),
                                ..default()
                            },
                        ));
                        for (i, n) in COUNTS.iter().enumerate() {
                            button(row, font, &n.to_string(), DevButton::Count(i), i == choice.0);
                        }
                    });

                // Вещи по группам.
                for (g, group) in GROUPS.iter().enumerate() {
                    let items: Vec<&ItemDef> = catalog.iter().filter(|d| group_of(d) == g).collect();
                    if items.is_empty() {
                        continue;
                    }
                    section(panel, font, group, |list| {
                        for def in items {
                            button(list, font, &def.name, DevButton::Item(def.id), false);
                        }
                    });
                }

                // Зомби: по кнопке на модель из zombies.glb.
                section(panel, font, "Зомби", |list| {
                    button(list, font, "Случайные", DevButton::Zombie(None), false);
                    match &zombies {
                        Some(z) => {
                            for (i, (name, _)) in z.scenes.iter().enumerate().take(256) {
                                button(list, font, &short_name(name), DevButton::Zombie(Some(i as u8)), false);
                            }
                        }
                        None => {
                            list.spawn((
                                Text::new("моделей нет (нет zombies.glb), зомби будут невидимы"),
                                font.text(13.0),
                                TextColor(DIM),
                            ));
                        }
                    }
                });

                section(panel, font, "Машины", |list| {
                    for kind in VehicleKind::ALL {
                        button(list, font, &kind.spec().name, DevButton::Vehicle(kind), false);
                    }
                });

                section(panel, font, "Проверка", |list| {
                    for (count, key) in SPAWN_COUNTS.iter().zip(["F6", "F7", "F8", "F9"]) {
                        let label = format!("Всего зомби {count} ({key})");
                        button(list, font, &label, DevButton::ZombieTotal(*count), false);
                    }
                    button(list, font, "Пробный набор (F10)", DevButton::TestKit, false);
                });

                panel.spawn((
                    Text::new(format!(
                        "{key}: закрыть. Вещи кладутся в инвентарь (что не влезло, пропадает), \
                         зомби и машина встают перед тобой. Работает в своей игре; \
                         на выделенном сервере только если он запущен с --dev."
                    )),
                    font.text(12.0),
                    TextColor(DIM),
                ));
            });
        });
}

/// Имя модели без общего начала: `Zombie_Police_Male_01` → `Police Male 01`.
fn short_name(name: &str) -> String {
    name.strip_prefix("Zombie_").unwrap_or(name).replace('_', " ")
}

fn section(
    parent: &mut ChildSpawnerCommands,
    font: &UiFont,
    title: &str,
    fill: impl FnOnce(&mut ChildSpawnerCommands),
) {
    parent.spawn((Text::new(title), font.bold(14.0), TextColor(DIM)));
    parent
        .spawn(Node {
            flex_direction: FlexDirection::Row,
            flex_wrap: FlexWrap::Wrap,
            column_gap: px(4),
            row_gap: px(4),
            ..default()
        })
        .with_children(fill);
}

fn button(parent: &mut ChildSpawnerCommands, font: &UiFont, text: &str, act: DevButton, active: bool) {
    let colors = if active { ButtonColors::ACTIVE } else { ButtonColors::PLAIN };
    parent
        .spawn((
            Interaction::default(),
            act,
            colors,
            BackgroundColor(if active { colors_normal_active() } else { BUTTON }),
            Node {
                height: px(26),
                padding: UiRect::horizontal(px(9)),
                align_items: AlignItems::Center,
                border_radius: BorderRadius::all(px(3)),
                ..default()
            },
        ))
        .with_children(|b| {
            b.spawn((Text::new(text), font.text(13.0), TextColor(TEXT)));
        });
}

/// Цвет выбранной кнопки (как [`ButtonColors::ACTIVE`]).
fn colors_normal_active() -> Color {
    Color::srgb(0.85, 0.55, 0.2)
}
