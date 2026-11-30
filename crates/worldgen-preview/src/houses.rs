//! Лист планов домов.

use worldgen::building::{self, CELL, Edge, HousePlan, RoomKind};
use worldgen::furniture::Furniture;
use worldgen::special::Building;

pub fn room_name(kind: RoomKind) -> &'static str {
    match kind {
        RoomKind::Hall => "прихожая",
        RoomKind::Living => "гостиная",
        RoomKind::Kitchen => "кухня",
        RoomKind::Bedroom => "спальня",
        RoomKind::Bathroom => "ванная",
        RoomKind::Grocery => "продукты",
        RoomKind::Pharmacy => "аптека",
        RoomKind::Clothing => "одежда",
        RoomKind::Hardware => "хозтовары",
        RoomKind::Backroom => "подсобка",
        RoomKind::Storage => "склад",
        RoomKind::Office => "контора",
        RoomKind::Stairs => "лестница",
    }
}

pub fn room_color(kind: RoomKind) -> [u8; 3] {
    match kind {
        RoomKind::Hall => [205, 200, 190],
        RoomKind::Living => [236, 214, 160],
        RoomKind::Kitchen => [190, 222, 170],
        RoomKind::Bedroom => [176, 196, 230],
        RoomKind::Bathroom => [160, 214, 214],
        RoomKind::Grocery => [232, 196, 150],
        RoomKind::Pharmacy => [200, 232, 214],
        RoomKind::Clothing => [222, 196, 230],
        RoomKind::Hardware => [214, 200, 170],
        RoomKind::Backroom => [196, 186, 170],
        RoomKind::Storage => [190, 196, 206],
        RoomKind::Office => [226, 222, 196],
        RoomKind::Stairs => [170, 170, 176],
    }
}

/// Пикселей в метре на листе домов.
const HOUSE_SCALE: f32 = 14.0;
/// Сторона клетки листа (план + поля), px.
const HOUSE_TILE: u32 = 290;
/// Домов в строке листа.
const HOUSE_COLUMNS: u32 = 6;

/// Один план на листе: этаж, его мебель, проёмы в полу над маршами и марши
/// (столбец, от, до, вверх вглубь).
pub struct Sheet {
    pub plan: HousePlan,
    pub furniture: Vec<Furniture>,
    pub holes: Vec<(u32, u32)>,
    pub ramps: Vec<(u32, u32, u32, bool)>,
}

/// Лист планов обычных домов.
pub fn draw_houses(plans: &[HousePlan]) -> image::RgbImage {
    let sheets: Vec<Sheet> = plans
        .iter()
        .map(|p| Sheet {
            plan: p.clone(),
            furniture: worldgen::furniture::furnish(p),
            holes: Vec::new(),
            ramps: Vec::new(),
        })
        .collect();
    draw_sheets(&sheets, HOUSE_COLUMNS, HOUSE_TILE, HOUSE_TILE, HOUSE_SCALE)
}

/// Этажи здания по порядку, каждый своим листом.
pub fn building_sheets(b: &Building) -> Vec<Sheet> {
    let furniture = b.furniture();
    b.floors
        .iter()
        .enumerate()
        .map(|(i, plan)| {
            let y = i as f32 * building::STOREY;
            let mut holes = Vec::new();
            for z in 0..plan.depth {
                for x in 0..plan.width {
                    if b.hole(i as u32, x, z) {
                        holes.push((x, z));
                    }
                }
            }
            Sheet {
                plan: plan.clone(),
                furniture: furniture.iter().copied().filter(|f| (f.y - y).abs() < 0.01).collect(),
                holes,
                ramps: b
                    .stairs
                    .iter()
                    .filter(|s| s.floor == i as u32)
                    .map(|s| (s.x, s.z0, s.z1, s.up_to_back))
                    .collect(),
            }
        })
        .collect()
}

