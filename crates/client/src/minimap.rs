//! Круглая миникарта справа вверху.
//!
//! Карта рисуется из рельефа и плана мира (трава, вода, дороги, дома)
//! квадратами по 512 м в фоне, по мере того как игрок к ним подходит.
//! Каждый кадр из готовых квадратов собирается круглая картинка вокруг
//! игрока, повёрнутая по камере: вверху то, куда смотрит камера. В центре
//! стрелка (куда смотрит персонаж), другие игроки точками; кто дальше
//! края, тот прижат к краю. Буква «С» на ободке показывает север (-Z).

use std::collections::HashMap;
use std::sync::Arc;

use bevy::asset::RenderAssetUsages;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy::tasks::{AsyncComputeTaskPool, Task, block_on, poll_once};
use shared::movement::{Facing, Player};
use shared::terrain::{BuiltFor, GRID_STEP, Plan, Terrain, TerrainData};
use worldgen::plan::{RoadKind, WorldPlan};

use crate::camera::GameCamera;
use crate::focus::Focus;
use crate::player::LocalPlayer;
use crate::settings::Settings;
use crate::ui::UiFont;

/// Размер карты на экране, px.
const SIZE: f32 = 186.0;
/// Толщина ободка, px.
const RIM: f32 = 3.0;
/// Сторона картинки, px (больше размера на экране, чтобы было чётко).
const IMAGE: u32 = 256;
/// Сколько метров от центра до края карты.
const RADIUS_M: f32 = 120.0;
/// Метров на пиксель в квадратах карты.
const M_PER_PX: f32 = 2.0;
/// Пикселей по стороне квадрата.
const TILE_PX: usize = 256;
const TILE_M: f32 = TILE_PX as f32 * M_PER_PX;
/// Сколько квадратов строится одновременно.
const MAX_TASKS: usize = 2;

const OUTSIDE: [u8; 3] = [38, 44, 40];
const WATER: [f32; 3] = [0.31, 0.50, 0.64];
const HOUSE: [f32; 3] = [0.81, 0.78, 0.71];
const HOUSE_EDGE: [f32; 3] = [0.40, 0.39, 0.36];
const ME: [u8; 3] = [245, 245, 240];
const MATE: [u8; 3] = [95, 176, 230];

fn road_color(kind: RoadKind) -> [f32; 3] {
    match kind {
        RoadKind::Highway => [0.42, 0.42, 0.43],
        RoadKind::Road | RoadKind::MainStreet => [0.52, 0.52, 0.51],
        RoadKind::Street => [0.60, 0.59, 0.57],
        RoadKind::Track => [0.55, 0.46, 0.33],
    }
}

pub struct MinimapPlugin;

impl Plugin for MinimapPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<MapTiles>()
            .add_systems(Startup, spawn)
            .add_systems(
                Update,
                (
                    forget_old_world,
                    (build_tiles, draw)
                        .chain()
                        .run_if(resource_exists::<Terrain>)
                        .run_if(resource_exists::<Plan>),
                )
                    .chain(),
            )
            .add_systems(Update, show);
    }
}

/// Готовые и строящиеся квадраты карты.
#[derive(Resource, Default)]
struct MapTiles {
    /// Для какого мира (рельеф, план) построены квадраты.
    world: Option<(Arc<TerrainData>, Arc<WorldPlan>)>,
    ready: HashMap<IVec2, Vec<[u8; 3]>>,
    pending: HashMap<IVec2, Task<Vec<[u8; 3]>>>,
}

#[derive(Component)]
struct MinimapRoot;

#[derive(Component)]
struct MinimapImage(Handle<Image>);

#[derive(Component)]
struct NorthLabel;

