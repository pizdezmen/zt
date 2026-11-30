//! Как выглядит экран инвентаря. Строится заново целиком, когда меняется
//! инвентарь, перетаскивание или экран открывают и закрывают.

use bevy::prelude::*;
use bevy::ui::RelativeCursorPosition;
use shared::inventory::{Container, EquipSlot, HOTBAR_SLOTS, Inventory, ItemCatalog, ItemStack, Section, SlotRef};
use shared::inventory_net::MyInventory;

use crate::focus::Panel;
use crate::item_icons::ItemIcons;

use super::{Drag, LEFT_SLOTS, RIGHT_SLOTS, SlotNode, stack_at};
use crate::ui::UiFont;

const DIM_BG: Color = Color::srgba(0.0, 0.0, 0.0, 0.35);
const PANEL: Color = Color::srgba(0.055, 0.067, 0.063, 0.9);
const PANEL_LINE: Color = Color::srgba(1.0, 1.0, 1.0, 0.09);
const CELL: Color = Color::srgba(1.0, 1.0, 1.0, 0.045);
const CELL_LINE: Color = Color::srgba(1.0, 1.0, 1.0, 0.08);
const ACCENT: Color = Color::srgb(0.79, 0.65, 0.29);
const ACCENT_DIM: Color = Color::srgba(0.79, 0.65, 0.29, 0.18);
const TEXT: Color = Color::srgb(0.89, 0.91, 0.88);
const DIM: Color = Color::srgb(0.6, 0.63, 0.59);
const FAINT: Color = Color::srgb(0.44, 0.47, 0.43);
/// Цвет плитки: снаряжение и всё остальное.
const GEAR: Color = Color::srgb(0.35, 0.30, 0.41);
const ITEM: Color = Color::srgb(0.30, 0.34, 0.30);

/// Ширина областей и размеры ячеек, px.
const AREA_SIDE: f32 = 392.0;
const AREA_MID: f32 = 396.0;
const GAP: f32 = 4.0;
const CELL_SIZE: f32 = 56.0;
const BACKPACK_COLUMNS: usize = 6;
const HOTBAR_SIZE: f32 = 68.0;
const HOTBAR_COLUMNS: usize = 5;
const GEAR_W: f32 = 86.0;
const GEAR_H: f32 = 80.0;

#[derive(Component)]
pub(super) struct InvRoot;

/// Всё, что удаляется при перестройке экрана.
type Built = Or<(With<InvRoot>, With<Ghost>)>;

/// Плитка вещи под курсором, пока её тащат.
#[derive(Component)]
pub(super) struct Ghost;

pub(super) fn needs_rebuild(
    panel: Res<Panel>,
    mine: Res<MyInventory>,
    open: Res<crate::loot::MyContainer>,
    drag: Res<Drag>,
) -> bool {
    panel.is_changed() || mine.is_changed() || open.is_changed() || drag.is_changed()
}

impl<'a> Ctx<'a> {
    fn container(&self) -> Option<&'a Container> {
        self.open.and_then(|o| o.1)
    }
}

struct Ctx<'a> {
    font: &'a UiFont,
    catalog: &'a ItemCatalog,
    inv: &'a Inventory,
    /// Открытое хранилище: название и содержимое (`None`, пока не пришло).
    open: Option<(&'a str, Option<&'a Container>)>,
    drag: Option<(SlotRef, u16)>,
    icons: &'a ItemIcons,
}

pub(super) fn rebuild(
    mut commands: Commands,
    roots: Query<Entity, Built>,
    panel: Res<Panel>,
    mine: Res<MyInventory>,
    open: Res<crate::loot::MyContainer>,
    drag: Res<Drag>,
    font: Res<UiFont>,
    catalog: Res<ItemCatalog>,
    icons: Res<ItemIcons>,
) {
    for root in &roots {
        commands.entity(root).despawn();
    }
    if *panel != Panel::Inventory {
        return;
    }
    let empty = Inventory::default();
    let ctx = Ctx {
        font: &font,
        catalog: &catalog,
        inv: mine.0.as_ref().unwrap_or(&empty),
        open: open.0.as_ref().map(|o| (o.name.as_str(), o.container.as_ref())),
        drag: drag.0,
        icons: &icons,
    };

    commands
        .spawn((
            InvRoot,
            Node {
                position_type: PositionType::Absolute,
                width: percent(100),
                height: percent(100),
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                row_gap: px(12),
                ..default()
            },
            BackgroundColor(DIM_BG),
            GlobalZIndex(5),
        ))
        .with_children(|root| {
            root.spawn(Node {
                flex_direction: FlexDirection::Row,
                column_gap: px(18),
                align_items: AlignItems::Stretch,
                ..default()
            })
            .with_children(|row| {
                // Область 1: открытое хранилище, иначе пустое место, чтобы
                // 2 и 3 стояли на своих местах.
                if ctx.open.is_some() {
                    container_area(row, &ctx);
                } else {
                    row.spawn(Node {
                        width: px(AREA_SIDE),
                        ..default()
                    });
                }
                equipment_area(row, &ctx);
                backpack_area(row, &ctx);
            });
            hints(root, &ctx);
        });

    if let Some((from, count)) = ctx.drag
        && let Some(stack) = stack_at(ctx.inv, ctx.container(), from)
    {
        let ghost = ItemStack {
            count,
            ..stack.clone()
        };
        commands
            .spawn((
                Ghost,
                Node {
                    position_type: PositionType::Absolute,
                    width: px(CELL_SIZE),
                    height: px(CELL_SIZE),
                    ..default()
                },
                GlobalZIndex(6),
                Visibility::Hidden,
            ))
            .with_children(|g| tile(g, &ctx, &ghost, 1.0));
    }
}

