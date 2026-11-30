//! Предпросмотр генератора мира.
//!
//! Строит мир тем же кодом, что и сервер, и рисует его картинками в папку:
//!
//! ```text
//! cargo run --release -p worldgen-preview -- --seed 42 --size 4096 --out preview
//! ```
//!
//! В папке появляются:
//! - `map.png`: весь мир сверху. Цвет земли как в игре, склоны затенены
//!   (свет с северо-запада), тонкие линии через каждый метр высоты,
//!   светлые линии сетки через каждые 256 м, крест в центре мира (0, 0);
//! - `heights.png`: то же, но цвет = высота (низины тёмно-зелёные, вершины
//!   коричневые), чтобы рельеф читался с первого взгляда;
//! - `houses.png`: планы домов (по умолчанию 24, `--houses N`), зёрна домов
//!   идут подряд от зерна мира. Цвет пола = тип комнаты, тёмные линии =
//!   стены, голубые = окна, коричневые = двери, красная = входная дверь
//!   (фасад внизу каждого плана);
//! - `report.txt`: настройки, высоты, размер файла рельефа, дома, время.

use std::path::PathBuf;
use std::time::Instant;

use worldgen::building::{self, CELL, Edge, HousePlan, RoomKind};
use worldgen::terrain::{TerrainData, TerrainSettings, generate};

/// Наибольшая сторона картинки, px, когда шаг не задан.
const MAX_IMAGE: u32 = 2048;
/// Линии сетки на карте, м.
const GRID_LINES: f32 = 256.0;
/// Линии высот, м.
const CONTOUR: f32 = 1.0;

struct Args {
    seed: u64,
    size: u32,
    out: PathBuf,
    /// Метров в одном пикселе; `None` = подобрать по размеру мира.
    px: Option<f32>,
    /// Сколько домов нарисовать в `houses.png`.
    houses: u32,
}

fn parse_args() -> Result<Args, String> {
    let mut args = Args {
        seed: 1,
        size: 4096,
        out: PathBuf::from("preview"),
        px: None,
        houses: 24,
    };
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        let mut value = || it.next().ok_or(format!("после {a} нужно значение"));
        match a.as_str() {
            "--seed" => args.seed = value()?.parse().map_err(|_| "зерно: нужно целое число")?,
            "--size" => args.size = value()?.parse().map_err(|_| "размер: нужно число метров")?,
            "--out" => args.out = PathBuf::from(value()?),
            "--houses" => args.houses = value()?.parse().map_err(|_| "--houses: нужно число домов")?,
            "--px" => args.px = Some(value()?.parse().map_err(|_| "--px: нужно число метров")?),
            "-h" | "--help" => {
                println!(
                    "worldgen-preview [--seed N] [--size метров] [--px метров_в_пикселе] [--houses N] [--out папка]\n\
                     Строит мир и рисует map.png, heights.png, houses.png и report.txt."
                );
                std::process::exit(0);
            }
            other => return Err(format!("неизвестный параметр {other}")),
        }
    }
    Ok(args)
}

