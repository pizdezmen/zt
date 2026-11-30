//! Особые здания: магазины, склады и многоэтажки.
//!
//! Строятся на той же сетке клеток и рёбер, что обычный дом
//! ([`crate::building`]): каждый этаж это [`HousePlan`] со своими комнатами,
//! стенами, дверями и окнами, поэтому стены, мебель и лут работают так же.
//!
//! - Магазин ([`ShopKind`]: продуктовый, аптека, одежда, хозтовары): один
//!   этаж, спереди торговый зал с витриной во весь фасад, сзади подсобка.
//! - Склад: один этаж, большой зал с воротами на фасаде, сбоку контора со
//!   входной дверью и подсобка за ней.
//! - Многоэтажка: несколько одинаковых по форме этажей. Спереди сбоку
//!   лестничная клетка 2 × 4 клетки, рядом с ней квартира поменьше, за ними
//!   квартира побольше. Лестница = наклонный марш в одну клетку шириной
//!   между площадками; марши идут то в одной, то в другой половине клетки,
//!   над маршем в полу следующего этажа проём, вокруг проёма перила.
//!
//! Одно зерно и один размер = одно и то же здание везде. Размер выбирает
//! [`pick_size`] по месту на участке; [`generate`] строит здание по зерну и
//! размеру.

use glam::Vec3;

use crate::building::{
    CELL, Edge, HousePlan, Piece, PieceKind, Rect, Room, RoomKind, STOREY, WALL_HEIGHT,
    WALL_THICKNESS, generate_house, pieces, place_windows, put_door, shared_edges, split,
};
use crate::furniture::{Furniture, FurnitureCatalog};
use crate::noise::{Rng, mix};

/// Добавка к зерну особых зданий.
const SPECIAL_SALT: u64 = 0x5370_6563_6961_6C;
/// Толщина марша лестницы, м.
pub const RAMP_THICKNESS: f32 = 0.3;

/// Вид магазина.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ShopKind {
    Grocery,
    Pharmacy,
    Clothing,
    Hardware,
}

impl ShopKind {
    pub const ALL: [ShopKind; 4] = [
        ShopKind::Grocery,
        ShopKind::Pharmacy,
        ShopKind::Clothing,
        ShopKind::Hardware,
    ];

    /// Торговый зал этого магазина.
    pub fn room(self) -> RoomKind {
        match self {
            ShopKind::Grocery => RoomKind::Grocery,
            ShopKind::Pharmacy => RoomKind::Pharmacy,
            ShopKind::Clothing => RoomKind::Clothing,
            ShopKind::Hardware => RoomKind::Hardware,
        }
    }
}

/// Что за здание на участке.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BuildingKind {
    /// Обычный дом ([`generate_house`]).
    House,
    Shop(ShopKind),
    Warehouse,
    Apartments {
        floors: u8,
    },
}

impl BuildingKind {
    /// Код для файла плана мира.
    pub fn code(self) -> u8 {
        match self {
            BuildingKind::House => 0,
            BuildingKind::Shop(k) => 1 + k as u8,
            BuildingKind::Warehouse => 8,
            BuildingKind::Apartments { floors } => 16 + floors,
        }
    }

    pub fn from_code(c: u8) -> Option<Self> {
        Some(match c {
            0 => BuildingKind::House,
            1..=4 => BuildingKind::Shop(ShopKind::ALL[(c - 1) as usize]),
            8 => BuildingKind::Warehouse,
            18..=31 => BuildingKind::Apartments { floors: c - 16 },
            _ => return None,
        })
    }

    pub fn floors(self) -> u32 {
        match self {
            BuildingKind::Apartments { floors } => floors as u32,
            _ => 1,
        }
    }
}

/// Марш лестницы: наклон в столбце клеток `x` от линии `z0` до `z1`, с этажа
/// `floor` на следующий. `up_to_back`: внизу у `z0`, наверху у `z1`; иначе
/// наоборот.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stair {
    pub x: u32,
    pub z0: u32,
    pub z1: u32,
    pub floor: u32,
    pub up_to_back: bool,
}

/// Наклонный блок марша: центр и половины размеров в координатах здания,
/// поворот вокруг оси X на `angle` (как `Quat::from_rotation_x`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ramp {
    pub center: Vec3,
    pub half: Vec3,
    pub angle: f32,
}

