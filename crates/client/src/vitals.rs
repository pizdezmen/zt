//! Полосы игрока слева внизу (макет А, `hud/hud2-a.png`):
//! сверху здоровье ([`HealthRow`], строку туда ставит `health_bar`),
//! ниже выносливость с числом, под ней сытость и вода короткими полосами.
//!
//! Над панелью плашки травм (кровотечение, перелом), если они есть.
//!
//! Здесь же «использовать вещь»: с едой, водой, бинтом или аптечкой в руках
//! кнопка удара шлёт серверу [`Consume`] (нажатие ловит `input`, см.
//! [`ConsumePressed`]).

use bevy::asset::RenderAssetUsages;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use lightyear::prelude::*;
use shared::inventory::{ItemCatalog, ItemDef};
use crate::inventory::MyInventory;
use lightyear::prelude::{Client, MessageReceiver, MessageSystems};
use shared::inventory_net::InventoryChannel;
use shared::injuries::{Injuries, Injury};
use shared::needs::{Consume, NEEDS_MAX, NeedsStatus, Needs, STAMINA_MAX, Stamina, consumable, worth_using};
use shared::player_health::PlayerHealth;

use crate::focus::Focus;
use crate::player::LocalPlayer;
use crate::settings::Settings;
use crate::ui::UiFont;

const PANEL: Color = Color::srgba(0.055, 0.067, 0.063, 0.72);
const LINE: Color = Color::srgba(1.0, 1.0, 1.0, 0.12);
const TEXT: Color = Color::srgb(0.89, 0.91, 0.88);
const TRACK: Color = Color::srgba(0.0, 0.0, 0.0, 0.45);
pub const STAMINA_COLOR: Color = Color::srgb(0.84, 0.71, 0.24);
/// Выдохся: полоса тусклее, пока бежать нельзя.
const WINDED_COLOR: Color = Color::srgb(0.55, 0.47, 0.2);
pub const FOOD_COLOR: Color = Color::srgb(0.78, 0.53, 0.22);
pub const WATER_COLOR: Color = Color::srgb(0.29, 0.6, 0.86);
/// Плашки травм: рамка и значок.
const BLEEDING_COLOR: Color = Color::srgb(0.85, 0.25, 0.22);
const FRACTURE_COLOR: Color = Color::srgb(0.85, 0.8, 0.7);
/// Цвет полосы здоровья (её рисует `health_bar`).
pub const HEALTH_COLOR: Color = Color::srgb(0.78, 0.22, 0.2);

/// Длина длинной полосы (здоровье, выносливость) и коротких (еда, вода).
const LONG_BAR: f32 = 230.0;
const SHORT_BAR: f32 = 112.0;
const ICON: f32 = 20.0;

pub struct VitalsPlugin;

/// Свои сытость и вода: последнее, что прислал сервер.
#[derive(Resource, Default, Debug)]
pub struct MyNeeds(pub Option<NeedsStatus>);

/// Запомнить присланное сервером.
fn receive_needs(
    mut receivers: Query<&mut MessageReceiver<NeedsStatus>, With<Client>>,
    mut mine: ResMut<MyNeeds>,
) {
    for mut receiver in &mut receivers {
        for status in receiver.receive() {
            mine.0 = Some(status);
        }
    }
}

impl Plugin for VitalsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<MyNeeds>()
            .add_systems(PreUpdate, receive_needs.after(MessageSystems::Receive))
            .init_resource::<VitalIcons>()
            .add_systems(Startup, spawn_panel)
            .add_systems(Update, (send_consume, show_panel, update_bars, update_chips));
    }
}

/// Рамка всей панели.
#[derive(Component)]
struct VitalsPanel;

/// Место под строку здоровья, самая верхняя в панели: строку туда ставит
/// `health_bar` через [`bar_row`].
#[derive(Component)]
pub struct HealthRow;

/// Заполнение полосы: ширина в процентах.
#[derive(Component, Clone, Copy)]
enum Fill {
    Stamina,
    Food,
    Water,
}

#[derive(Component)]
struct StaminaNumber;

/// Белые значки, красятся цветом в `ImageNode`.
#[derive(Resource)]
pub struct VitalIcons {
    /// Для строки здоровья.
    pub heart: Handle<Image>,
    pub bolt: Handle<Image>,
    pub food: Handle<Image>,
    pub drop: Handle<Image>,
    pub bone: Handle<Image>,
}

