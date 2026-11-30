//! План дома.
//!
//! Этаж это сетка клеток [`CELL`] × [`CELL`] м. Между соседними клетками
//! лежит ребро: пусто (одна комната), стена, дверь, окно или входная дверь.
//! Комнаты прямоугольные, у каждой свой тип. Дом строится целиком по зерну:
//! одно зерно = один и тот же дом на сервере, у клиента и в предпросмотре.
//!
//! Как строится:
//! 1. Контур: прямоугольник, иногда буква Г (у прямоугольника срезан задний
//!    угол).
//! 2. Список комнат по площади: гостиная, кухня, ванная, спальни, в большом
//!    доме ещё прихожая.
//! 3. Контур делится на комнаты пополам и ещё раз пополам (по площади
//!    комнат), прихожая и гостиная ближе к фасаду.
//! 4. Рёбра: снаружи и между разными комнатами стена.
//! 5. Входная дверь в фасаде (сторона z = 0), в прихожую или гостиную.
//! 6. Двери: от входа по одной двери в каждую следующую комнату, лучше всего
//!    через прихожую и гостиную, спальня из спальни в последнюю очередь.
//! 7. Окна во внешних стенах всех комнат, кроме прихожей; в ванной одно.
//!
//! Координаты: клетка (x, z), x вдоль фасада, z вглубь дома. Фасад на z = 0.
//! Только целые числа и свой [`Rng`], без чисел с плавающей точкой.

use glam::Vec3;

use crate::noise::{Rng, mix};

/// Сторона клетки, м.
pub const CELL: f32 = 2.0;
/// Высота стен этажа, м.
pub const WALL_HEIGHT: f32 = 2.8;
/// Толщина стен, м.
pub const WALL_THICKNESS: f32 = 0.2;
/// Толщина пола, м.
pub const FLOOR_THICKNESS: f32 = 0.2;
/// Проём двери: ширина и высота, м.
pub const DOOR_WIDTH: f32 = 1.0;
pub const DOOR_HEIGHT: f32 = 2.1;
/// Окно: ширина, низ и верх, м.
pub const WINDOW_WIDTH: f32 = 1.2;
pub const WINDOW_SILL: f32 = 0.9;
pub const WINDOW_TOP: f32 = 2.1;
/// Ворота склада: высота проёма, м (ширина во всю клетку).
pub const GATE_HEIGHT: f32 = 2.4;
/// Перила у лестницы, м.
pub const RAILING_HEIGHT: f32 = 1.0;
/// Высота этажа от пола до пола, м.
pub const STOREY: f32 = WALL_HEIGHT + FLOOR_THICKNESS;

/// Добавка к зерну, чтобы дом не повторял рельеф с тем же зерном.
const HOUSE_SALT: u64 = 0x486F_7573_6531;
/// Наименьшая сторона комнаты, клеток.
const MIN_ROOM: u32 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RoomKind {
    Hall,
    Living,
    Kitchen,
    Bedroom,
    Bathroom,
    // Комнаты особых зданий ([`crate::special`]).
    /// Торговый зал продуктового магазина.
    Grocery,
    /// Торговый зал аптеки.
    Pharmacy,
    /// Торговый зал магазина одежды.
    Clothing,
    /// Торговый зал хозяйственного магазина.
    Hardware,
    /// Подсобка магазина.
    Backroom,
    /// Зал склада.
    Storage,
    /// Контора склада.
    Office,
    /// Лестничная клетка многоэтажки.
    Stairs,
}

impl RoomKind {
    /// Доля площади дома, которую комната просит (в процентах).
    fn weight(self) -> u32 {
        match self {
            RoomKind::Hall => 6,
            RoomKind::Living => 30,
            RoomKind::Kitchen => 18,
            RoomKind::Bedroom => 16,
            RoomKind::Bathroom => 8,
            _ => 10,
        }
    }

    /// Какую комнату оставить, если на все не хватает места (меньше = важнее).
    fn priority(self) -> u32 {
        match self {
            RoomKind::Living => 0,
            RoomKind::Bathroom => 1,
            RoomKind::Kitchen => 2,
            RoomKind::Bedroom => 3,
            RoomKind::Hall => 4,
            _ => 5,
        }
    }

