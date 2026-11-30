//! Быстрые слоты на экране во время игры: 9 ячеек внизу по центру, над ними
//! название вещи в руках. В ячейке значок вещи ([`crate::item_icons`]). Выбранный слот обведён. Ячейки такие же, как
//! в экране инвентаря; пока он открыт, здесь ничего не рисуется (там свои
//! быстрые слоты).
//!
//! Строится заново, когда сервер прислал новый инвентарь или поменялось,
//! нужно ли его показывать.

use bevy::prelude::*;
use shared::inventory::{HOTBAR_SLOTS, Inventory, ItemCatalog};
use shared::inventory_net::MyInventory;

use crate::focus::Focus;
use crate::item_icons::ItemIcons;
use crate::settings::Settings;
use crate::ui::UiFont;

const SIZE: f32 = 58.0;
const GAP: f32 = 5.0;
const PANEL: Color = Color::srgba(0.055, 0.067, 0.063, 0.72);
const LINE: Color = Color::srgba(1.0, 1.0, 1.0, 0.12);
const ACCENT: Color = Color::srgb(0.79, 0.65, 0.29);
const ACCENT_BG: Color = Color::srgba(0.79, 0.65, 0.29, 0.16);
const TEXT: Color = Color::srgb(0.89, 0.91, 0.88);
const DIM: Color = Color::srgb(0.6, 0.63, 0.59);
/// Плитка вещи: снаряжение и всё остальное (как в экране инвентаря).
const GEAR: Color = Color::srgba(0.35, 0.30, 0.41, 0.85);
const ITEM: Color = Color::srgba(0.30, 0.34, 0.30, 0.85);

#[derive(Component)]
pub(super) struct HotbarRoot;

/// Показывать ли слоты: в игре, без меню и без открытых окон (в экране
/// инвентаря свои слоты).
fn wanted(focus: &Focus, settings: &Settings) -> bool {
    focus.playing() && settings.show_hud
}

pub(super) fn needs_rebuild(
    mine: Res<MyInventory>,
    focus: Focus,
    settings: Res<Settings>,
    mut shown: Local<bool>,
) -> bool {
    let now = wanted(&focus, &settings);
    let changed = now != *shown || (now && mine.is_changed());
    *shown = now;
    changed
}

pub(super) fn rebuild(
    mut commands: Commands,
    roots: Query<Entity, With<HotbarRoot>>,
    mine: Res<MyInventory>,
    focus: Focus,
    settings: Res<Settings>,
    font: Res<UiFont>,
    catalog: Res<ItemCatalog>,
    icons: Res<ItemIcons>,
) {
    for root in &roots {
        commands.entity(root).despawn();
    }
    if !wanted(&focus, &settings) {
        return;
    }
    let Some(inv) = mine.0.as_ref() else { return };

    commands
        .spawn((
            HotbarRoot,
            Node {
                position_type: PositionType::Absolute,
                left: px(0),
                right: px(0),
                bottom: px(14),
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::Center,
                row_gap: px(6),
                ..default()
            },
        ))
        .with_children(|root| {
            let in_hands = inv.in_hands().and_then(|s| catalog.get(s.item));
            root.spawn((
                Text::new(in_hands.map_or(String::new(), |d| d.name.clone())),
                font.bold(15.0),
                TextColor(TEXT),
                TextShadow::default(),
            ));
            root.spawn(Node {
                flex_direction: FlexDirection::Row,
                column_gap: px(GAP),
                ..default()
            })
            .with_children(|row| {
                for i in 0..HOTBAR_SLOTS {
                    slot(row, &font, &catalog, &icons, inv, i);
                }
            });
        });
}

fn slot(parent: &mut ChildSpawnerCommands, font: &UiFont, catalog: &ItemCatalog, icons: &ItemIcons, inv: &Inventory, i: usize) {
    let selected = i == inv.selected as usize;
    parent
        .spawn((
            Node {
                width: px(SIZE),
                height: px(SIZE),
                border: UiRect::all(px(if selected { 2.0 } else { 1.0 })),
                border_radius: BorderRadius::all(px(5)),
                padding: UiRect::all(px(2)),
                ..default()
            },
            BackgroundColor(if selected { ACCENT_BG } else { PANEL }),
            BorderColor::all(if selected { ACCENT } else { LINE }),
        ))
        .with_children(|s| {
            if let Some(stack) = inv.hotbar[i].as_ref() {
                let def = catalog.get(stack.item);
                let name = def.map_or("?", |d| d.name.as_str());
                let color = if def.is_some_and(|d| d.equip.is_some()) { GEAR } else { ITEM };
                s.spawn((
                    Node {
                        width: percent(100),
                        height: percent(100),
                        flex_direction: FlexDirection::Column,
                        justify_content: JustifyContent::SpaceBetween,
                        padding: UiRect::axes(px(4), px(2)),
                        border_radius: BorderRadius::all(px(3)),
                        ..default()
                    },
                    BackgroundColor(color),
                ))
                .with_children(|t| {
                    match icons.get(stack.item) {
                        Some(icon) => {
                            t.spawn((
                                ImageNode::new(icon),
                                Node {
                                    position_type: PositionType::Absolute,
                                    left: px(3),
                                    right: px(3),
                                    top: px(3),
                                    bottom: px(3),
                                    ..default()
                                },
                            ));
                            t.spawn(Node::default());
                        }
                        None => {
                            t.spawn((Text::new(name), font.text(10.5), TextColor(TEXT)));
                        }
                    }
                    if stack.count > 1 {
                        t.spawn((
                            Text::new(stack.count.to_string()),
                            font.bold(12.0),
                            TextColor(TEXT),
                            TextShadow::default(),
                            Node {
                                align_self: AlignSelf::FlexEnd,
                                ..default()
                            },
                        ));
                    }
                });
            }
            // Номер клавиши в углу, как в экране инвентаря.
            s.spawn((
                Text::new((i + 1).to_string()),
                font.bold(10.0),
                TextColor(if selected { ACCENT } else { DIM }),
                Node {
                    position_type: PositionType::Absolute,
                    left: px(5),
                    bottom: px(2),
                    ..default()
                },
            ));
        });
}