/// Плитка под курсором.
pub(super) fn move_ghost(window: Single<&Window>, mut ghost: Query<(&mut Node, &mut Visibility), With<Ghost>>) {
    let Some(cursor) = window.cursor_position() else { return };
    for (mut node, mut visibility) in &mut ghost {
        node.left = px(cursor.x - CELL_SIZE / 2.0);
        node.top = px(cursor.y - CELL_SIZE / 2.0);
        *visibility = Visibility::Inherited;
    }
}

fn panel<'a>(parent: &'a mut ChildSpawnerCommands, width: f32) -> EntityCommands<'a> {
    parent.spawn((
        Node {
            width: px(width),
            flex_direction: FlexDirection::Column,
            row_gap: px(10),
            padding: UiRect::axes(px(16), px(14)),
            border: UiRect::all(px(1)),
            border_radius: BorderRadius::all(px(6)),
            ..default()
        },
        BackgroundColor(PANEL),
        BorderColor::all(PANEL_LINE),
    ))
}

fn header(parent: &mut ChildSpawnerCommands, ctx: &Ctx, number: u8, title: &str, sub: &str) {
    parent
        .spawn(Node {
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            column_gap: px(10),
            ..default()
        })
        .with_children(|h| {
            h.spawn((
                Node {
                    width: px(22),
                    height: px(22),
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::Center,
                    border_radius: BorderRadius::all(px(11)),
                    ..default()
                },
                BackgroundColor(ACCENT_DIM),
            ))
            .with_children(|n| {
                n.spawn((Text::new(number.to_string()), ctx.font.bold(12.0), TextColor(ACCENT)));
            });
            h.spawn((Text::new(title), ctx.font.bold(16.0), TextColor(TEXT)));
            h.spawn((
                Text::new(sub),
                ctx.font.text(12.0),
                TextColor(DIM),
                Node {
                    margin: UiRect::left(Val::Auto),
                    ..default()
                },
            ));
        });
}

fn section_label(parent: &mut ChildSpawnerCommands, ctx: &Ctx, text: &str) {
    parent.spawn((Text::new(text.to_uppercase()), ctx.font.text(11.0), TextColor(DIM)));
}

/// Вещь в ячейке: название и число штук.
fn tile(parent: &mut ChildSpawnerCommands, ctx: &Ctx, stack: &ItemStack, alpha: f32) {
    let def = ctx.catalog.get(stack.item);
    let name = def.map_or("?", |d| d.name.as_str());
    let color = if def.is_some_and(|d| d.equip.is_some()) { GEAR } else { ITEM };
    parent
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                left: px(0),
                right: px(0),
                top: px(0),
                bottom: px(0),
                flex_direction: FlexDirection::Column,
                justify_content: JustifyContent::SpaceBetween,
                padding: UiRect::axes(px(5), px(4)),
                border_radius: BorderRadius::all(px(3)),
                ..default()
            },
            BackgroundColor(color.with_alpha(alpha)),
        ))
        .with_children(|t| {
            match ctx.icons.get(stack.item) {
                Some(icon) => {
                    t.spawn((
                        ImageNode::new(icon).with_color(Color::WHITE.with_alpha(alpha)),
                        Node {
                            position_type: PositionType::Absolute,
                            left: px(3),
                            right: px(3),
                            top: px(3),
                            bottom: px(3),
                            ..default()
                        },
                    ));
                    // Название видно в подсказке под курсором.
                    t.spawn(Node::default());
                }
                None => {
                    t.spawn((Text::new(name), ctx.font.text(11.0), TextColor(TEXT.with_alpha(alpha))));
                }
            }
            if stack.count > 1 {
                t.spawn((
                    Text::new(stack.count.to_string()),
                    ctx.font.bold(12.0),
                    TextColor(TEXT.with_alpha(alpha)),
                    TextShadow::default(),
                    Node {
                        align_self: AlignSelf::FlexEnd,
                        ..default()
                    },
                ));
            }
        });
}