fn main() {
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}\nсправка: --help");
            std::process::exit(2);
        }
    };

    let started = Instant::now();
    let terrain = generate(&TerrainSettings::new(args.seed, args.size));
    let gen_time = started.elapsed();

    let size = terrain.settings.size as f32;
    let px = args
        .px
        .unwrap_or_else(|| (size / MAX_IMAGE as f32).max(1.0));
    let started = Instant::now();
    let map = draw_map(&terrain, px, Colors::Game);
    let height_map = draw_map(&terrain, px, Colors::Height);
    let draw_time = started.elapsed();

    if let Err(e) = std::fs::create_dir_all(&args.out) {
        eprintln!("не удалось создать папку {}: {e}", args.out.display());
        std::process::exit(1);
    }
    let map_path = args.out.join("map.png");
    if let Err(e) = map.save(&map_path) {
        eprintln!("не удалось записать {}: {e}", map_path.display());
        std::process::exit(1);
    }

    let s = &terrain.settings;
    let min = *terrain.heights.iter().min().unwrap_or(&0) as f32 / 100.0;
    let max = *terrain.heights.iter().max().unwrap_or(&0) as f32 / 100.0;
    let heights_path = args.out.join("heights.png");
    if let Err(e) = height_map.save(&heights_path) {
        eprintln!("не удалось записать {}: {e}", heights_path.display());
        std::process::exit(1);
    }

    let started = Instant::now();
    let plans: Vec<HousePlan> = (0..args.houses as u64)
        .map(|i| building::generate_house(args.seed.wrapping_add(i)))
        .collect();
    let house_time = started.elapsed();
    let houses_path = args.out.join("houses.png");
    if !plans.is_empty() {
        if let Err(e) = draw_houses(&plans).save(&houses_path) {
            eprintln!("не удалось записать {}: {e}", houses_path.display());
            std::process::exit(1);
        }
    }
    let mut house_report = String::new();
    for plan in &plans {
        let (w, d) = plan.size_m();
        let rooms: Vec<String> = plan.rooms.iter().map(|r| room_name(r.kind).to_string()).collect();
        house_report += &format!("  дом {}: {w} × {d} м, {}\n", plan.seed, rooms.join(", "));
        for p in building::problems(plan) {
            house_report += &format!("    ОШИБКА: {p}\n");
        }
    }

    let report = format!(
        "Мир: зерно {}, сторона {} м\n\
         Рельеф: базовая высота {} м, перепад {} м, ширина холмов {} м, слоёв {}, \
         шероховатость {}, равнинность {}\n\
         Высоты по сетке: от {min:.2} до {max:.2} м\n\
         Сетка высот: {} × {} точек, файл рельефа {} КБ\n\
         Карта: {} × {} px, {px} м в пикселе\n\
         Время: генерация {:.2} с, рисование {:.2} с, дома {:.3} с\n\
         Дома ({}):\n{house_report}",
        s.seed,
        s.size,
        s.base_height,
        s.relief,
        s.hill_scale,
        s.octaves,
        s.roughness,
        s.flatness,
        terrain.points,
        terrain.points,
        terrain.to_bytes().len() / 1024,
        map.width(),
        map.height(),
        gen_time.as_secs_f32(),
        draw_time.as_secs_f32(),
        house_time.as_secs_f32(),
        plans.len(),
    );
    let report_path = args.out.join("report.txt");
    if let Err(e) = std::fs::write(&report_path, &report) {
        eprintln!("не удалось записать {}: {e}", report_path.display());
        std::process::exit(1);
    }
    print!("{report}");
    println!("Готово: {}", args.out.display());
}

/// Чем красить землю на карте.
#[derive(Clone, Copy, PartialEq)]
enum Colors {
    /// Цвет травы, как в игре.
    Game,
    /// Цвет по высоте.
    Height,
}

/// Цвет высоты: от самых низких мест мира (0) до самых высоких (1).
fn height_color(t: f32) -> [f32; 3] {
    const RAMP: [[f32; 3]; 5] = [
        [0.18, 0.36, 0.22],
        [0.33, 0.55, 0.32],
        [0.62, 0.66, 0.38],
        [0.66, 0.50, 0.32],
        [0.55, 0.40, 0.30],
    ];
    let pos = (t.clamp(0.0, 1.0) * 4.0).min(3.999);
    let i = pos as usize;
    let f = pos - i as f32;
    std::array::from_fn(|k| RAMP[i][k] + (RAMP[i + 1][k] - RAMP[i][k]) * f)
}