/// Здание: этажи снизу вверх и лестницы между ними.
#[derive(Clone, Debug, PartialEq)]
pub struct Building {
    pub kind: BuildingKind,
    pub seed: u64,
    pub floors: Vec<HousePlan>,
    pub stairs: Vec<Stair>,
}

impl Building {
    pub fn width(&self) -> u32 {
        self.floors[0].width
    }

    pub fn depth(&self) -> u32 {
        self.floors[0].depth
    }

    /// Размер, м: вдоль фасада и вглубь.
    pub fn size_m(&self) -> (f32, f32) {
        self.floors[0].size_m()
    }

    /// Верх стен последнего этажа от пола первого, м.
    pub fn wall_top(&self) -> f32 {
        (self.floors.len() - 1) as f32 * STOREY + WALL_HEIGHT
    }

    /// Проём в полу этажа `floor` над маршем с этажа ниже.
    pub fn hole(&self, floor: u32, x: u32, z: u32) -> bool {
        self.stairs
            .iter()
            .any(|s| s.floor + 1 == floor && s.x == x && (s.z0..s.z1).contains(&z))
    }

    /// Блоки всех этажей (пол и стены), пол этажа `i` на высоте `i · STOREY`.
    /// Над маршами в полу проёмы.
    pub fn pieces(&self) -> Vec<Piece> {
        let mut out = Vec::new();
        for (i, plan) in self.floors.iter().enumerate() {
            let y = i as f32 * STOREY;
            for mut p in pieces(plan) {
                if matches!(p.kind, PieceKind::Floor(_)) {
                    let (x, z) = ((p.center.x / CELL) as u32, (p.center.z / CELL) as u32);
                    if self.hole(i as u32, x, z) {
                        continue;
                    }
                }
                p.center.y += y;
                out.push(p);
            }
        }
        out
    }

    /// Марши лестниц.
    pub fn ramps(&self) -> Vec<Ramp> {
        self.stairs
            .iter()
            .map(|s| {
                let run = (s.z1 - s.z0) as f32 * CELL;
                let a = (STOREY / run).atan();
                let length = (run * run + STOREY * STOREY).sqrt();
                let x = (s.x as f32 + 0.5) * CELL;
                let y = s.floor as f32 * STOREY;
                // Нижний край марша, направление вверх по маршу и нормаль.
                let (low, dir, normal, angle) = if s.up_to_back {
                    (
                        Vec3::new(x, y, s.z0 as f32 * CELL),
                        Vec3::new(0.0, a.sin(), a.cos()),
                        Vec3::new(0.0, a.cos(), -a.sin()),
                        -a,
                    )
                } else {
                    (
                        Vec3::new(x, y, s.z1 as f32 * CELL),
                        Vec3::new(0.0, a.sin(), -a.cos()),
                        Vec3::new(0.0, a.cos(), a.sin()),
                        a,
                    )
                };
                Ramp {
                    center: low + dir * (length / 2.0) - normal * (RAMP_THICKNESS / 2.0),
                    half: Vec3::new(
                        CELL / 2.0 - WALL_THICKNESS / 2.0,
                        RAMP_THICKNESS / 2.0,
                        length / 2.0,
                    ),
                    angle,
                }
            })
            .collect()
    }

    /// Мебель всех этажей по порядку: этаж за этажом, на каждом сначала у
    /// стен ([`crate::furniture::furnish`]), потом ряды стеллажей посреди залов. Номер вещи в
    /// этом списке = номер хранилища для лута.
    pub fn furniture(&self) -> Vec<Furniture> {
        self.furniture_with(FurnitureCatalog::builtin())
    }

    pub fn furniture_with(&self, catalog: &FurnitureCatalog) -> Vec<Furniture> {
        let mut out = Vec::new();
        for (i, plan) in self.floors.iter().enumerate() {
            let y = i as f32 * STOREY;
            let start = out.len();
            out.extend(crate::furniture::furnish_with(plan, catalog));
            for (r, room) in plan.rooms.iter().enumerate() {
                if let Some(key) = island_kind(room.kind)
                    && let Some(kind) = catalog.find(key)
                {
                    islands(plan, r as u8, kind, catalog, &mut out, start);
                }
            }
            for f in &mut out[start..] {
                f.y = y;
            }
        }
        out
    }
}

/// Обычный дом как здание в один этаж.
pub fn house_building(seed: u64) -> Building {
    Building {
        kind: BuildingKind::House,
        seed,
        floors: vec![generate_house(seed)],
        stairs: Vec::new(),
    }
}