impl FromWorld for VitalIcons {
    fn from_world(world: &mut World) -> Self {
        let mut images = world.resource_mut::<Assets<Image>>();
        Self {
            heart: images.add(icon_image(&HEART)),
            bolt: images.add(icon_image(&BOLT)),
            food: images.add(icon_image(&FOOD)),
            drop: images.add(icon_image(&DROP)),
            bone: images.add(icon_image(&BONE)),
        }
    }
}

/// Кнопку «съесть» нажали в этом кадре (ставит `input`).
#[derive(Resource, Default)]
pub struct ConsumePressed(pub bool);

/// Еда, вода или лекарство в руках.
pub fn food_in_hands<'a>(mine: &MyInventory, catalog: &'a ItemCatalog) -> Option<&'a ItemDef> {
    let stack = mine.0.as_ref()?.in_hands()?;
    catalog.get(stack.item).filter(|d| consumable(d))
}

/// Есть ли смысл использовать вещь (по последним числам от сервера).
/// Окончательно решает сервер.
pub fn wants(needs: &MyNeeds, health: Option<&PlayerHealth>, injuries: Option<&Injuries>, def: &ItemDef) -> bool {
    let needs = needs.0.map_or(Needs::default(), |n| Needs {
        food: n.food as f32,
        water: n.water as f32,
    });
    // Пока сервер ничего не прислал, пусть решает он.
    worth_using(def, &needs, health, injuries)
}

pub fn send_consume(
    mut pressed: ResMut<ConsumePressed>,
    mut senders: Query<&mut MessageSender<Consume>, With<Client>>,
) {
    if !std::mem::take(&mut pressed.0) {
        return;
    }
    for mut sender in &mut senders {
        sender.send::<InventoryChannel>(Consume);
    }
}

// ------------------------------------------------------------------ панель

pub fn spawn_panel(mut commands: Commands, font: Res<UiFont>, icons: Res<VitalIcons>) {
    commands
        .spawn((
            VitalsPanel,
            Node {
                position_type: PositionType::Absolute,
                left: px(16),
                bottom: px(16),
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::FlexStart,
                row_gap: px(8),
                ..default()
            },
            Visibility::Hidden,
        ))
        .with_children(|root| {
            // Плашки травм (заполняет `update_chips`).
            root.spawn((
                InjuryChips,
                Node {
                    flex_direction: FlexDirection::Row,
                    column_gap: px(6),
                    ..default()
                },
            ));
            root.spawn((
                Node {
                    flex_direction: FlexDirection::Column,
                    row_gap: px(10),
                    padding: UiRect::axes(px(14), px(12)),
                    border: UiRect::all(px(1)),
                    border_radius: BorderRadius::all(px(6)),
                    ..default()
                },
                BackgroundColor(PANEL),
                BorderColor::all(LINE),
            ))
            .with_children(|p| panel_rows(p, &font, &icons));
        });
}

fn panel_rows(p: &mut ChildSpawnerCommands, font: &UiFont, icons: &VitalIcons) {
    {
            // Строка здоровья (её ставит `health_bar`).
            p.spawn((
                HealthRow,
                Node {
                    flex_direction: FlexDirection::Column,
                    ..default()
                },
            ));
            bar_row(p, font, icons.bolt.clone(), STAMINA_COLOR, Fill::Stamina, StaminaNumber);
            p.spawn(Node {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                column_gap: px(8),
                ..default()
            })
            .with_children(|row| {
                icon(row, icons.food.clone(), FOOD_COLOR);
                bar(row, SHORT_BAR, FOOD_COLOR, Fill::Food);
                row.spawn(Node {
                    width: px(6),
                    ..default()
                });
                icon(row, icons.drop.clone(), WATER_COLOR);
                bar(row, SHORT_BAR, WATER_COLOR, Fill::Water);
            });
    }
}

/// Ряд плашек травм над панелью.
#[derive(Component)]
struct InjuryChips;

