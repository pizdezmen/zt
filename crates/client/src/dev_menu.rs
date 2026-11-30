//! Меню разработчика (F1, клавиша меняется в настройках): выдать себе любую
//! вещь, поставить зомби или машину перед собой.
//!
//! Списки меню строятся сами из того, что есть в игре:
//! - вещи из каталога предметов ([`ItemCatalog`], `assets/items.ron`),
//!   по группам: оружие, снаряжение, остальное;
//! - зомби из моделей в `zombies.glb` (по одной кнопке на модель);
//! - машина (вид машины пока один).
//!
//! Новая вещь в `items.ron` или новая модель в `zombies.glb` появляются в
//! меню сами, без правок этого файла.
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

use crate::net::GameState;
use crate::settings::{Control, Settings};
use crate::ui::{ButtonColors, Screen, UiFont};
use crate::zombie::ZombieAssets;

/// Сколько штук выдавать или ставить за один клик, на выбор.
const COUNTS: [u16; 4] = [1, 10, 100, 1000];

const DIM_BG: Color = Color::srgba(0.0, 0.0, 0.0, 0.35);
const PANEL: Color = Color::srgba(0.05, 0.06, 0.08, 0.92);
const PANEL_LINE: Color = Color::srgba(1.0, 1.0, 1.0, 0.09);
const BUTTON: Color = Color::srgb(0.17, 0.19, 0.23);
const TEXT: Color = Color::srgb(0.92, 0.93, 0.95);
const DIM: Color = Color::srgb(0.55, 0.58, 0.63);

/// Открыто ли меню разработчика.
#[derive(Resource, Default, Debug, PartialEq, Eq)]
pub struct DevMenuOpen(pub bool);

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
    Vehicle,
}

#[derive(Component)]
struct DevRoot;

pub struct DevMenuPlugin;

impl Plugin for DevMenuPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<DevMenuOpen>()
            .init_resource::<CountChoice>()
            .add_systems(
                Update,
                (close_outside_game, toggle, press, rebuild.run_if(needs_rebuild)).chain(),
            );
    }
}

fn in_game(screen: &Screen, state: &State<GameState>) -> bool {
    *screen == Screen::None && *state.get() == GameState::InGame
}

/// Меню паузы открыто или игра закончилась: меню разработчика закрывается.
fn close_outside_game(screen: Res<Screen>, state: Res<State<GameState>>, mut open: ResMut<DevMenuOpen>) {
    if !in_game(&screen, &state) && open.0 {
        open.0 = false;
    }
}

fn toggle(
    keys: Res<ButtonInput<KeyCode>>,
    mouse: Res<ButtonInput<MouseButton>>,
    settings: Res<Settings>,
    screen: Res<Screen>,
    state: Res<State<GameState>>,
    mut open: ResMut<DevMenuOpen>,
    mut inventory: ResMut<crate::inventory::InventoryOpen>,
) {
    if in_game(&screen, &state) && settings.bindings.just_pressed(Control::DevMenu, &keys, &mouse) {
        open.0 = !open.0;
        // Два окна сразу не открываем.
        if open.0 && inventory.0 {
            inventory.0 = false;
        }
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
            DevButton::Vehicle => DevRequest::SpawnVehicle,
        };
        info!("Меню разработчика: {request:?}");
        for mut sender in &mut senders {
            sender.send::<DevChannel>(request);
        }
    }
}

fn needs_rebuild(
    open: Res<DevMenuOpen>,
    choice: Res<CountChoice>,
    zombies: Option<Res<ZombieAssets>>,
    settings: Res<Settings>,
) -> bool {
    open.is_changed()
        || (open.0 && (choice.is_changed() || settings.is_changed() || zombies.is_some_and(|z| z.is_added())))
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
    open: Res<DevMenuOpen>,
    choice: Res<CountChoice>,
    font: Res<UiFont>,
    catalog: Res<ItemCatalog>,
    zombies: Option<Res<ZombieAssets>>,
    settings: Res<Settings>,
) {
    for root in &roots {
        commands.entity(root).despawn();
    }
    if !open.0 {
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
                    button(list, font, "Машина", DevButton::Vehicle, false);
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