    /// Насколько хорошо заходить в другие комнаты из этой.
    pub(crate) fn hub(self) -> i32 {
        match self {
            RoomKind::Hall => 10,
            RoomKind::Living => 6,
            RoomKind::Kitchen => 2,
            _ => 0,
        }
    }
}

/// Что лежит на ребре между двумя клетками.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    /// Ничего: обе клетки в одной комнате или обе снаружи.
    None,
    Wall,
    Door,
    Window,
    /// Входная дверь, снаружи внутрь.
    FrontDoor,
    /// Ворота склада: проём во всю клетку высотой [`GATE_HEIGHT`].
    Gate,
    /// Перила у проёма лестницы высотой [`RAILING_HEIGHT`].
    Railing,
}

impl Edge {
    /// Можно ли пройти сквозь ребро.
    pub fn passable(self) -> bool {
        matches!(self, Edge::None | Edge::Door | Edge::FrontDoor | Edge::Gate)
    }
}

/// Прямоугольник клеток: от (x0, z0) включительно до (x1, z1) не включая.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x0: u32,
    pub z0: u32,
    pub x1: u32,
    pub z1: u32,
}

impl Rect {
    pub fn width(&self) -> u32 {
        self.x1 - self.x0
    }
    pub fn depth(&self) -> u32 {
        self.z1 - self.z0
    }
    pub fn area(&self) -> u32 {
        self.width() * self.depth()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Room {
    pub kind: RoomKind,
    pub rect: Rect,
}

/// План одноэтажного дома.
#[derive(Clone, Debug, PartialEq)]
pub struct HousePlan {
    pub seed: u64,
    /// Клеток вдоль фасада (X) и вглубь (Z).
    pub width: u32,
    pub depth: u32,
    pub rooms: Vec<Room>,
    /// Номер комнаты в каждой клетке (`None` = снаружи), строка за строкой по Z.
    pub cells: Vec<Option<u8>>,
    /// Рёбра на линиях x = const: `(width + 1) * depth`, номер `z * (width + 1) + x`,
    /// ребро между клетками (x − 1, z) и (x, z).
    pub edges_x: Vec<Edge>,
    /// Рёбра на линиях z = const: `width * (depth + 1)`, номер `z * width + x`,
    /// ребро между клетками (x, z − 1) и (x, z).
    pub edges_z: Vec<Edge>,
}

impl HousePlan {
    /// Комната в клетке; за пределами сетки снаружи.
    pub fn room_at(&self, x: i64, z: i64) -> Option<u8> {
        if x < 0 || z < 0 || x >= self.width as i64 || z >= self.depth as i64 {
            return None;
        }
        self.cells[(z as u32 * self.width + x as u32) as usize]
    }

    pub fn edge_x(&self, x: u32, z: u32) -> Edge {
        self.edges_x[(z * (self.width + 1) + x) as usize]
    }

    pub fn edge_z(&self, x: u32, z: u32) -> Edge {
        self.edges_z[(z * self.width + x) as usize]
    }

    /// Размер дома, м: вдоль фасада и вглубь.
    pub fn size_m(&self) -> (f32, f32) {
        (self.width as f32 * CELL, self.depth as f32 * CELL)
    }
}

/// Сколько раз пробовать дом заново, если не все комнаты поместились.
const ATTEMPTS: u64 = 16;

/// Строит дом по зерну.
pub fn generate_house(seed: u64) -> HousePlan {
    let mut last = None;
    for attempt in 0..ATTEMPTS {
        let (plan, complete) = try_house(seed, attempt);
        if complete {
            return plan;
        }
        last = Some(plan);
    }
    last.expect("хотя бы одна попытка")
}

/// Одна попытка: дом и поместились ли все комнаты из списка.
fn try_house(seed: u64, attempt: u64) -> (HousePlan, bool) {
    let mut rng = Rng::new(mix(seed ^ HOUSE_SALT ^ attempt.wrapping_mul(0x9E37_79B9)));
    let width = rng.range(5, 9);
    let depth = rng.range(4, 7);

    // 1. Контур: один или два прямоугольника, передний во всю ширину.
    let mut parts = vec![Rect { x0: 0, z0: 0, x1: width, z1: depth }];
    if width >= 6 && depth >= 5 && rng.chance(45) {
        let cut_w = rng.range(MIN_ROOM, width / 2);
        let cut_d = rng.range(MIN_ROOM, depth - 3);
        let front = Rect { x0: 0, z0: 0, x1: width, z1: depth - cut_d };
        let wing = if rng.chance(50) {
            Rect { x0: 0, z0: depth - cut_d, x1: width - cut_w, z1: depth }
        } else {
            Rect { x0: cut_w, z0: depth - cut_d, x1: width, z1: depth }
        };
        parts = vec![front, wing];
    }
    let area: u32 = parts.iter().map(Rect::area).sum();

    // 2. Список комнат, сначала те, что ближе к фасаду.
    let mut program = Vec::new();
    if area >= 30 {
        program.push(RoomKind::Hall);
    }
    program.push(RoomKind::Living);
    program.push(RoomKind::Kitchen);
    program.push(RoomKind::Bathroom);
    let bedrooms = 1 + (area >= 30) as u32 + (area >= 45) as u32;
    program.extend(std::iter::repeat_n(RoomKind::Bedroom, bedrooms as usize));

    // 3. Делим контур на комнаты.
    let mut rooms = Vec::new();
    if parts.len() == 1 {
        split(&mut rng, parts[0], &program, &mut rooms);
    } else {
        // Передней части комнаты из начала списка, задней остальные,
        // по доле площади.
        let total: u32 = program.iter().map(|k| k.weight()).sum();
        let target = total * parts[0].area() / area;
        let mut n = 1;
        let mut acc = program[0].weight();
        while n < program.len() - 1 && acc + program[n].weight() / 2 <= target {
            acc += program[n].weight();
            n += 1;
        }
        split(&mut rng, parts[0], &program[..n], &mut rooms);
        split(&mut rng, parts[1], &program[n..], &mut rooms);
    }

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

    // 4. Стены: снаружи и между разными комнатами.
    for z in 0..depth {
        for x in 0..=width {
            let (a, b) = (plan.room_at(x as i64 - 1, z as i64), plan.room_at(x as i64, z as i64));
            if a != b {
                plan.edges_x[(z * (width + 1) + x) as usize] = Edge::Wall;
            }
        }
    }
    for z in 0..=depth {
        for x in 0..width {
            let (a, b) = (plan.room_at(x as i64, z as i64 - 1), plan.room_at(x as i64, z as i64));
            if a != b {
                plan.edges_z[(z * width + x) as usize] = Edge::Wall;
            }
        }
    }

    // 5. Входная дверь: в фасаде, в прихожую, иначе в гостиную, иначе куда есть.
    let entrance = place_front_door(&mut rng, &mut plan);

    // 6. Двери между комнатами.
    place_doors(&mut rng, &mut plan, entrance);

    // 7. Окна.
    place_windows(&mut plan);

    let complete = plan.rooms.len() == program.len();
    (plan, complete)
}

/// Делит прямоугольник на комнаты из списка: пополам по площади, пока в
/// каждом куске не останется одна комната. Первая половина списка ложится
/// ближе к фасаду (меньшие z) или на случайную сторону по X.
pub(crate) fn split(rng: &mut Rng, rect: Rect, kinds: &[RoomKind], out: &mut Vec<Room>) {
    if kinds.is_empty() {
        return;
    }
    if kinds.len() == 1 {
        out.push(Room { kind: kinds[0], rect });
        return;
    }
    // Делим список там, где вес половин ближе всего.
    let total: u32 = kinds.iter().map(|k| k.weight()).sum();
    let mut best = 1;
    let mut best_diff = u32::MAX;
    let mut acc = 0;
    for i in 1..kinds.len() {
        acc += kinds[i - 1].weight();
        let diff = (2 * acc).abs_diff(total);
        if diff < best_diff {
            best_diff = diff;
            best = i;
        }
    }
    let (first, second) = kinds.split_at(best);
    let w_first: u32 = first.iter().map(|k| k.weight()).sum();

    let can_x = rect.width() >= 2 * MIN_ROOM;
    let can_z = rect.depth() >= 2 * MIN_ROOM;
    let along_x = match (can_x, can_z) {
        (false, false) => {
            // Места не хватает: кусок целиком самой нужной комнате из
            // списка, остальные не строятся (тогда дом пробуется заново).
            let kind = *kinds.iter().min_by_key(|k| k.priority()).unwrap_or(&kinds[0]);
            out.push(Room { kind, rect });
            return;
        }
        (true, false) => true,
        (false, true) => false,
        (true, true) => match rect.width().cmp(&rect.depth()) {
            std::cmp::Ordering::Greater => true,
            std::cmp::Ordering::Less => false,
            std::cmp::Ordering::Equal => rng.chance(50),
        },
    };

    let len = if along_x { rect.width() } else { rect.depth() };
    let mut cut = ((len * w_first * 2 + total) / (2 * total)).clamp(MIN_ROOM, len - MIN_ROOM);
    // Прихожая это коридор: самая узкая полоса.
    if first == [RoomKind::Hall] {
        cut = MIN_ROOM;
    } else if second == [RoomKind::Hall] {
        cut = len - MIN_ROOM;
    }
    if along_x {
        let left = Rect { x1: rect.x0 + cut, ..rect };
        let right = Rect { x0: rect.x0 + cut, ..rect };
        let (a, b) = if rng.chance(50) { (left, right) } else { (right, left) };
        split(rng, a, first, out);
        split(rng, b, second, out);
    } else {
        let front = Rect { z1: rect.z0 + cut, ..rect };
        let back = Rect { z0: rect.z0 + cut, ..rect };
        split(rng, front, first, out);
        split(rng, back, second, out);
    }
}

/// Входная дверь в фасаде. Возвращает комнату за ней.
fn place_front_door(rng: &mut Rng, plan: &mut HousePlan) -> u8 {
    let front: Vec<(u32, u8)> = (0..plan.width)
        .filter_map(|x| plan.room_at(x as i64, 0).map(|r| (x, r)))
        .collect();
    let prefer = [RoomKind::Hall, RoomKind::Living, RoomKind::Kitchen];
    let choice = prefer
        .iter()
        .find_map(|kind| {
            let xs: Vec<u32> = front
                .iter()
                .filter(|(_, r)| plan.rooms[*r as usize].kind == *kind)
                .map(|(x, _)| *x)
                .collect();
            (!xs.is_empty()).then_some(xs)
        })
        .unwrap_or_else(|| front.iter().map(|(x, _)| *x).collect());
    // Ближе к середине комнаты, с небольшим сдвигом.
    let mid = (choice.len() as u32 - 1) / 2;
    let i = if choice.len() >= 3 && rng.chance(50) { mid + 1 } else { mid };
    let x = choice[i as usize];
    plan.edges_z[x as usize] = Edge::FrontDoor;
    plan.room_at(x as i64, 0).expect("у фасада всегда есть комната")
}

/// Общие рёбра двух комнат: (линия по X?, x, z).
pub(crate) fn shared_edges(plan: &HousePlan, a: u8, b: u8) -> Vec<(bool, u32, u32)> {
    let mut out = Vec::new();
    for z in 0..plan.depth {
        for x in 1..plan.width {
            let (l, r) = (plan.room_at(x as i64 - 1, z as i64), plan.room_at(x as i64, z as i64));
            if (l, r) == (Some(a), Some(b)) || (l, r) == (Some(b), Some(a)) {
                out.push((true, x, z));
            }
        }
    }
    for z in 1..plan.depth {
        for x in 0..plan.width {
            let (f, k) = (plan.room_at(x as i64, z as i64 - 1), plan.room_at(x as i64, z as i64));
            if (f, k) == (Some(a), Some(b)) || (f, k) == (Some(b), Some(a)) {
                out.push((false, x, z));
            }
        }
    }
    out
}

pub(crate) fn put_door(rng: &mut Rng, plan: &mut HousePlan, edges: &[(bool, u32, u32)]) {
    let mid = (edges.len() - 1) / 2;
    let i = if edges.len() >= 3 && rng.chance(50) { mid + 1 } else { mid };
    let (on_x, x, z) = edges[i];
    if on_x {
        plan.edges_x[(z * (plan.width + 1) + x) as usize] = Edge::Door;
    } else {
        plan.edges_z[(z * plan.width + x) as usize] = Edge::Door;
    }
}

/// Двери: от комнаты у входа каждый раз открываем лучшую дверь в ещё
/// закрытую комнату, пока не откроются все.
fn place_doors(rng: &mut Rng, plan: &mut HousePlan, entrance: u8) {
    let n = plan.rooms.len();
    let mut open = vec![false; n];
    open[entrance as usize] = true;
    let mut doors: Vec<(u8, u8)> = Vec::new();
    loop {
        let mut best: Option<(i32, u8, u8)> = None;
        for a in 0..n as u8 {
            if !open[a as usize] {
                continue;
            }
            for b in 0..n as u8 {
                if open[b as usize] || shared_edges(plan, a, b).is_empty() {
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
                // Небольшой случайный разброс, чтобы одинаковые дома отличались.
                score += rng.range(0, 3) as i32;
                if best.is_none_or(|(s, _, _)| score > s) {
                    best = Some((score, a, b));
                }
            }
        }
        let Some((_, a, b)) = best else { break };
        let edges = shared_edges(plan, a, b);
        put_door(rng, plan, &edges);
        open[b as usize] = true;
        doors.push((a, b));
    }
    // Кухня с гостиной рядом: дверь между ними, даже если обе уже открыты.
    let find = |kind| plan.rooms.iter().position(|r| r.kind == kind).map(|i| i as u8);
    if let (Some(l), Some(k)) = (find(RoomKind::Living), find(RoomKind::Kitchen)) {
        let edges = shared_edges(plan, l, k);
        if !edges.is_empty() && !doors.contains(&(l, k)) && !doors.contains(&(k, l)) {
            put_door(rng, plan, &edges);
        }
    }
}

/// Окна: во внешних стенах каждой комнаты, кроме прихожей, через одно ребро,
/// начиная со второго от угла комнаты; в ванной одно.
pub(crate) fn place_windows(plan: &mut HousePlan) {
    for room in plan.rooms.clone().iter() {
        if matches!(room.kind, RoomKind::Hall | RoomKind::Stairs) {
            continue;
        }
        // Внешние стены комнаты по сторонам: (линия по X?, x, z).
        let r = room.rect;
        let mut sides: Vec<Vec<(bool, u32, u32)>> = Vec::new();
        let outside_z = |plan: &HousePlan, x: u32, z: u32, dz: i64| {
            plan.room_at(x as i64, z as i64 + dz).is_none()
        };
        let outside_x = |plan: &HousePlan, x: u32, z: u32, dx: i64| {
            plan.room_at(x as i64 + dx, z as i64).is_none()
        };
        sides.push(
            (r.x0..r.x1)
                .filter(|&x| outside_z(plan, x, r.z0, -1))
                .map(|x| (false, x, r.z0))
                .collect(),
        );
        sides.push(
            (r.x0..r.x1)
                .filter(|&x| outside_z(plan, x, r.z1 - 1, 1))
                .map(|x| (false, x, r.z1))
                .collect(),
        );
        sides.push(
            (r.z0..r.z1)
                .filter(|&z| outside_x(plan, r.x0, z, -1))
                .map(|z| (true, r.x0, z))
                .collect(),
        );
        sides.push(
            (r.z0..r.z1)
                .filter(|&z| outside_x(plan, r.x1 - 1, z, 1))
                .map(|z| (true, r.x1, z))
                .collect(),
        );
        let limit = if room.kind == RoomKind::Bathroom { 1 } else { usize::MAX };
        let mut placed = 0;
        for side in sides.iter().filter(|s| !s.is_empty()) {
            // Одно ребро: окно в нём. Длиннее: через одно, начиная со второго.
            let start = if side.len() == 1 { 0 } else { 1 };
            for &(on_x, x, z) in side.iter().skip(start).step_by(2) {
                if placed >= limit {
                    break;
                }
                let slot = if on_x {
                    &mut plan.edges_x[(z * (plan.width + 1) + x) as usize]
                } else {
                    &mut plan.edges_z[(z * plan.width + x) as usize]
                };
                if *slot == Edge::Wall {
                    *slot = Edge::Window;
                    placed += 1;
                }
            }
        }
    }
}

/// Что не так с планом (пусто = всё в порядке). Проверяется в тестах на
/// тысячах зёрен и печатается в предпросмотре.
pub fn problems(plan: &HousePlan) -> Vec<String> {
    let mut out = Vec::new();
    let (w, d) = (plan.width, plan.depth);

    // Внешний контур закрыт: на границе дома только стены, окна и вход.
    let mut front_doors = 0;
    for z in 0..d {
        for x in 0..=w {
            let inside = (plan.room_at(x as i64 - 1, z as i64), plan.room_at(x as i64, z as i64));
            let e = plan.edge_x(x, z);
            if inside.0.is_some() != inside.1.is_some() && !matches!(e, Edge::Wall | Edge::Window) {
                out.push(format!("дыра в наружной стене x={x} z={z}"));
            }
            if inside.0 != inside.1 && e == Edge::None {
                out.push(format!("нет стены между комнатами x={x} z={z}"));
            }
            if e == Edge::FrontDoor {
                front_doors += 1;
            }
        }
    }
    for z in 0..=d {
        for x in 0..w {
            let inside = (plan.room_at(x as i64, z as i64 - 1), plan.room_at(x as i64, z as i64));
            let e = plan.edge_z(x, z);
            let border = inside.0.is_some() != inside.1.is_some();
            if border && !matches!(e, Edge::Wall | Edge::Window | Edge::FrontDoor) {
                out.push(format!("дыра в наружной стене x={x} z={z}"));
            }
            if !border && matches!(e, Edge::FrontDoor | Edge::Window) {
                out.push(format!("вход или окно внутри дома x={x} z={z}"));
            }
            if inside.0 != inside.1 && e == Edge::None {
                out.push(format!("нет стены между комнатами x={x} z={z}"));
            }
            if e == Edge::FrontDoor {
                front_doors += 1;
            }
        }
    }
    if front_doors != 1 {
        out.push(format!("входных дверей {front_doors}, нужна одна"));
    }

    // До каждой клетки можно дойти от входа.
    let n = (w * d) as usize;
    let mut seen = vec![false; n];
    let mut stack: Vec<(u32, u32)> = (0..w)
        .filter(|&x| plan.edge_z(x, 0) == Edge::FrontDoor && plan.room_at(x as i64, 0).is_some())
        .map(|x| (x, 0))
        .collect();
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
            out.push(format!("в комнату {i} ({:?}) не попасть от входа", room.kind));
        }
        if r.width() < MIN_ROOM || r.depth() < MIN_ROOM {
            out.push(format!("комната {i} ({:?}) уже {MIN_ROOM} клеток", room.kind));
        }
    }

    // У каждой комнаты, кроме прихожей, есть окно, если есть наружная стена.
    for (i, room) in plan.rooms.iter().enumerate() {
        if room.kind == RoomKind::Hall {
            continue;
        }
        let r = room.rect;
        let mut outer = false;
        let mut window = false;
        for x in r.x0..r.x1 {
            for (z, dz) in [(r.z0, -1i64), (r.z1, 0)] {
                if plan.room_at(x as i64, z as i64 + dz).is_none() {
                    outer = true;
                    window |= plan.edge_z(x, z) == Edge::Window;
                }
            }
        }
        for z in r.z0..r.z1 {
            for (x, dx) in [(r.x0, -1i64), (r.x1, 0)] {
                if plan.room_at(x as i64 + dx, z as i64).is_none() {
                    outer = true;
                    window |= plan.edge_x(x, z) == Edge::Window;
                }
            }
        }
        if outer && !window {
            out.push(format!("в комнате {i} ({:?}) нет окна", room.kind));
        }
    }
    out
}

// --- Объёмы для игры ---

/// Из чего сделан кусок дома.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PieceKind {
    /// Пол клетки в комнате этого типа.
    Floor(RoomKind),
    Wall,
}