/// Плашки травм своего игрока: перестраиваются, когда травмы поменялись.
fn update_chips(
    mut commands: Commands,
    font: Res<UiFont>,
    icons: Res<VitalIcons>,
    player: Query<&Injuries, With<LocalPlayer>>,
    chips: Single<Entity, With<InjuryChips>>,
    mut shown: Local<Option<Injuries>>,
) {
    let now = player.single().copied().unwrap_or_default();
    if *shown == Some(now) {
        return;
    }
    *shown = Some(now);
    let mut row = commands.entity(*chips);
    row.despawn_children();
    row.with_children(|row| {
        for injury in Injury::ALL.into_iter().filter(|&i| now.has(i)) {
            let (image, color) = match injury {
                Injury::Bleeding => (icons.drop.clone(), BLEEDING_COLOR),
                Injury::Fracture => (icons.bone.clone(), FRACTURE_COLOR),
            };
            row.spawn((
                Node {
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::Center,
                    column_gap: px(6),
                    padding: UiRect::axes(px(10), px(5)),
                    border: UiRect::all(px(1)),
                    border_radius: BorderRadius::all(px(4)),
                    ..default()
                },
                BackgroundColor(PANEL),
                BorderColor::all(color),
            ))
            .with_children(|chip| {
                chip.spawn((
                    ImageNode::new(image).with_color(color),
                    Node {
                        width: px(16),
                        height: px(16),
                        ..default()
                    },
                ));
                chip.spawn((Text::new(injury.label()), font.text(14.0), TextColor(TEXT)));
            });
        }
    });
}

/// Строка «значок, длинная полоса, число», как у выносливости. `fill`
/// вешается на заполнение (ширина в процентах), `number` на текст числа.
pub fn bar_row(
    parent: &mut ChildSpawnerCommands,
    font: &UiFont,
    icon_image: Handle<Image>,
    color: Color,
    fill: impl Bundle,
    number: impl Bundle,
) {
    parent
        .spawn(Node {
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            column_gap: px(8),
            ..default()
        })
        .with_children(|row| {
            icon(row, icon_image, color);
            bar(row, LONG_BAR, color, fill);
            row.spawn((
                number,
                Text::new("100"),
                font.bold(15.0),
                TextColor(TEXT),
                TextLayout {
                    justify: Justify::Right,
                    ..default()
                },
                Node {
                    width: px(34),
                    ..default()
                },
            ));
        });
}

fn icon(parent: &mut ChildSpawnerCommands, image: Handle<Image>, color: Color) {
    parent.spawn((
        ImageNode::new(image).with_color(color),
        Node {
            width: px(ICON),
            height: px(ICON),
            ..default()
        },
    ));
}

fn bar(parent: &mut ChildSpawnerCommands, width: f32, color: Color, fill: impl Bundle) {
    parent
        .spawn((
            Node {
                width: px(width),
                height: px(10),
                border_radius: BorderRadius::all(px(2)),
                overflow: Overflow::clip(),
                ..default()
            },
            BackgroundColor(TRACK),
        ))
        .with_children(|b| {
            b.spawn((
                fill,
                Node {
                    width: percent(100),
                    height: percent(100),
                    ..default()
                },
                BackgroundColor(color),
            ));
        });
}

/// Видна в игре без меню и окон, если интерфейс включён (как быстрые слоты).
fn show_panel(focus: Focus, settings: Res<Settings>, mut panel: Single<&mut Visibility, With<VitalsPanel>>) {
    let visibility = if focus.playing() && settings.show_hud {
        Visibility::Inherited
    } else {
        Visibility::Hidden
    };
    panel.set_if_neq(visibility);
}

fn update_bars(
    needs: Res<MyNeeds>,
    player: Query<&Stamina, With<LocalPlayer>>,
    mut fills: Query<(&Fill, &mut Node, &mut BackgroundColor)>,
    mut number: Single<&mut Text, With<StaminaNumber>>,
) {
    let stamina = player.single().copied().unwrap_or_default();
    let (food, water) = needs.0.map_or((NEEDS_MAX, NEEDS_MAX), |n| (n.food as f32, n.water as f32));
    for (fill, mut node, mut color) in &mut fills {
        let share = match fill {
            Fill::Stamina => stamina.value / STAMINA_MAX,
            Fill::Food => food / NEEDS_MAX,
            Fill::Water => water / NEEDS_MAX,
        };
        let width = percent(share.clamp(0.0, 1.0) * 100.0);
        if node.width != width {
            node.width = width;
        }
        if let Fill::Stamina = fill {
            color.set_if_neq(BackgroundColor(if stamina.winded { WINDED_COLOR } else { STAMINA_COLOR }));
        }
    }
    let text = format!("{}", stamina.value.ceil() as u32);
    if number.0 != text {
        number.0 = text;
    }
}

// ------------------------------------------------------------------ значки