fn spawn(mut commands: Commands, mut images: ResMut<Assets<Image>>, font: Res<UiFont>) {
    let image = images.add(Image::new_fill(
        Extent3d {
            width: IMAGE,
            height: IMAGE,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        &[0, 0, 0, 0],
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
    ));
    commands
        .spawn((
            MinimapRoot,
            Node {
                position_type: PositionType::Absolute,
                right: px(20),
                top: px(20),
                width: px(SIZE),
                height: px(SIZE),
                ..default()
            },
            Visibility::Hidden,
        ))
        .with_children(|root| {
            // Тёмная подложка с ободком.
            root.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: px(-RIM),
                    top: px(-RIM),
                    width: px(SIZE + 2.0 * RIM),
                    height: px(SIZE + 2.0 * RIM),
                    border: UiRect::all(px(RIM)),
                    border_radius: BorderRadius::MAX,
                    ..default()
                },
                BackgroundColor(Color::srgba(0.055, 0.067, 0.063, 0.6)),
                BorderColor::all(Color::srgba(1.0, 1.0, 1.0, 0.22)),
            ));
            root.spawn((
                MinimapImage(image.clone()),
                ImageNode::new(image),
                Node {
                    position_type: PositionType::Absolute,
                    width: px(SIZE),
                    height: px(SIZE),
                    ..default()
                },
            ));
            root.spawn((
                NorthLabel,
                Node {
                    position_type: PositionType::Absolute,
                    width: px(20),
                    height: px(20),
                    justify_content: JustifyContent::Center,
                    align_items: AlignItems::Center,
                    border_radius: BorderRadius::MAX,
                    ..default()
                },
                BackgroundColor(Color::srgba(0.055, 0.067, 0.063, 0.9)),
            ))
            .with_children(|n| {
                n.spawn((
                    Text::new("С"),
                    font.bold(13.0),
                    TextColor(Color::srgb(0.79, 0.65, 0.29)),
                ));
            });
        });
}

/// Карта видна в игре, без меню и без открытых окон.
fn show(
    focus: Focus,
    settings: Res<Settings>,
    plan: Option<Res<Plan>>,
    mut root: Single<&mut Visibility, With<MinimapRoot>>,
) {
    let shown = focus.playing() && settings.show_hud && plan.is_some();
    let wanted = if shown {
        Visibility::Inherited
    } else {
        Visibility::Hidden
    };
    if **root != wanted {
        **root = wanted;
    }
}

/// Мир сменился или вышли в меню: старые квадраты больше не годятся.
fn forget_old_world(
    terrain: Option<Res<Terrain>>,
    plan: Option<Res<Plan>>,
    mut built: Local<BuiltFor>,
    mut tiles: ResMut<MapTiles>,
) {
    if built.changed(terrain.as_deref(), plan.as_deref()) {
        *tiles = MapTiles {
            world: built.world().map(|(t, p)| (t.clone(), p.clone())),
            ..default()
        };
    }
}

fn tile_of(p: Vec2) -> IVec2 {
    (p / TILE_M).floor().as_ivec2()
}

/// Запускает построение квадратов вокруг игрока и забирает готовые.
fn build_tiles(mut tiles: ResMut<MapTiles>, me: Option<Single<&Transform, With<LocalPlayer>>>) {
    let tiles = &mut *tiles;
    tiles.pending.retain(|key, task| match block_on(poll_once(task)) {
        Some(pixels) => {
            tiles.ready.insert(*key, pixels);
            false
        }
        None => true,
    });

    let Some(me) = me else { return };
    let Some((terrain, plan)) = tiles.world.clone() else { return };
    let here = Vec2::new(me.translation.x, me.translation.z);
    // Нужны квадраты, которые задевает круг карты (с запасом).
    let reach = RADIUS_M * 1.5;
    let (a, b) = (tile_of(here - reach), tile_of(here + reach));
    let mut wanted: Vec<IVec2> = (a.y..=b.y).flat_map(|z| (a.x..=b.x).map(move |x| IVec2::new(x, z))).collect();
    let center = here / TILE_M;
    wanted.sort_by(|p, q| {
        let d = |k: &IVec2| (k.as_vec2() + 0.5 - center).length_squared();
        d(p).total_cmp(&d(q))
    });
    let pool = AsyncComputeTaskPool::get();
    for key in wanted {
        if tiles.pending.len() >= MAX_TASKS {
            break;
        }
        if tiles.ready.contains_key(&key) || tiles.pending.contains_key(&key) {
            continue;
        }
        let (terrain, plan) = (terrain.clone(), plan.clone());
        tiles
            .pending
            .insert(key, pool.spawn(async move { draw_tile(&terrain, &plan, key) }));
    }
}

/// Рисует квадрат карты: трава, озёра, реки, дороги, дома.
fn draw_tile(terrain: &TerrainData, plan: &WorldPlan, key: IVec2) -> Vec<[u8; 3]> {
    draw_area(terrain, plan, key.as_vec2() * TILE_M, M_PER_PX, TILE_PX)
}