/// Карта мира сверху: север (−Z) вверху, восток (+X) справа.
fn draw_map(terrain: &TerrainData, px: f32, colors: Colors) -> image::RgbImage {
    let half = terrain.half_size();
    let side = ((2.0 * half) / px).ceil().max(1.0) as u32;
    let world = |i: u32| -half + (i as f32 + 0.5) * px;

    // Высоты в центрах пикселей, по строкам в несколько потоков.
    let heights = rows_parallel(side, |row, out| {
        let z = world(row);
        for col in 0..side {
            out.push(terrain.height(world(col), z));
        }
    });
    let h = |c: u32, r: u32| heights[(r.min(side - 1) * side + c.min(side - 1)) as usize];
    // Линии высот по сетке высот, без мелких кочек: так они ровные.
    let plan = rows_parallel(side, |row, out| {
        let z = world(row);
        for col in 0..side {
            out.push(terrain.plan_height(world(col), z));
        }
    });
    let ph = |c: u32, r: u32| plan[(r.min(side - 1) * side + c.min(side - 1)) as usize];
    let lo = *terrain.heights.iter().min().unwrap_or(&0) as f32 / 100.0;
    let hi = *terrain.heights.iter().max().unwrap_or(&0) as f32 / 100.0;

    let pixels = rows_parallel(side, |row, out: &mut Vec<[u8; 3]>| {
        let z = world(row);
        for col in 0..side {
            let x = world(col);
            let mut c = match colors {
                Colors::Game => terrain.grass_color(x, z),
                Colors::Height => height_color((ph(col, row) - lo) / (hi - lo).max(0.01)),
            };

            // Тень склонов: свет с северо-запада и сверху.
            let dx = (h(col + 1, row) - h(col.saturating_sub(1), row)) / (2.0 * px);
            let dz = (h(col, row + 1) - h(col, row.saturating_sub(1))) / (2.0 * px);
            let light = (1.0 + 4.0 * (dx + dz) * 0.7071).clamp(0.55, 1.35);
            c = c.map(|v| v * light);

            // Линии высот: соседний пиксель в другой полосе высоты.
            let band = |v: f32| (v / CONTOUR).floor();
            let here = band(ph(col, row));
            if band(ph(col + 1, row)) != here || band(ph(col, row + 1)) != here {
                c = c.map(|v| v * 0.78);
            }

            // Сетка и центр мира.
            let on_line = |v: f32| ((v + 0.5 * px).rem_euclid(GRID_LINES)) < px;
            if on_line(x) || on_line(z) {
                c = c.map(|v| v * 0.8 + 0.2);
            }
            if (x.abs() < px && z.abs() < 12.0) || (z.abs() < px && x.abs() < 12.0) {
                c = [0.9, 0.15, 0.1];
            }

            out.push(c.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8));
        }
    });

    let mut img = image::RgbImage::new(side, side);
    for (i, p) in pixels.into_iter().enumerate() {
        img.put_pixel(i as u32 % side, i as u32 / side, image::Rgb(p));
    }
    img
}

/// Считает строки картинки в нескольких потоках и склеивает по порядку.
fn rows_parallel<T: Send>(rows: u32, fill: impl Fn(u32, &mut Vec<T>) + Sync) -> Vec<T> {
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()) as u32;
    let per = rows.div_ceil(threads).max(1);
    std::thread::scope(|scope| {
        let handles: Vec<_> = (0..rows)
            .step_by(per as usize)
            .map(|start| {
                let fill = &fill;
                scope.spawn(move || {
                    let mut out = Vec::new();
                    for row in start..(start + per).min(rows) {
                        fill(row, &mut out);
                    }
                    out
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().unwrap())
            .collect()
    })
}

fn room_name(kind: RoomKind) -> &'static str {
    match kind {
        RoomKind::Hall => "прихожая",
        RoomKind::Living => "гостиная",
        RoomKind::Kitchen => "кухня",
        RoomKind::Bedroom => "спальня",
        RoomKind::Bathroom => "ванная",
    }
}

fn room_color(kind: RoomKind) -> [u8; 3] {
    match kind {
        RoomKind::Hall => [205, 200, 190],
        RoomKind::Living => [236, 214, 160],
        RoomKind::Kitchen => [190, 222, 170],
        RoomKind::Bedroom => [176, 196, 230],
        RoomKind::Bathroom => [160, 214, 214],
    }
}

/// Пикселей в метре на листе домов.
const HOUSE_SCALE: f32 = 14.0;
/// Сторона клетки листа (план + поля), px.
const HOUSE_TILE: u32 = 290;
/// Домов в строке листа.
const HOUSE_COLUMNS: u32 = 6;

/// Лист планов: каждый дом в своей клетке, фасад внизу.
fn draw_houses(plans: &[HousePlan]) -> image::RgbImage {
    let cols = HOUSE_COLUMNS.min(plans.len() as u32).max(1);
    let rows = (plans.len() as u32).div_ceil(cols);
    let mut img = image::RgbImage::from_pixel(cols * HOUSE_TILE, rows * HOUSE_TILE, image::Rgb([246, 246, 243]));
    let cell = (CELL * HOUSE_SCALE) as i64;
    for (n, plan) in plans.iter().enumerate() {
        let (tx, ty) = ((n as u32 % cols) * HOUSE_TILE, (n as u32 / cols) * HOUSE_TILE);
        // Дом по центру клетки листа. Фасад (z = 0) внизу: экранный y растёт
        // вверх по z.
        let ox = tx as i64 + (HOUSE_TILE as i64 - plan.width as i64 * cell) / 2;
        let oy = ty as i64 + (HOUSE_TILE as i64 + plan.depth as i64 * cell) / 2;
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
    }
    img
}