/// Фигура значка в квадрате 0..1 (y вниз).
enum Shape {
    Circle(Vec2, f32),
    /// Выпуклый или нет, по правилу чёт-нечет.
    Poly(&'static [Vec2]),
    Rect(Vec2, Vec2),
}

const HEART: [Shape; 3] = [
    Shape::Circle(Vec2::new(0.3, 0.36), 0.22),
    Shape::Circle(Vec2::new(0.7, 0.36), 0.22),
    Shape::Poly(&[Vec2::new(0.1, 0.44), Vec2::new(0.9, 0.44), Vec2::new(0.5, 0.9)]),
];

const BOLT: [Shape; 1] = [Shape::Poly(&[
    Vec2::new(0.58, 0.04),
    Vec2::new(0.18, 0.56),
    Vec2::new(0.46, 0.56),
    Vec2::new(0.38, 0.96),
    Vec2::new(0.82, 0.42),
    Vec2::new(0.54, 0.42),
])];

/// Вилка и нож.
const FOOD: [Shape; 6] = [
    // Вилка: три зубца, перемычка, ручка.
    Shape::Rect(Vec2::new(0.16, 0.06), Vec2::new(0.21, 0.36)),
    Shape::Rect(Vec2::new(0.275, 0.06), Vec2::new(0.325, 0.36)),
    Shape::Rect(Vec2::new(0.39, 0.06), Vec2::new(0.44, 0.36)),
    Shape::Rect(Vec2::new(0.16, 0.34), Vec2::new(0.44, 0.44)),
    Shape::Rect(Vec2::new(0.26, 0.42), Vec2::new(0.34, 0.95)),
    // Нож: лезвие и ручка одной фигурой.
    Shape::Poly(&[
        Vec2::new(0.62, 0.06),
        Vec2::new(0.8, 0.14),
        Vec2::new(0.8, 0.5),
        Vec2::new(0.74, 0.5),
        Vec2::new(0.74, 0.95),
        Vec2::new(0.64, 0.95),
        Vec2::new(0.64, 0.5),
        Vec2::new(0.62, 0.5),
    ]),
];

const DROP: [Shape; 2] = [
    Shape::Circle(Vec2::new(0.5, 0.64), 0.28),
    Shape::Poly(&[Vec2::new(0.5, 0.04), Vec2::new(0.25, 0.56), Vec2::new(0.75, 0.56)]),
];

/// Кость наискосок: палка и по два кружка на концах.
const BONE: [Shape; 5] = [
    Shape::Poly(&[
        Vec2::new(0.22, 0.32),
        Vec2::new(0.32, 0.22),
        Vec2::new(0.78, 0.68),
        Vec2::new(0.68, 0.78),
    ]),
    Shape::Circle(Vec2::new(0.16, 0.3), 0.12),
    Shape::Circle(Vec2::new(0.3, 0.16), 0.12),
    Shape::Circle(Vec2::new(0.84, 0.7), 0.12),
    Shape::Circle(Vec2::new(0.7, 0.84), 0.12),
];

impl Shape {
    fn contains(&self, p: Vec2) -> bool {
        match *self {
            Shape::Circle(c, r) => p.distance_squared(c) <= r * r,
            Shape::Rect(a, b) => p.x >= a.x && p.x <= b.x && p.y >= a.y && p.y <= b.y,
            Shape::Poly(points) => {
                let mut inside = false;
                let mut j = points.len() - 1;
                for i in 0..points.len() {
                    let (a, b) = (points[i], points[j]);
                    if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
                        inside = !inside;
                    }
                    j = i;
                }
                inside
            }
        }
    }
}

/// Белый значок 48×48 с мягкими краями (4×4 точки на пиксель).
fn icon_image(shapes: &[Shape]) -> Image {
    const SIZE: u32 = 48;
    const SUB: u32 = 4;
    let mut data = Vec::with_capacity((SIZE * SIZE * 4) as usize);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let mut hits = 0;
            for sy in 0..SUB {
                for sx in 0..SUB {
                    let p = Vec2::new(
                        (x as f32 + (sx as f32 + 0.5) / SUB as f32) / SIZE as f32,
                        (y as f32 + (sy as f32 + 0.5) / SUB as f32) / SIZE as f32,
                    );
                    if shapes.iter().any(|s| s.contains(p)) {
                        hits += 1;
                    }
                }
            }
            let alpha = (hits * 255 / (SUB * SUB)) as u8;
            data.extend_from_slice(&[255, 255, 255, alpha]);
        }
    }
    Image::new(
        Extent3d {
            width: SIZE,
            height: SIZE,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        data,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD,
    )
}
