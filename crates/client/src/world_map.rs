//! Карта мира по клавише M (меняется в настройках): весь мир целиком,
//! север вверху. Тот же план, что на миникарте (трава, вода, дороги, дома),
//! только крупным квадратом на весь экран. Стрелка = мы (куда смотрит
//! персонаж), точки = другие игроки.
//!
//! Картинка 1024×1024 рисуется один раз на мир, в фоне, как только у клиента
//! есть рельеф и план. Пока она не готова, на её месте надпись.
//!
//! Карта это окно поверх игры ([`Panel::WorldMap`]): персонаж может идти,
//! мышь у окна, остальной интерфейс спрятан. Закрывается той же клавишей
//! или Esc.

use bevy::asset::RenderAssetUsages;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy::tasks::{AsyncComputeTaskPool, Task, block_on, poll_once};
use shared::movement::{Facing, Player};
use shared::terrain::{BuiltFor, Plan, Terrain};

use crate::focus::{Panel, in_game};
use crate::minimap::draw_area;
use crate::net::GameState;
use crate::player::LocalPlayer;
use crate::settings::{Control, Settings};
use crate::ui::{Screen, UiFont};

/// Сторона картинки карты, px.
const IMAGE: usize = 1024;
/// Сторона карты на экране: доля меньшей стороны окна.
const SCREEN_SHARE: f32 = 86.0;
/// Стрелка игрока, px.
const ARROW: u32 = 28;

const PANEL: Color = Color::srgba(0.055, 0.067, 0.063, 0.92);
const LINE: Color = Color::srgba(1.0, 1.0, 1.0, 0.14);
const ACCENT: Color = Color::srgb(0.79, 0.65, 0.29);
const TEXT: Color = Color::srgb(0.89, 0.91, 0.88);
const DIM: Color = Color::srgb(0.6, 0.63, 0.59);
const MATE: Color = Color::srgb(0.37, 0.69, 0.90);

pub struct WorldMapPlugin;

impl Plugin for WorldMapPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<MapImage>()
            .add_systems(Startup, spawn)
            .add_systems(Update, (toggle, build_image, show, place_marks).chain());
    }
}

/// Картинка карты текущего мира.
#[derive(Resource, Default)]
struct MapImage {
    built: BuiltFor,
    task: Option<Task<Vec<[u8; 3]>>>,
    /// Половина стороны мира, м (карта от -half до +half по X и Z).
    half: f32,
    ready: bool,
}

#[derive(Component)]
struct MapRoot;

#[derive(Component)]
struct MapPicture(Handle<Image>);

#[derive(Component)]
struct MapLoading;

#[derive(Component)]
struct MeMark;

/// Точка другого игрока на карте.
#[derive(Component)]
struct MateMark(Entity);

/// Слой карты, на который ставятся метки (той же величины, что картинка).
#[derive(Component)]
struct MarkLayer;

fn toggle(
    keys: Res<ButtonInput<KeyCode>>,
    mouse: Res<ButtonInput<MouseButton>>,
    settings: Res<Settings>,
    screen: Res<Screen>,
    state: Res<State<GameState>>,
    mut panel: ResMut<Panel>,
) {
    if in_game(&screen, state.get()) && settings.bindings.just_pressed(Control::WorldMap, &keys, &mouse) {
        panel.toggle(Panel::WorldMap);
    }
}