/// Ячейка. `caption`: подпись слота снаряжения (видна, когда слот пуст).
fn slot(parent: &mut ChildSpawnerCommands, ctx: &Ctx, r: SlotRef, w: f32, h: f32, caption: Option<&str>) {
    let stack = stack_at(ctx.inv, ctx.container(), r);
    let dragged = ctx.drag.is_some_and(|(from, _)| from == r);
    parent
        .spawn((
            SlotNode(r),
            RelativeCursorPosition::default(),
            Node {
                width: px(w),
                height: px(h),
                flex_shrink: 0.0,
                flex_direction: FlexDirection::Column,
                justify_content: JustifyContent::SpaceBetween,
                padding: UiRect::axes(px(6), px(5)),
                border: UiRect::all(px(1)),
                border_radius: BorderRadius::all(px(4)),
                ..default()
            },
            BackgroundColor(CELL),
            BorderColor::all(CELL_LINE),
        ))
        .with_children(|s| {
            if let Some(caption) = caption {
                s.spawn((Text::new(caption.to_uppercase()), ctx.font.text(9.5), TextColor(FAINT)));
            }
            if let Some(stack) = stack {
                tile(s, ctx, stack, if dragged { 0.35 } else { 1.0 });
            }
        });
}

fn equipment_column(parent: &mut ChildSpawnerCommands, ctx: &Ctx, slots: &[EquipSlot]) {
    parent
        .spawn(Node {
            flex_direction: FlexDirection::Column,
            row_gap: px(10),
            ..default()
        })
        .with_children(|col| {
            for &s in slots {
                let r = SlotRef::new(Section::Equipment, s.index() as u16);
                slot(col, ctx, r, GEAR_W, GEAR_H, Some(s.label()));
            }
        });
}

/// Область 2: снаряжение по бокам от модели и 9 быстрых слотов под ней.
fn equipment_area(parent: &mut ChildSpawnerCommands, ctx: &Ctx) {
    panel(parent, AREA_MID).with_children(|p| {
        header(p, ctx, 2, "Снаряжение", "");
        p.spawn(Node {
            flex_direction: FlexDirection::Row,
            justify_content: JustifyContent::SpaceBetween,
            ..default()
        })
        .with_children(|row| {
            equipment_column(row, ctx, &LEFT_SLOTS);
            // Здесь будет модель персонажа (следующий шаг).
            row.spawn(Node {
                flex_grow: 1.0,
                ..default()
            });
            equipment_column(row, ctx, &RIGHT_SLOTS);
        });
        section_label(p, ctx, "Быстрые слоты 1–9");
        grid(p, HOTBAR_COLUMNS, HOTBAR_SIZE, |g| {
            for i in 0..HOTBAR_SLOTS {
                let r = SlotRef::new(Section::Hotbar, i as u16);
                hotbar_slot(g, ctx, r, i == ctx.inv.selected as usize);
            }
        });
    });
}

fn hotbar_slot(parent: &mut ChildSpawnerCommands, ctx: &Ctx, r: SlotRef, selected: bool) {
    parent
        .spawn(Node {
            width: px(HOTBAR_SIZE),
            height: px(HOTBAR_SIZE),
            ..default()
        })
        .with_children(|wrap| {
            slot(wrap, ctx, r, HOTBAR_SIZE, HOTBAR_SIZE, None);
            // Номер клавиши в углу, выбранный слот подсвечен.
            wrap.spawn((
                Text::new((r.index + 1).to_string()),
                ctx.font.bold(10.0),
                TextColor(if selected { ACCENT } else { DIM }),
                Node {
                    position_type: PositionType::Absolute,
                    left: px(4),
                    bottom: px(2),
                    ..default()
                },
            ));
        });
}

/// Сетка ячеек по `columns` в ряд.
fn grid(parent: &mut ChildSpawnerCommands, columns: usize, size: f32, fill: impl FnOnce(&mut ChildSpawnerCommands)) {
    parent
        .spawn(Node {
            width: px(columns as f32 * size + (columns - 1) as f32 * GAP),
            flex_direction: FlexDirection::Row,
            flex_wrap: FlexWrap::Wrap,
            column_gap: px(GAP),
            row_gap: px(GAP),
            ..default()
        })
        .with_children(fill);
}