/// Размер здания в клетках (вдоль фасада, вглубь), если на месте
/// `max_w` × `max_d` клеток оно помещается; иначе `None`.
pub fn pick_size(kind: BuildingKind, seed: u64, max_w: u32, max_d: u32) -> Option<(u32, u32)> {
    let mut rng = Rng::new(mix(seed ^ SPECIAL_SALT ^ 0x5157));
    let (w, d) = match kind {
        BuildingKind::House => return None,
        BuildingKind::Shop(_) => (rng.range(5, 8), rng.range(5, 9)),
        BuildingKind::Warehouse => (rng.range(12, 20), rng.range(8, 14)),
        BuildingKind::Apartments { .. } => (rng.range(6, 8), rng.range(8, 11)),
    };
    let min = match kind {
        BuildingKind::Shop(_) => (5, 5),
        BuildingKind::Warehouse => (10, 7),
        _ => (6, 8),
    };
    let (w, d) = (w.min(max_w), d.min(max_d));
    (w >= min.0 && d >= min.1).then_some((w, d))
}

/// Строит особое здание по зерну и размеру в клетках (из [`pick_size`]).
pub fn generate(kind: BuildingKind, seed: u64, w: u32, d: u32) -> Building {
    let mut rng = Rng::new(mix(seed ^ SPECIAL_SALT));
    match kind {
        BuildingKind::House => house_building(seed),
        BuildingKind::Shop(shop) => Building {
            kind,
            seed,
            floors: vec![shop_floor(&mut rng, seed, shop, w, d)],
            stairs: Vec::new(),
        },
        BuildingKind::Warehouse => Building {
            kind,
            seed,
            floors: vec![warehouse_floor(&mut rng, seed, w, d)],
            stairs: Vec::new(),
        },
        BuildingKind::Apartments { floors } => apartments(&mut rng, seed, floors as u32, w, d),
    }
}

/// План этажа из прямоугольных комнат: клетки и стены снаружи и между
/// разными комнатами.
fn new_plan(seed: u64, width: u32, depth: u32, rooms: Vec<Room>) -> HousePlan {
    let mut cells = vec![None; (width * depth) as usize];
    for (i, room) in rooms.iter().enumerate() {
        let r = room.rect;
        for z in r.z0..r.z1 {
            for x in r.x0..r.x1 {
                cells[(z * width + x) as usize] = Some(i as u8);
            }
        }
    }
    let mut plan = HousePlan {
        seed,
        width,
        depth,
        rooms,
        cells,
        edges_x: vec![Edge::None; ((width + 1) * depth) as usize],
        edges_z: vec![Edge::None; (width * (depth + 1)) as usize],
    };
    for z in 0..depth {
        for x in 0..=width {
            if plan.room_at(x as i64 - 1, z as i64) != plan.room_at(x as i64, z as i64) {
                set_x(&mut plan, x, z, Edge::Wall);
            }
        }
    }
    for z in 0..=depth {
        for x in 0..width {
            if plan.room_at(x as i64, z as i64 - 1) != plan.room_at(x as i64, z as i64) {
                set_z(&mut plan, x, z, Edge::Wall);
            }
        }
    }
    plan
}

fn set_x(plan: &mut HousePlan, x: u32, z: u32, e: Edge) {
    plan.edges_x[(z * (plan.width + 1) + x) as usize] = e;
}

fn set_z(plan: &mut HousePlan, x: u32, z: u32, e: Edge) {
    plan.edges_z[(z * plan.width + x) as usize] = e;
}

/// Магазин: торговый зал спереди, подсобка сзади во всю ширину.
fn shop_floor(rng: &mut Rng, seed: u64, shop: ShopKind, w: u32, d: u32) -> HousePlan {
    let back = if d >= 8 { 3 } else { 2 };
    let hall = Rect { x0: 0, z0: 0, x1: w, z1: d - back };
    let store = Rect { x0: 0, z0: d - back, x1: w, z1: d };
    let mut plan = new_plan(
        seed,
        w,
        d,
        vec![
            Room { kind: shop.room(), rect: hall },
            Room { kind: RoomKind::Backroom, rect: store },
        ],
    );
    let door = if w % 2 == 0 && rng.chance(50) { w / 2 - 1 } else { w / 2 };
    set_z(&mut plan, door, 0, Edge::FrontDoor);
    let edges = shared_edges(&plan, 0, 1);
    put_door(rng, &mut plan, &edges);
    place_windows(&mut plan);
    // Окна зала только на фасаде: вдоль боковых стен стеллажи.
    no_side_windows(&mut plan, 0);
    // Витрина во весь фасад.
    for x in 0..w {
        if x != door {
            set_z(&mut plan, x, 0, Edge::Window);
        }
    }
    plan
}