/// Рисует квадрат мира со стороной `side` пикселей по `m` метров, левый
/// верхний угол (наименьшие X, Z) в `origin`. Нужен и миникарте, и карте мира.
pub(crate) fn draw_area(terrain: &TerrainData, plan: &WorldPlan, origin: Vec2, m: f32, side: usize) -> Vec<[u8; 3]> {
    let half = terrain.half_size();
    let mut px = vec![[0.0f32; 3]; side * side];
    for j in 0..side {
        for i in 0..side {
            let x = origin.x + (i as f32 + 0.5) * m;
            let z = origin.y + (j as f32 + 0.5) * m;
            px[j * side + i] = if x.abs() > half || z.abs() > half {
                OUTSIDE.map(|c| c as f32 / 255.0)
            } else {
                terrain.grass_color(x, z).map(|c| c * 0.9)
            };
        }
    }
    let mut canvas = Canvas { origin, px, m, side };
    let tile_min = origin;
    let tile_max = origin + (side as f32 * m);
    let touches = |lo: Vec2, hi: Vec2| lo.x <= tile_max.x && hi.x >= tile_min.x && lo.y <= tile_max.y && hi.y >= tile_min.y;

    // Озёра: клетки сетки рельефа.
    let n = terrain.points as i64;
    let grid0 = -((n - 1) as f32) * GRID_STEP / 2.0;
    for lake in &plan.lakes {
        for &c in &lake.cells {
            let (cx, cz) = ((c as i64 % n) as f32, (c as i64 / n) as f32);
            let p = Vec2::new(grid0 + cx * GRID_STEP, grid0 + cz * GRID_STEP);
            let r = GRID_STEP * 0.75;
            if touches(p - r, p + r) {
                canvas.rect(p - r, p + r, WATER);
            }
        }
    }
    // Реки.
    for river in &plan.rivers {
        for w in river.windows(2) {
            let (a, b) = (Vec2::new(w[0].x, w[0].z), Vec2::new(w[1].x, w[1].z));
            let r = w[0].width.max(w[1].width).max(m) / 2.0;
            if touches(a.min(b) - r, a.max(b) + r) {
                canvas.capsule(a, b, r, WATER);
            }
        }
    }
    // Дороги: сначала мелкие, крупные поверх.
    let mut roads: Vec<_> = plan.roads.iter().collect();
    roads.sort_by(|a, b| a.kind.width().total_cmp(&b.kind.width()));
    for road in roads {
        let r = road.kind.width().max(m * 1.5) / 2.0;
        for w in road.points.windows(2) {
            let (a, b) = (Vec2::from(w[0]), Vec2::from(w[1]));
            if touches(a.min(b) - r, a.max(b) + r) {
                canvas.capsule(a, b, r, road_color(road.kind));
            }
        }
    }
    // Дома.
    for house in &plan.houses {
        let (cx, cz) = house.center();
        let c = Vec2::new(cx, cz);
        let r = house.radius();
        if touches(c - r, c + r) {
            canvas.house(house);
        }
    }
    canvas.px.iter().map(|c| c.map(|v| (v.clamp(0.0, 1.0) * 255.0) as u8)).collect()
}

/// Пиксели квадрата и где он лежит в мире.
struct Canvas {
    origin: Vec2,
    px: Vec<[f32; 3]>,
    /// Метров на пиксель и пикселей по стороне.
    m: f32,
    side: usize,
}

impl Canvas {
    /// Пиксели, которые задевает прямоугольник мира, с центрами пикселей.
    fn each(&mut self, lo: Vec2, hi: Vec2, mut f: impl FnMut(Vec2, &mut [f32; 3])) {
        let a = ((lo - self.origin) / self.m).floor().as_ivec2().max(IVec2::ZERO);
        let b = ((hi - self.origin) / self.m)
            .ceil()
            .as_ivec2()
            .min(IVec2::splat(self.side as i32 - 1));
        for j in a.y..=b.y {
            for i in a.x..=b.x {
                let p = self.origin + (Vec2::new(i as f32, j as f32) + 0.5) * self.m;
                f(p, &mut self.px[j as usize * self.side + i as usize]);
            }
        }
    }

    fn rect(&mut self, lo: Vec2, hi: Vec2, color: [f32; 3]) {
        self.each(lo, hi, |p, c| {
            if p.cmpge(lo).all() && p.cmple(hi).all() {
                *c = color;
            }
        });
    }