fn spawn(mut commands: Commands, mut images: ResMut<Assets<Image>>, font: Res<UiFont>) {
    let picture = images.add(Image::new_fill(
        Extent3d {
            width: IMAGE as u32,
            height: IMAGE as u32,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        &[0, 0, 0, 0],
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
    ));
    let arrow = images.add(arrow_image());

    commands
        .spawn((
            MapRoot,
            Node {
                position_type: PositionType::Absolute,
                width: percent(100),
                height: percent(100),
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                row_gap: px(8),
                ..default()
            },
            BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.55)),
            GlobalZIndex(5),
            Visibility::Hidden,
        ))
        .with_children(|root| {
            // Подпись сверху: название и как закрыть.
            root.spawn(Node {
                width: vmin(SCREEN_SHARE),
                flex_direction: FlexDirection::Row,
                justify_content: JustifyContent::SpaceBetween,
                align_items: AlignItems::FlexEnd,
                ..default()
            })
            .with_children(|row| {
                row.spawn((Text::new("Карта мира"), font.bold(18.0), TextColor(TEXT)));
                row.spawn((Text::new("M или Esc: закрыть"), font.text(13.0), TextColor(DIM)));
            });
            root.spawn((
                Node {
                    width: vmin(SCREEN_SHARE),
                    height: vmin(SCREEN_SHARE),
                    border: UiRect::all(px(2)),
                    border_radius: BorderRadius::all(px(6)),
                    justify_content: JustifyContent::Center,
                    align_items: AlignItems::Center,
                    overflow: Overflow::clip(),
                    ..default()
                },
                BackgroundColor(PANEL),
                BorderColor::all(LINE),
            ))
            .with_children(|frame| {
                frame.spawn((MapLoading, Text::new("Карта рисуется…"), font.text(15.0), TextColor(DIM)));
                frame.spawn((
                    MapPicture(picture.clone()),
                    ImageNode::new(picture),
                    Node {
                        position_type: PositionType::Absolute,
                        width: percent(100),
                        height: percent(100),
                        ..default()
                    },
                    Visibility::Hidden,
                ));
                frame
                    .spawn((
                        MarkLayer,
                        Node {
                            position_type: PositionType::Absolute,
                            width: percent(100),
                            height: percent(100),
                            ..default()
                        },
                    ))
                    .with_children(|marks| {
                        marks.spawn((
                            MeMark,
                            ImageNode::new(arrow),
                            Node {
                                position_type: PositionType::Absolute,
                                width: px(ARROW as f32),
                                height: px(ARROW as f32),
                                margin: UiRect {
                                    left: px(-(ARROW as f32) / 2.0),
                                    top: px(-(ARROW as f32) / 2.0),
                                    ..default()
                                },
                                ..default()
                            },
                            UiTransform::default(),
                            Visibility::Hidden,
                        ));
                    });
                // Север: буква у верхнего края.
                frame
                    .spawn((
                        Node {
                            position_type: PositionType::Absolute,
                            top: px(6),
                            width: px(24),
                            height: px(24),
                            justify_content: JustifyContent::Center,
                            align_items: AlignItems::Center,
                            border_radius: BorderRadius::MAX,
                            ..default()
                        },
                        BackgroundColor(PANEL),
                    ))
                    .with_child((Text::new("С"), font.bold(14.0), TextColor(ACCENT)));
            });
        });
}

/// Рисует картинку карты в фоне, когда пришёл мир, и забирает готовую.
fn build_image(
    terrain: Option<Res<Terrain>>,
    plan: Option<Res<Plan>>,
    mut map: ResMut<MapImage>,
    picture: Single<(&MapPicture, &mut Visibility)>,
    mut loading: Single<&mut Visibility, (With<MapLoading>, Without<MapPicture>)>,
    mut images: ResMut<Assets<Image>>,
) {
    let (picture, mut picture_visibility) = picture.into_inner();
    if map.built.changed(terrain.as_deref(), plan.as_deref()) {
        map.task = None;
        map.ready = false;
        *picture_visibility = Visibility::Hidden;
        **loading = Visibility::Inherited;
        if let Some((terrain, plan)) = map.built.world() {
            let (terrain, plan) = (terrain.clone(), plan.clone());
            let half = terrain.half_size();
            map.half = half;
            let m = 2.0 * half / IMAGE as f32;
            map.task = Some(
                AsyncComputeTaskPool::get()
                    .spawn(async move { draw_area(&terrain, &plan, Vec2::splat(-half), m, IMAGE) }),
            );
        }
    }
    let Some(task) = map.task.as_mut() else { return };
    let Some(pixels) = block_on(poll_once(task)) else { return };
    map.task = None;
    if let Some(mut image) = images.get_mut(&picture.0) {
        let mut data = Vec::with_capacity(IMAGE * IMAGE * 4);
        for c in pixels {
            data.extend_from_slice(&[c[0], c[1], c[2], 255]);
        }
        image.data = Some(data);
    }
    map.ready = true;
    *picture_visibility = Visibility::Inherited;
    **loading = Visibility::Hidden;
}