/// Склад: зал во всю глубину с воротами на фасаде, сбоку полоса в три
/// клетки: контора у фасада (вход) и подсобка за ней.
fn warehouse_floor(rng: &mut Rng, seed: u64, w: u32, d: u32) -> HousePlan {
    let side = 3;
    let left = rng.chance(50);
    let (ox, sx0, sx1) = if left { (0, side, w) } else { (w - side, 0, w - side) };
    let office_d = 4;
    let mut plan = new_plan(
        seed,
        w,
        d,
        vec![
            Room { kind: RoomKind::Storage, rect: Rect { x0: sx0, z0: 0, x1: sx1, z1: d } },
            Room { kind: RoomKind::Office, rect: Rect { x0: ox, z0: 0, x1: ox + side, z1: office_d } },
            Room { kind: RoomKind::Backroom, rect: Rect { x0: ox, z0: office_d, x1: ox + side, z1: d } },
        ],
    );
    set_z(&mut plan, ox + 1, 0, Edge::FrontDoor);
    // Двое ворот рядом посередине фасада зала.
    let gate = sx0 + (sx1 - sx0) / 2 - 1;
    set_z(&mut plan, gate, 0, Edge::Gate);
    set_z(&mut plan, gate + 1, 0, Edge::Gate);
    for (a, b) in [(1, 0), (2, 0)] {
        let edges = shared_edges(&plan, a, b);
        put_door(rng, &mut plan, &edges);
    }
    place_windows(&mut plan);
    no_side_windows(&mut plan, 0);
    plan
}

/// Окна комнаты `room` не на фасаде (z = 0) снова становятся стенами.
fn no_side_windows(plan: &mut HousePlan, room: u8) {
    let r = plan.rooms[room as usize].rect;
    for z in r.z0..r.z1 {
        for x in [r.x0, r.x1] {
            if plan.edge_x(x, z) == Edge::Window {
                set_x(plan, x, z, Edge::Wall);
            }
        }
    }
    for x in r.x0..r.x1 {
        if r.z1 <= plan.depth && plan.edge_z(x, r.z1) == Edge::Window {
            set_z(plan, x, r.z1, Edge::Wall);
        }
    }
}

/// Комнаты квартиры по площади, как в обычном доме.
fn apartment_program(area: u32) -> Vec<RoomKind> {
    let mut p = Vec::new();
    if area >= 30 {
        p.push(RoomKind::Hall);
    }
    p.extend([RoomKind::Living, RoomKind::Kitchen, RoomKind::Bathroom]);
    let bedrooms = 1 + (area >= 30) as usize + (area >= 45) as usize;
    p.extend(std::iter::repeat_n(RoomKind::Bedroom, bedrooms));
    p
}

/// Двери внутри квартиры: от комнаты у входа каждый раз лучшая дверь в ещё
/// закрытую комнату этой квартиры (как в обычном доме).
fn connect(rng: &mut Rng, plan: &mut HousePlan, entrance: u8, members: &[u8]) {
    let mut open = vec![entrance];
    loop {
        let mut best: Option<(i32, u8, u8)> = None;
        for &a in &open {
            for &b in members {
                if open.contains(&b) || shared_edges(plan, a, b).is_empty() {
                    continue;
                }
                let (ka, kb) = (plan.rooms[a as usize].kind, plan.rooms[b as usize].kind);
                let mut score = 4 * ka.hub();
                score += match (ka, kb) {
                    (RoomKind::Bedroom, RoomKind::Bedroom) => -40,
                    (RoomKind::Kitchen, RoomKind::Bathroom) => -20,
                    (RoomKind::Bedroom, RoomKind::Bathroom) => -10,
                    (RoomKind::Bathroom, _) => -30,
                    _ => 0,
                };
                score += rng.range(0, 3) as i32;
                if best.is_none_or(|(s, _, _)| score > s) {
                    best = Some((score, a, b));
                }
            }
        }
        let Some((_, a, b)) = best else { break };
        let edges = shared_edges(plan, a, b);
        put_door(rng, plan, &edges);
        open.push(b);
    }
}