    /// Отрезок толщиной 2r со скруглёнными концами, края сглажены.
    fn capsule(&mut self, a: Vec2, b: Vec2, r: f32, color: [f32; 3]) {
        let ab = b - a;
        let len2 = ab.length_squared().max(1e-6);
        let m = self.m;
        self.each(a.min(b) - r - m, a.max(b) + r + m, |p, c| {
            let t = ((p - a).dot(ab) / len2).clamp(0.0, 1.0);
            let d = p.distance(a + ab * t);
            let cover = ((r - d) / m + 0.5).clamp(0.0, 1.0);
            if cover > 0.0 {
                *c = mix(*c, color, cover);
            }
        });
    }

    /// Дом: светлый прямоугольник с тёмной каймой.
    fn house(&mut self, house: &worldgen::plan::PlanHouse) {
        let (cx, cz) = house.center();
        let r = house.radius() + self.m;
        let c0 = Vec2::new(cx, cz);
        let m = self.m;
        self.each(c0 - r, c0 + r, |p, c| {
            let (u, v) = house.to_local(p.x, p.y);
            let inside = (u.min(house.width - u)).min(v.min(house.depth - v));
            if inside >= 0.0 {
                *c = if inside < m * 0.8 && m <= 2.5 { HOUSE_EDGE } else { HOUSE };
            }
        });
    }
}

fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t)
}

/// Собирает круглую картинку вокруг игрока и ставит букву севера.
fn draw(
    tiles: Res<MapTiles>,
    me: Option<Single<(&Transform, &Facing), With<LocalPlayer>>>,
    others: Query<&Transform, (With<Player>, Without<LocalPlayer>)>,
    camera: Option<Single<&GameCamera>>,
    root: Single<&Visibility, With<MinimapRoot>>,
    image: Single<&MinimapImage>,
    mut north: Single<&mut Node, With<NorthLabel>>,
    mut images: ResMut<Assets<Image>>,
) {
    if **root == Visibility::Hidden {
        return;
    }
    let (Some(me), Some(camera)) = (me, camera) else { return };
    let (transform, facing) = *me;
    let here = Vec2::new(transform.translation.x, transform.translation.z);
    // Вверх на карте = куда смотрит камера.
    let up = camera.forward_xz();
    let right = camera.right_xz();
    let m_per_px = 2.0 * RADIUS_M / IMAGE as f32;

    let Some(mut img) = images.get_mut(&image.0) else { return };
    let mut data = vec![0u8; (IMAGE * IMAGE * 4) as usize];
    let half = IMAGE as f32 / 2.0;
    let mut last = None;
    for y in 0..IMAGE {
        for x in 0..IMAGE {
            let s = Vec2::new(x as f32 + 0.5 - half, y as f32 + 0.5 - half);
            let r = s.length() / half;
            if r > 1.0 {
                continue;
            }
            let world = here + right * (s.x * m_per_px) - up * (s.y * m_per_px);
            let c = sample(&tiles, &mut last, world);
            // Край круга сглажен.
            let alpha = ((1.0 - r) * half).clamp(0.0, 1.0);
            let i = ((y * IMAGE + x) * 4) as usize;
            data[i..i + 3].copy_from_slice(&c);
            data[i + 3] = (alpha * 255.0) as u8;
        }
    }

    // Другие игроки: точки, кто далеко, тот у края.
    let to_screen = |p: Vec2| {
        let d = p - here;
        Vec2::new(d.dot(right), -d.dot(up)) / m_per_px
    };
    for other in &others {
        let mut s = to_screen(Vec2::new(other.translation.x, other.translation.z));
        let max = half - 8.0;
        if s.length() > max {
            s = s.normalize() * max;
        }
        dot(&mut data, s + half, 5.5, MATE);
    }
    // Стрелка в центре: куда смотрит персонаж.
    let f = Vec2::new(facing.0.dot(right), -facing.0.dot(up)).normalize_or(Vec2::NEG_Y);
    arrow(&mut data, Vec2::splat(half), f, 13.0);

    img.data = Some(data);

    // Север = -Z.
    let n = Vec2::new(-right.y, up.y);
    let c = SIZE / 2.0 + n * (SIZE / 2.0);
    north.left = px(c.x - 10.0);
    north.top = px(c.y - 10.0);
}