/// Область 1: ячейки открытого хранилища.
fn container_area(parent: &mut ChildSpawnerCommands, ctx: &Ctx) {
    let Some((name, contents)) = ctx.open else { return };
    panel(parent, AREA_SIDE).with_children(|p| {
        let sub = contents.map_or(String::new(), |c| format!("{} ячеек", c.slots.len()));
        header(p, ctx, 1, name, &sub);
        let Some(c) = contents else {
            p.spawn((Text::new("Открываю…"), ctx.font.text(13.0), TextColor(DIM)));
            return;
        };
        grid(p, BACKPACK_COLUMNS, CELL_SIZE, |g| {
            for i in 0..c.slots.len() {
                slot(g, ctx, SlotRef::new(Section::Container, i as u16), CELL_SIZE, CELL_SIZE, None);
            }
        });
    });
}

/// Область 3: ячейки надетого рюкзака.
fn backpack_area(parent: &mut ChildSpawnerCommands, ctx: &Ctx) {
    panel(parent, AREA_SIDE).with_children(|p| {
        let cells = ctx.inv.backpack().len();
        let sub = if cells > 0 { format!("{cells} ячеек") } else { String::new() };
        header(p, ctx, 3, "Рюкзак", &sub);
        if cells == 0 {
            p.spawn((
                Text::new("Рюкзака нет. Наденьте его в слот «Рюкзак»."),
                ctx.font.text(13.0),
                TextColor(DIM),
            ));
            return;
        }
        grid(p, BACKPACK_COLUMNS, CELL_SIZE, |g| {
            for i in 0..cells {
                slot(g, ctx, SlotRef::new(Section::Backpack, i as u16), CELL_SIZE, CELL_SIZE, None);
            }
        });
    });
}

fn hints(parent: &mut ChildSpawnerCommands, ctx: &Ctx) {
    parent
        .spawn(Node {
            flex_direction: FlexDirection::Row,
            column_gap: px(22),
            ..default()
        })
        .with_children(|row| {
            for text in [
                "Tab: закрыть",
                "ЛКМ: перетащить",
                "ПКМ: перетащить половину",
                "Shift + ЛКМ: быстро переложить",
                "F10: пробные вещи",
            ] {
                row.spawn((Text::new(text), ctx.font.text(12.0), TextColor(DIM)));
            }
        });
}

/// Название вещи под курсором (в ячейках значки, а не надписи).
#[derive(Component)]
pub(super) struct HoverName;

pub(super) fn spawn_hover_name(mut commands: Commands, font: Res<UiFont>) {
    commands
        .spawn((
            HoverName,
            Node {
                position_type: PositionType::Absolute,
                padding: UiRect::axes(px(8), px(4)),
                border: UiRect::all(px(1)),
                border_radius: BorderRadius::all(px(4)),
                ..default()
            },
            BackgroundColor(PANEL),
            BorderColor::all(PANEL_LINE),
            GlobalZIndex(7),
            Visibility::Hidden,
        ))
        .with_child((Text::new(""), font.text(13.0), TextColor(TEXT)));
}

#[allow(clippy::too_many_arguments)]
pub(super) fn hover_name(
    window: Single<&Window>,
    panel: Res<Panel>,
    drag: Res<Drag>,
    mine: Res<MyInventory>,
    open: Res<crate::loot::MyContainer>,
    catalog: Res<ItemCatalog>,
    slots: Query<(&SlotNode, &RelativeCursorPosition)>,
    tip: Single<(&mut Node, &mut Visibility, &Children), With<HoverName>>,
    mut texts: Query<&mut Text>,
) {
    let (mut node, mut visibility, children) = tip.into_inner();
    let name = (*panel == Panel::Inventory && drag.0.is_none())
        .then(|| {
            let inv = mine.0.as_ref()?;
            let container = open.0.as_ref().and_then(|o| o.container.as_ref());
            let (slot, _) = slots.iter().find(|(_, c)| c.cursor_over())?;
            let stack = stack_at(inv, container, slot.0)?;
            Some(catalog.get(stack.item)?.name.clone())
        })
        .flatten();
    let (Some(name), Some(cursor)) = (name, window.cursor_position()) else {
        if *visibility != Visibility::Hidden {
            *visibility = Visibility::Hidden;
        }
        return;
    };
    node.left = px(cursor.x + 16.0);
    node.top = px(cursor.y + 18.0);
    *visibility = Visibility::Inherited;
    if let Some(&child) = children.first()
        && let Ok(mut text) = texts.get_mut(child)
        && text.0 != name
    {
        text.0 = name;
    }
}