/// Многоэтажка: на каждом этаже лестничная клетка (комната 0) и две квартиры.
fn apartments(rng: &mut Rng, seed: u64, floors: u32, w: u32, d: u32) -> Building {
    // Лестница слева или справа, столбцы sx и sx + 1, ряды 0..4: ряд 0
    // площадка у фасада, ряды 1–2 марши, ряд 3 площадка сзади.
    let sx = if rng.chance(50) { 0 } else { w - 2 };
    let small = if sx == 0 {
        Rect { x0: 2, z0: 0, x1: w, z1: 4 }
    } else {
        Rect { x0: 0, z0: 0, x1: w - 2, z1: 4 }
    };
    let big = Rect { x0: 0, z0: 4, x1: w, z1: d };
    let stairs: Vec<Stair> = (0..floors.saturating_sub(1))
        .map(|f| Stair {
            x: if f % 2 == 0 { sx } else { sx + 1 },
            z0: 1,
            z1: 3,
            floor: f,
            up_to_back: f % 2 == 0,
        })
        .collect();
    let mut plans = Vec::new();
    for f in 0..floors {
        let fseed = mix(seed ^ SPECIAL_SALT ^ (f as u64 + 1).wrapping_mul(0x9E37_79B9));
        let mut frng = Rng::new(fseed);
        let mut rooms = vec![Room {
            kind: RoomKind::Stairs,
            rect: Rect { x0: sx, z0: 0, x1: sx + 2, z1: 4 },
        }];
        let first_small = rooms.len();
        split(&mut frng, small, &apartment_program(small.area()), &mut rooms);
        let first_big = rooms.len();
        split(&mut frng, big, &apartment_program(big.area()), &mut rooms);
        let n = rooms.len();
        let mut plan = new_plan(fseed, w, d, rooms);

        // Вход в квартиру с площадки (не с марша): лучше в прихожую.
        for (members, landing_only) in [
            ((first_small..first_big).map(|i| i as u8).collect::<Vec<_>>(), true),
            ((first_big..n).map(|i| i as u8).collect::<Vec<_>>(), false),
        ] {
            let prefer = [RoomKind::Hall, RoomKind::Living, RoomKind::Kitchen, RoomKind::Bedroom];
            let entry = prefer.iter().find_map(|k| {
                members.iter().copied().find(|&r| {
                    plan.rooms[r as usize].kind == *k
                        && shared_edges(&plan, 0, r)
                            .iter()
                            .any(|&(_, _, z)| !landing_only || z == 0 || z == 3)
                })
            });
            let entry = entry.or_else(|| {
                members.iter().copied().find(|&r| {
                    shared_edges(&plan, 0, r)
                        .iter()
                        .any(|&(_, _, z)| !landing_only || z == 0 || z == 3)
                })
            });
            if let Some(entry) = entry {
                let edges: Vec<_> = shared_edges(&plan, 0, entry)
                    .into_iter()
                    .filter(|&(_, _, z)| !landing_only || z == 0 || z == 3)
                    .collect();
                put_door(&mut frng, &mut plan, &edges);
                connect(&mut frng, &mut plan, entry, &members);
            }
        }
        place_windows(&mut plan);

        // Фасад лестничной клетки: внизу вход и окно, выше два окна.
        let (inner, outer) = if sx == 0 { (sx + 1, sx) } else { (sx, sx + 1) };
        set_z(&mut plan, outer, 0, Edge::Window);
        set_z(&mut plan, inner, 0, if f == 0 { Edge::FrontDoor } else { Edge::Window });

        // Перила вокруг маршей и проёмов, кроме того края, откуда на марш
        // заходят или куда с него выходят.
        #[derive(PartialEq)]
        enum Spot {
            Floor,
            Hole(bool),
            Ramp(bool),
        }
        let spot = |c: u32| {
            if let Some(s) = stairs.iter().find(|s| s.floor + 1 == f && s.x == c) {
                Spot::Hole(s.up_to_back)
            } else if let Some(s) = stairs.iter().find(|s| s.floor == f && s.x == c) {
                Spot::Ramp(s.up_to_back)
            } else {
                Spot::Floor
            }
        };
        let (a, b) = (spot(sx), spot(sx + 1));
        if a != Spot::Floor || b != Spot::Floor {
            for z in 1..3 {
                set_x(&mut plan, sx + 1, z, Edge::Railing);
            }
        }
        for (c, s) in [(sx, a), (sx + 1, b)] {
            // Открыт ли край к площадке у фасада (ряд 0) и сзади (ряд 3).
            let (front, back) = match s {
                Spot::Floor => (true, true),
                // Проём: марш снизу выходит сюда своим верхним концом.
                Spot::Hole(up_to_back) => (!up_to_back, up_to_back),
                // Марш вверх: заходят с нижнего конца.
                Spot::Ramp(up_to_back) => (up_to_back, !up_to_back),
            };
            if !front {
                set_z(&mut plan, c, 1, Edge::Railing);
            }
            if !back {
                set_z(&mut plan, c, 3, Edge::Railing);
            }
        }
        plans.push(plan);
    }
    Building {
        kind: BuildingKind::Apartments { floors: floors as u8 },
        seed,
        floors: plans,
        stairs,
    }
}