/// Лист планов: каждый план в своей клетке `tile_w` × `tile_h` px, фасад внизу.
pub fn draw_sheets(sheets: &[Sheet], columns: u32, tile_w: u32, tile_h: u32, scale: f32) -> image::RgbImage {
    let (house_tile_w, house_tile_h) = (tile_w, tile_h);
    let cols = columns.min(sheets.len() as u32).max(1);
    let rows = (sheets.len() as u32).div_ceil(cols);
    let mut img = image::RgbImage::from_pixel(cols * house_tile_w, rows * house_tile_h, image::Rgb([246, 246, 243]));
    let cell = (CELL * scale) as i64;
    for (n, sheet) in sheets.iter().enumerate() {
        let plan = &sheet.plan;
        let (tx, ty) = ((n as u32 % cols) * house_tile_w, (n as u32 / cols) * house_tile_h);
        // Дом по центру клетки листа. Фасад (z = 0) внизу: экранный y растёт
        // вверх по z.
        let ox = tx as i64 + (house_tile_w as i64 - plan.width as i64 * cell) / 2;
        let oy = ty as i64 + (house_tile_h as i64 + plan.depth as i64 * cell) / 2;
        let to_px = |x: u32, z: u32| (ox + x as i64 * cell, oy - z as i64 * cell);
        let mut rect = |img: &mut image::RgbImage, x0: i64, y0: i64, x1: i64, y1: i64, c: [u8; 3]| {
            for y in y0.min(y1)..y0.max(y1) {
                for x in x0.min(x1)..x0.max(x1) {
                    if x >= 0 && y >= 0 && (x as u32) < img.width() && (y as u32) < img.height() {
                        img.put_pixel(x as u32, y as u32, image::Rgb(c));
                    }
                }
            }
        };
        for z in 0..plan.depth {
            for x in 0..plan.width {
                if let Some(r) = plan.room_at(x as i64, z as i64) {
                    let (x0, y0) = to_px(x, z);
                    let c = room_color(plan.rooms[r as usize].kind);
                    rect(&mut img, x0, y0, x0 + cell, y0 - cell, c);
                }
            }
        }
        // Тонкая сетка клеток внутри комнат.
        for z in 0..plan.depth {
            for x in 0..plan.width {
                if plan.room_at(x as i64, z as i64).is_some() {
                    let (x0, y0) = to_px(x, z);
                    let c = room_color(plan.rooms[plan.room_at(x as i64, z as i64).unwrap() as usize].kind)
                        .map(|v| (v as f32 * 0.93) as u8);
                    rect(&mut img, x0, y0 - 1, x0 + cell, y0, c);
                    rect(&mut img, x0, y0 - cell, x0 + 1, y0, c);
                }
            }
        }
        let w = 5i64;
        let gap_door = ((cell as f32) * building::DOOR_WIDTH / CELL) as i64;
        let gap_window = ((cell as f32) * building::WINDOW_WIDTH / CELL) as i64;
        // Ребро: (x0, y0)-(x1, y1) отрезок длиной в клетку.
        let mut edge = |img: &mut image::RgbImage, x0: i64, y0: i64, x1: i64, y1: i64, e: Edge, bg: [u8; 3]| {
            let wall = [60, 56, 52];
            let vertical = x0 == x1;
            let seg = |img: &mut image::RgbImage, rect: &mut dyn FnMut(&mut image::RgbImage, i64, i64, i64, i64, [u8; 3]), from: i64, to: i64, c: [u8; 3], thick: i64| {
                if vertical {
                    rect(img, x0 - thick, y0.min(y1) + from, x0 + thick, y0.min(y1) + to, c);
                } else {
                    rect(img, x0.min(x1) + from, y0 - thick, x0.min(x1) + to, y0 + thick, c);
                }
            };
            let len = cell;
            match e {
                Edge::None => {}
                Edge::Wall => seg(img, &mut rect, -w + 1, len + w - 1, wall, w / 2 + 1),
                Edge::Door | Edge::FrontDoor => {
                    let side = (len - gap_door) / 2;
                    seg(img, &mut rect, -w + 1, side, wall, w / 2 + 1);
                    seg(img, &mut rect, len - side, len + w - 1, wall, w / 2 + 1);
                    seg(img, &mut rect, side, len - side, bg, w / 2 + 1);
                    let c = if e == Edge::FrontDoor { [214, 40, 30] } else { [150, 100, 55] };
                    seg(img, &mut rect, side, len - side, c, if e == Edge::FrontDoor { 4 } else { 2 });
                }
                Edge::Window => {
                    let side = (len - gap_window) / 2;
                    seg(img, &mut rect, -w + 1, side, wall, w / 2 + 1);
                    seg(img, &mut rect, len - side, len + w - 1, wall, w / 2 + 1);
                    seg(img, &mut rect, side, len - side, [80, 170, 235], w / 2 + 1);
                }
                Edge::Gate => seg(img, &mut rect, 0, len, [214, 140, 30], 4),
                Edge::Railing => seg(img, &mut rect, 0, len, [120, 120, 130], 1),
            }
        };
        let bg_of = |plan: &HousePlan, a: Option<u8>, b: Option<u8>| {
            a.or(b).map_or([246, 246, 243], |r| room_color(plan.rooms[r as usize].kind))
        };
        for z in 0..plan.depth {
            for x in 0..=plan.width {
                let (px, py) = to_px(x, z);
                let bg = bg_of(plan, plan.room_at(x as i64, z as i64), plan.room_at(x as i64 - 1, z as i64));
                edge(&mut img, px, py - cell, px, py, plan.edge_x(x, z), bg);
            }
        }
        for z in 0..=plan.depth {
            for x in 0..plan.width {
                let (px, py) = to_px(x, z);
                let bg = bg_of(plan, plan.room_at(x as i64, z as i64), plan.room_at(x as i64, z as i64 - 1));
                edge(&mut img, px, py, px + cell, py, plan.edge_z(x, z), bg);
            }
        }
        let fill = |img: &mut image::RgbImage, x0: i64, y0: i64, x1: i64, y1: i64, c: [u8; 3]| {
            for y in y0.min(y1)..y0.max(y1) {
                for x in x0.min(x1)..x0.max(x1) {
                    if x >= 0 && y >= 0 && (x as u32) < img.width() && (y as u32) < img.height() {
                        img.put_pixel(x as u32, y as u32, image::Rgb(c));
                    }
                }
            }
        };
        // Проёмы в полу над маршами: тёмные; марши: полосы ступеней, стрелка
        // (светлый конец) вверх.
        for &(x, z) in &sheet.holes {
            let (x0, y0) = to_px(x, z);
            fill(&mut img, x0 + 2, y0 - 2, x0 + cell - 2, y0 - cell + 2, [70, 70, 78]);
        }
        for &(x, z0, z1, up_to_back) in &sheet.ramps {
            let steps = ((z1 - z0) as i64 * cell / 6).max(1);
            for k in 0..steps {
                let t = if up_to_back { k } else { steps - 1 - k };
                let shade = (120 + 100 * t / steps) as u8;
                let (x0, ybase) = to_px(x, z0);
                let ya = ybase - k * (z1 - z0) as i64 * cell / steps;
                let yb = ybase - (k + 1) * (z1 - z0) as i64 * cell / steps;
                fill(&mut img, x0 + 3, ya - 1, x0 + cell - 3, yb + 1, [shade, shade, shade.saturating_add(10)]);
            }
        }
        // Мебель (worldgen::furniture): цвет из assets/furniture.ron, у хранилищ тёмная рамка.
        let catalog = worldgen::furniture::FurnitureCatalog::builtin();
        for &f in &sheet.furniture {
            let def = &catalog.kinds[f.kind as usize];
            let px = |m: f32| (m * scale).round() as i64;
            let (x0, x1) = (ox + px(f.x - f.size_x / 2.0), ox + px(f.x + f.size_x / 2.0));
            let (y0, y1) = (oy - px(f.z - f.size_z / 2.0), oy - px(f.z + f.size_z / 2.0));
            let c = [def.color.0, def.color.1, def.color.2].map(|v| (v * 255.0) as u8);
            if def.cells > 0 {
                fill(&mut img, x0, y0, x1, y1, [40, 40, 40]);
                fill(&mut img, x0 + 2, y0 - 2, x1 - 2, y1 + 2, c);
            } else {
                fill(&mut img, x0, y0, x1, y1, c);
            }
        }
    }
    img
}