fn show(panel: Res<Panel>, mut root: Single<&mut Visibility, With<MapRoot>>) {
    let wanted = if *panel == Panel::WorldMap {
        Visibility::Inherited
    } else {
        Visibility::Hidden
    };
    if **root != wanted {
        **root = wanted;
    }
}

/// Стрелка и точки игроков на своих местах.
#[allow(clippy::too_many_arguments)]
fn place_marks(
    mut commands: Commands,
    panel: Res<Panel>,
    map: Res<MapImage>,
    me: Option<Single<(&Transform, &Facing), With<LocalPlayer>>>,
    others: Query<(Entity, &Transform), (With<Player>, Without<LocalPlayer>)>,
    layer: Single<Entity, With<MarkLayer>>,
    arrow: Single<(&mut Node, &mut UiTransform, &mut Visibility), With<MeMark>>,
    mut mates: Query<(Entity, &MateMark, &mut Node), Without<MeMark>>,
) {
    if *panel != Panel::WorldMap || !map.ready || map.half <= 0.0 {
        return;
    }
    // Место в мире -> доля карты (0..100 %), север (-Z) вверху.
    let to_map = |p: Vec3| ((Vec2::new(p.x, p.z) / map.half + 1.0) * 50.0).clamp(Vec2::ZERO, Vec2::splat(100.0));

    let (mut node, mut transform, mut visibility) = arrow.into_inner();
    if let Some(me) = me {
        let (t, facing) = *me;
        let at = to_map(t.translation);
        node.left = percent(at.x);
        node.top = percent(at.y);
        // Стрелка нарисована остриём вверх (-Z), поворачиваем по взгляду.
        transform.rotation = Rot2::radians(facing.0.x.atan2(-facing.0.y));
        *visibility = Visibility::Inherited;
    } else {
        *visibility = Visibility::Hidden;
    }

    // Точки других игроков: лишние убираем, новых добавляем.
    for (mark, owner, _) in &mates {
        if others.get(owner.0).is_err() {
            commands.entity(mark).despawn();
        }
    }
    for (player, t) in &others {
        let at = to_map(t.translation);
        if let Some((_, _, mut node)) = mates.iter_mut().find(|(_, m, _)| m.0 == player) {
            node.left = percent(at.x);
            node.top = percent(at.y);
        } else {
            commands.entity(*layer).with_child((
                MateMark(player),
                Node {
                    position_type: PositionType::Absolute,
                    left: percent(at.x),
                    top: percent(at.y),
                    width: px(12),
                    height: px(12),
                    margin: UiRect {
                        left: px(-6),
                        top: px(-6),
                        ..default()
                    },
                    border: UiRect::all(px(2)),
                    border_radius: BorderRadius::MAX,
                    ..default()
                },
                BackgroundColor(MATE),
                BorderColor::all(Color::srgb(0.08, 0.09, 0.09)),
            ));
        }
    }
}

/// Стрелка остриём вверх: белая с тёмной каймой, фон прозрачный.
fn arrow_image() -> Image {
    let n = ARROW * 2;
    let size = n as f32;
    let c = Vec2::splat(size / 2.0);
    let tip = c + Vec2::new(0.0, -size * 0.42);
    let left = c + Vec2::new(-size * 0.32, size * 0.36);
    let right = c + Vec2::new(size * 0.32, size * 0.36);
    let notch = c + Vec2::new(0.0, size * 0.16);
    let mut data = vec![0u8; (n * n * 4) as usize];
    for y in 0..n {
        for x in 0..n {
            let p = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
            let d = crate::minimap::tri_dist(p, tip, left, notch).min(crate::minimap::tri_dist(p, tip, notch, right));
            let edge = (3.5 - d).clamp(0.0, 1.0);
            let fill = (0.5 - d).clamp(0.0, 1.0);
            let i = ((y * n + x) * 4) as usize;
            let v = (20.0 + (245.0 - 20.0) * fill) as u8;
            data[i..i + 4].copy_from_slice(&[v, v, (v as f32 * 0.98) as u8, (edge * 255.0) as u8]);
        }
    }
    Image::new(
        Extent3d {
            width: n,
            height: n,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        data,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD,
    )
}