/// Какие стеллажи ставить рядами посреди зала.
fn island_kind(room: RoomKind) -> Option<&'static str> {
    Some(match room {
        RoomKind::Grocery => "grocery_shelf",
        RoomKind::Pharmacy => "pharmacy_shelf",
        RoomKind::Clothing => "clothes_rack",
        RoomKind::Hardware => "hardware_shelf",
        RoomKind::Storage => "pallet_rack",
        _ => return None,
    })
}

/// Ряды стеллажей посреди комнаты: от фасада вглубь, с проходами между
/// рядами и вдоль стен, не перед дверями и не на мебели у стен (она в
/// `out[from..]`). Целые числа, шаг 0,1 м, как в [`crate::furniture`].
fn islands(
    plan: &HousePlan,
    room: u8,
    kind: u16,
    catalog: &FurnitureCatalog,
    out: &mut Vec<Furniture>,
    from: usize,
) {
    const U: f32 = 0.1;
    let to_u = |m: f32| (m / U).round() as i32;
    let r = plan.rooms[room as usize].rect;
    let def = &catalog.kinds[kind as usize];
    let (along, deep, height) = (to_u(def.size.0), to_u(def.size.1), def.size.2);
    let storage = plan.rooms[room as usize].kind == RoomKind::Storage;
    // Проход вдоль стен (за мебелью у стен) и у фасада, шагов.
    let (side, front, back, aisle) = if storage { (22, 50, 22, 28) } else { (20, 28, 20, 16) };
    let half_wall = to_u(WALL_THICKNESS / 2.0);
    let cell = to_u(CELL);
    let (x0, x1) = (r.x0 as i32 * cell + half_wall + side, r.x1 as i32 * cell - half_wall - side);
    let (z0, z1) = (r.z0 as i32 * cell + half_wall + front, r.z1 as i32 * cell - half_wall - back);
    if x1 - x0 < deep || z1 - z0 < along {
        return;
    }
    // Двери и ворота в стенах комнаты: перед ними ряды не ставятся.
    let mut doors: Vec<(i32, i32)> = Vec::new();
    for x in r.x0..r.x1 {
        for z in [r.z0, r.z1] {
            if plan.edge_z(x, z).passable() && plan.edge_z(x, z) != Edge::None {
                doors.push((x as i32 * cell, (x + 1) as i32 * cell));
            }
        }
    }
    let taken: Vec<[i32; 4]> = out[from..]
        .iter()
        .map(|f| {
            [
                to_u(f.x - f.size_x / 2.0),
                to_u(f.z - f.size_z / 2.0),
                to_u(f.x + f.size_x / 2.0),
                to_u(f.z + f.size_z / 2.0),
            ]
        })
        .collect();
    let rows = (x1 - x0 + aisle) / (deep + aisle);
    if rows <= 0 {
        return;
    }
    // Ряды по центру зала.
    let used = rows * deep + (rows - 1) * aisle;
    let start = x0 + (x1 - x0 - used) / 2;
    let units = (z1 - z0) / along;
    let zs = z0 + (z1 - z0 - units * along) / 2;
    for k in 0..rows {
        let rx0 = start + k * (deep + aisle);
        let rx1 = rx0 + deep;
        if doors.iter().any(|&(a, b)| rx0 < b + 6 && a - 6 < rx1) {
            continue;
        }
        for u in 0..units {
            let a = [rx0, zs + u * along, rx1, zs + (u + 1) * along];
            let hit = taken
                .iter()
                .any(|t| a[0] < t[2] && t[0] < a[2] && a[1] < t[3] && t[1] < a[3]);
            if hit {
                continue;
            }
            out.push(Furniture {
                kind,
                x: (a[0] + a[2]) as f32 * U / 2.0,
                z: (a[1] + a[3]) as f32 * U / 2.0,
                y: 0.0,
                size_x: (a[2] - a[0]) as f32 * U,
                size_z: (a[3] - a[1]) as f32 * U,
                height,
                front: if k % 2 == 0 { (1, 0) } else { (-1, 0) },
            });
        }
    }
}