/// Кусок дома: прямоугольный блок. Координаты дома: x вдоль фасада, z вглубь,
/// y вверх от верха пола, угол (0, 0, 0) = левый передний угол дома.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Piece {
    pub kind: PieceKind,
    pub center: Vec3,
    pub half: Vec3,
}

/// Блоки дома: пол каждой клетки и стены по рёбрам (у дверей и окон стена
/// вокруг проёма). Одни и те же блоки для физики и для картинки.
pub fn pieces(plan: &HousePlan) -> Vec<Piece> {
    let mut out = Vec::new();
    let t = WALL_THICKNESS / 2.0;
    for z in 0..plan.depth {
        for x in 0..plan.width {
            if let Some(r) = plan.room_at(x as i64, z as i64) {
                out.push(Piece {
                    kind: PieceKind::Floor(plan.rooms[r as usize].kind),
                    center: Vec3::new((x as f32 + 0.5) * CELL, -FLOOR_THICKNESS / 2.0, (z as f32 + 0.5) * CELL),
                    half: Vec3::new(CELL / 2.0, FLOOR_THICKNESS / 2.0, CELL / 2.0),
                });
            }
        }
    }
    // Стена вдоль ребра: `along` = направление ребра, `at` = начало ребра.
    let mut wall = |at: Vec3, along: Vec3, edge: Edge| {
        let across = Vec3::new(along.z, 0.0, along.x);
        // Отрезок стены по длине ребра [from, to] и по высоте [lo, hi].
        let mut block = |from: f32, to: f32, lo: f32, hi: f32| {
            let mid = at + along * ((from + to) / 2.0) + Vec3::Y * ((lo + hi) / 2.0);
            let half = along * ((to - from) / 2.0) + across * t + Vec3::Y * ((hi - lo) / 2.0);
            out.push(Piece { kind: PieceKind::Wall, center: mid, half: half.abs() });
        };
        // Стены чуть длиннее ребра, чтобы закрыть углы.
        let (a, b) = (-t, CELL + t);
        match edge {
            Edge::None => {}
            Edge::Wall => block(a, b, 0.0, WALL_HEIGHT),
            Edge::Door | Edge::FrontDoor => {
                let side = (CELL - DOOR_WIDTH) / 2.0;
                block(a, side, 0.0, WALL_HEIGHT);
                block(CELL - side, b, 0.0, WALL_HEIGHT);
                block(side, CELL - side, DOOR_HEIGHT, WALL_HEIGHT);
            }
            Edge::Window => {
                let side = (CELL - WINDOW_WIDTH) / 2.0;
                block(a, side, 0.0, WALL_HEIGHT);
                block(CELL - side, b, 0.0, WALL_HEIGHT);
                block(side, CELL - side, 0.0, WINDOW_SILL);
                block(side, CELL - side, WINDOW_TOP, WALL_HEIGHT);
            }
            Edge::Gate => block(a, b, GATE_HEIGHT, WALL_HEIGHT),
            Edge::Railing => block(0.0, CELL, 0.0, RAILING_HEIGHT),
        }
    };
    for z in 0..plan.depth {
        for x in 0..=plan.width {
            let at = Vec3::new(x as f32 * CELL, 0.0, z as f32 * CELL);
            wall(at, Vec3::Z, plan.edge_x(x, z));
        }
    }
    for z in 0..=plan.depth {
        for x in 0..plan.width {
            let at = Vec3::new(x as f32 * CELL, 0.0, z as f32 * CELL);
            wall(at, Vec3::X, plan.edge_z(x, z));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_seed_same_house() {
        assert_eq!(generate_house(7), generate_house(7));
        assert_ne!(generate_house(7), generate_house(8));
    }

    /// Тысячи домов без единой ошибки плана.
    #[test]
    fn plans_are_valid() {
        for seed in 0..3000 {
            let plan = generate_house(seed);
            let p = problems(&plan);
            assert!(p.is_empty(), "дом {seed}: {p:?}");
            assert!(plan.rooms.iter().any(|r| r.kind == RoomKind::Living), "дом {seed} без гостиной");
            assert!(plan.rooms.iter().any(|r| r.kind == RoomKind::Bathroom), "дом {seed} без ванной");
        }
    }

    /// План записан заранее: если генератор поменялся, старые миры получат
    /// другие дома. Тогда отпечаток надо обновить осознанно.
    #[test]
    fn house_is_stable() {
        let plan = generate_house(42);
        let mut h = 0u64;
        let edges = plan.edges_x.iter().chain(&plan.edges_z).map(|e| *e as u64);
        let cells = plan.cells.iter().map(|c| c.map_or(255, |r| r as u64));
        for v in edges.chain(cells) {
            h = mix(h ^ v);
        }
        let kinds: Vec<RoomKind> = plan.rooms.iter().map(|r| r.kind).collect();
        assert_eq!((plan.width, plan.depth), (9, 4));
        assert_eq!(format!("{kinds:?}"), "[Hall, Living, Kitchen, Bathroom, Bedroom, Bedroom]");
        assert_eq!(h, 1055438677940551570);
    }

    #[test]
    fn pieces_inside_house() {
        let plan = generate_house(3);
        let (w, d) = plan.size_m();
        for p in pieces(&plan) {
            let lo = p.center - p.half;
            let hi = p.center + p.half;
            assert!(lo.x >= -WALL_THICKNESS && hi.x <= w + WALL_THICKNESS);
            assert!(lo.z >= -WALL_THICKNESS && hi.z <= d + WALL_THICKNESS);
            assert!(hi.y <= WALL_HEIGHT + 1e-4);
        }
    }
}