/// Цвет карты в точке мира (между пикселями плавно).
/// `last`: квадрат прошлого пикселя, соседние почти всегда в нём же.
fn sample<'a>(tiles: &'a MapTiles, last: &mut Option<(IVec2, Option<&'a Vec<[u8; 3]>>)>, p: Vec2) -> [u8; 3] {
    let g = p / M_PER_PX - 0.5;
    let g0 = g.floor();
    let f = g - g0;
    let mut at = |gx: i32, gz: i32| -> [f32; 3] {
        let key = IVec2::new(gx.div_euclid(TILE_PX as i32), gz.div_euclid(TILE_PX as i32));
        let (i, j) = (gx.rem_euclid(TILE_PX as i32), gz.rem_euclid(TILE_PX as i32));
        let tile = match *last {
            Some((k, t)) if k == key => t,
            _ => {
                let t = tiles.ready.get(&key);
                *last = Some((key, t));
                t
            }
        };
        tile.map_or(OUTSIDE, |t| t[j as usize * TILE_PX + i as usize]).map(|c| c as f32)
    };
    let (x0, z0) = (g0.x as i32, g0.y as i32);
    let top = mix(at(x0, z0), at(x0 + 1, z0), f.x);
    let bottom = mix(at(x0, z0 + 1), at(x0 + 1, z0 + 1), f.x);
    mix(top, bottom, f.y).map(|c| c as u8)
}

fn put(data: &mut [u8], x: i32, y: i32, color: [u8; 3], cover: f32) {
    if x < 0 || y < 0 || x >= IMAGE as i32 || y >= IMAGE as i32 || cover <= 0.0 {
        return;
    }
    let i = ((y as u32 * IMAGE + x as u32) * 4) as usize;
    for k in 0..3 {
        let a = data[i + k] as f32;
        data[i + k] = (a + (color[k] as f32 - a) * cover) as u8;
    }
    data[i + 3] = data[i + 3].max((cover * 255.0) as u8);
}

/// Точка с тёмной каймой.
fn dot(data: &mut [u8], c: Vec2, r: f32, color: [u8; 3]) {
    let b = (r + 2.0).ceil() as i32;
    for y in -b..=b {
        for x in -b..=b {
            let p = Vec2::new(c.x.floor() + x as f32 + 0.5, c.y.floor() + y as f32 + 0.5);
            let d = p.distance(c);
            put(data, p.x as i32, p.y as i32, [20, 24, 22], (r + 1.5 - d).clamp(0.0, 1.0));
            put(data, p.x as i32, p.y as i32, color, (r - d).clamp(0.0, 1.0));
        }
    }
}

/// Стрелка остриём в `dir` с тёмной каймой.
fn arrow(data: &mut [u8], c: Vec2, dir: Vec2, size: f32) {
    let side = Vec2::new(-dir.y, dir.x);
    let tip = c + dir * size;
    let left = c - dir * size * 0.75 + side * size * 0.75;
    let right = c - dir * size * 0.75 - side * size * 0.75;
    let notch = c - dir * size * 0.3;
    let b = (size + 3.0).ceil() as i32;
    for y in -b..=b {
        for x in -b..=b {
            let p = Vec2::new(c.x.floor() + x as f32 + 0.5, c.y.floor() + y as f32 + 0.5);
            let d = tri_dist(p, tip, left, notch).min(tri_dist(p, tip, notch, right));
            put(data, p.x as i32, p.y as i32, [20, 24, 22], (1.8 - d).clamp(0.0, 1.0));
            put(data, p.x as i32, p.y as i32, ME, (0.5 - d).clamp(0.0, 1.0));
        }
    }
}

/// Расстояние со знаком от точки до треугольника (внутри меньше нуля).
pub(crate) fn tri_dist(p: Vec2, a: Vec2, b: Vec2, c: Vec2) -> f32 {
    let edge = |a: Vec2, b: Vec2| {
        let e = b - a;
        let t = ((p - a).dot(e) / e.length_squared()).clamp(0.0, 1.0);
        p.distance(a + e * t)
    };
    let d = edge(a, b).min(edge(b, c)).min(edge(c, a));
    let cross = |a: Vec2, b: Vec2| (b - a).perp_dot(p - a);
    let (s1, s2, s3) = (cross(a, b), cross(b, c), cross(c, a));
    let inside = (s1 >= 0.0 && s2 >= 0.0 && s3 >= 0.0) || (s1 <= 0.0 && s2 <= 0.0 && s3 <= 0.0);
    if inside { -d } else { d }
}
