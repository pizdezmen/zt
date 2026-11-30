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
//! - `report.txt`: настройки, высоты, размер файла рельефа, время.

use std::path::PathBuf;
use std::time::Instant;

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
}

fn parse_args() -> Result<Args, String> {
    let mut args = Args {
        seed: 1,
        size: 4096,
        out: PathBuf::from("preview"),
        px: None,
    };
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        let mut value = || it.next().ok_or(format!("после {a} нужно значение"));
        match a.as_str() {
            "--seed" => args.seed = value()?.parse().map_err(|_| "зерно: нужно целое число")?,
            "--size" => args.size = value()?.parse().map_err(|_| "размер: нужно число метров")?,
            "--out" => args.out = PathBuf::from(value()?),
            "--px" => args.px = Some(value()?.parse().map_err(|_| "--px: нужно число метров")?),
            "-h" | "--help" => {
                println!(
                    "worldgen-preview [--seed N] [--size метров] [--px метров_в_пикселе] [--out папка]\n\
                     Строит мир и рисует map.png и report.txt."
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

    let report = format!(
        "Мир: зерно {}, сторона {} м\n\
         Рельеф: базовая высота {} м, перепад {} м, ширина холмов {} м, слоёв {}, \
         шероховатость {}, равнинность {}\n\
         Высоты по сетке: от {min:.2} до {max:.2} м\n\
         Сетка высот: {} × {} точек, файл рельефа {} КБ\n\
         Карта: {} × {} px, {px} м в пикселе\n\
         Время: генерация {:.2} с, рисование {:.2} с\n",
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