/// Что не так со зданием (пусто = всё в порядке): наружные стены закрыты,
/// на первом этаже один вход, на каждом этаже до всех комнат можно дойти
/// (на первом от входа, выше от лестничной клетки).
pub fn problems(b: &Building) -> Vec<String> {
    let mut out = Vec::new();
    for (f, plan) in b.floors.iter().enumerate() {
        let (w, d) = (plan.width, plan.depth);
        let mut front_doors = 0;
        for z in 0..d {
            for x in 0..=w {
                let (l, r) = (plan.room_at(x as i64 - 1, z as i64), plan.room_at(x as i64, z as i64));
                let e = plan.edge_x(x, z);
                if l.is_some() != r.is_some() && !matches!(e, Edge::Wall | Edge::Window) {
                    out.push(format!("этаж {f}: дыра в наружной стене x={x} z={z}"));
                }
                if l != r && e == Edge::None {
                    out.push(format!("этаж {f}: нет стены между комнатами x={x} z={z}"));
                }
            }
        }
        for z in 0..=d {
            for x in 0..w {
                let (a, c) = (plan.room_at(x as i64, z as i64 - 1), plan.room_at(x as i64, z as i64));
                let e = plan.edge_z(x, z);
                let border = a.is_some() != c.is_some();
                if border && !matches!(e, Edge::Wall | Edge::Window | Edge::FrontDoor | Edge::Gate) {
                    out.push(format!("этаж {f}: дыра в наружной стене x={x} z={z}"));
                }
                if a != c && e == Edge::None {
                    out.push(format!("этаж {f}: нет стены между комнатами x={x} z={z}"));
                }
                front_doors += (e == Edge::FrontDoor) as u32;
            }
        }
        if f == 0 && front_doors != 1 {
            out.push(format!("входных дверей {front_doors}, нужна одна"));
        }
        if f > 0 && front_doors != 0 {
            out.push(format!("этаж {f}: входная дверь не на первом этаже"));
        }
        // Обход от входа (первый этаж) или от лестничной клетки.
        let mut seen = vec![false; (w * d) as usize];
        let mut stack: Vec<(u32, u32)> = Vec::new();
        for z in 0..d {
            for x in 0..w {
                let stairs = plan
                    .room_at(x as i64, z as i64)
                    .is_some_and(|r| plan.rooms[r as usize].kind == RoomKind::Stairs);
                let door = z == 0 && f == 0 && matches!(plan.edge_z(x, 0), Edge::FrontDoor | Edge::Gate);
                if door || (f > 0 && stairs) {
                    stack.push((x, z));
                }
            }
        }
        while let Some((x, z)) = stack.pop() {
            let i = (z * w + x) as usize;
            if seen[i] {
                continue;
            }
            seen[i] = true;
            let mut go = |nx: i64, nz: i64, edge: Edge| {
                if edge.passable() && plan.room_at(nx, nz).is_some() {
                    stack.push((nx as u32, nz as u32));
                }
            };
            go(x as i64 - 1, z as i64, plan.edge_x(x, z));
            go(x as i64 + 1, z as i64, plan.edge_x(x + 1, z));
            go(x as i64, z as i64 - 1, plan.edge_z(x, z));
            go(x as i64, z as i64 + 1, plan.edge_z(x, z + 1));
        }
        for (i, room) in plan.rooms.iter().enumerate() {
            let r = room.rect;
            if !seen[(r.z0 * w + r.x0) as usize] {
                out.push(format!("этаж {f}: в комнату {i} ({:?}) не попасть", room.kind));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds() -> Vec<BuildingKind> {
        let mut k: Vec<BuildingKind> = ShopKind::ALL.iter().map(|&s| BuildingKind::Shop(s)).collect();
        k.push(BuildingKind::Warehouse);
        for floors in 2..=5 {
            k.push(BuildingKind::Apartments { floors });
        }
        k
    }

    #[test]
    fn codes_round_trip() {
        for k in kinds().into_iter().chain([BuildingKind::House]) {
            assert_eq!(BuildingKind::from_code(k.code()), Some(k));
        }
    }

    /// Сотни зданий каждого вида без ошибок плана, одинаковые при повторе.
    #[test]
    fn buildings_are_valid() {
        for kind in kinds() {
            for seed in 0..300u64 {
                let Some((w, d)) = pick_size(kind, seed, 30, 30) else {
                    panic!("{kind:?} {seed}: не нашёлся размер");
                };
                let b = generate(kind, seed, w, d);
                assert_eq!(b, generate(kind, seed, w, d));
                let p = problems(&b);
                assert!(p.is_empty(), "{kind:?} {seed} {w}×{d}: {p:?}");
                assert_eq!(b.floors.len() as u32, kind.floors());
                assert_eq!(b.stairs.len() as u32, kind.floors() - 1);
                // В каждой квартире есть ванная и гостиная.
                if let BuildingKind::Apartments { .. } = kind {
                    for plan in &b.floors {
                        let living = plan.rooms.iter().filter(|r| r.kind == RoomKind::Living).count();
                        assert_eq!(living, 2, "{seed}: гостиных {living}");
                    }
                }
            }
        }
    }

    /// Марш начинается на полу своего этажа и кончается на полу следующего,
    /// а над ним в полу проём.
    #[test]
    fn stairs_connect_floors() {
        let b = generate(BuildingKind::Apartments { floors: 4 }, 7, 7, 9);
        for (s, r) in b.stairs.iter().zip(b.ramps()) {
            let rot = glam::Quat::from_rotation_x(r.angle);
            let top = |sz: f32| r.center + rot * Vec3::new(0.0, r.half.y, sz * r.half.z);
            let (a, c) = (top(-1.0), top(1.0));
            let (lo, hi) = if a.y < c.y { (a, c) } else { (c, a) };
            let y0 = s.floor as f32 * STOREY;
            assert!((lo.y - y0).abs() < 1e-3 && (hi.y - y0 - STOREY).abs() < 1e-3, "{lo} {hi}");
            for z in s.z0..s.z1 {
                assert!(b.hole(s.floor + 1, s.x, z));
            }
            assert!(r.angle.abs().to_degrees() < 45.0);
        }
    }

    /// Мебель в своих комнатах и не пересекается; у магазинов и складов есть
    /// ряды стеллажей посреди зала.
    #[test]
    fn furniture_fits() {
        let c = FurnitureCatalog::builtin();
        for kind in kinds() {
            let mut islands = 0;
            for seed in 0..60u64 {
                let (w, d) = pick_size(kind, seed, 30, 30).unwrap();
                let b = generate(kind, seed, w, d);
                let f = b.furniture();
                assert_eq!(f, b.furniture());
                for (i, a) in f.iter().enumerate() {
                    let plan = &b.floors[(a.y / STOREY).round() as usize];
                    let cell = |x: f32, z: f32| plan.room_at((x / CELL).floor() as i64, (z / CELL).floor() as i64);
                    let room = cell(a.x, a.z);
                    assert!(room.is_some());
                    let (hx, hz) = (a.size_x / 2.0 - 0.01, a.size_z / 2.0 - 0.01);
                    for (dx, dz) in [(-hx, -hz), (hx, -hz), (hx, hz), (-hx, hz)] {
                        assert_eq!(cell(a.x + dx, a.z + dz), room, "{kind:?} {seed}: {}", c.kinds[a.kind as usize].key);
                    }
                    for o in &f[i + 1..] {
                        if o.y != a.y {
                            continue;
                        }
                        let apart = (a.x - o.x).abs() * 2.0 >= a.size_x + o.size_x - 1e-3
                            || (a.z - o.z).abs() * 2.0 >= a.size_z + o.size_z - 1e-3;
                        assert!(apart, "{kind:?} {seed}: мебель пересекается");
                    }
                }
                let island = island_kind(b.floors[0].rooms[0].kind).and_then(|k| c.find(k));
                islands += f.iter().filter(|x| Some(x.kind) == island).count();
            }
            if !matches!(kind, BuildingKind::Apartments { .. }) {
                assert!(islands > 60, "{kind:?}: мало стеллажей {islands}");
            }
        }
    }
}
