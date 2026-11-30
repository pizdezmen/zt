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
//! - `relief.png`: ПРЕДЛОЖЕНИЕ, рельеф по областям (равнины, холмы,
//!   возвышенности, горы), цвет по высоте как на физической карте, линии
//!   через 10 м. В игре пока прежний рельеф;
//! - `landforms.png`: тот же рельеф, цвет = тип области (светло-зелёный
//!   равнина, оливковый холмы, бежевый возвышенность, серый горы);
//! - `world.png`: ПРЕДЛОЖЕНИЕ, план мира поверх `relief.png`: озёра и реки
//!   (тонкие ручьи, реки толще) и поселения: тёмно-красные города,
//!   красные городки, оранжевые сёла, жёлтые хутора; дороги: тёмные
//!   трассы, светлые дороги, коричневые грунтовки, чёрные квадраты мосты;
//! - `cover.png`: ПРЕДЛОЖЕНИЕ, что покрывает землю: тёмно-зелёный лес,
//!   светло-зелёные луга, жёлтые поля, коричневая пашня, серо-зелёные
//!   болота, серые скалы, розовато-серая застройка; поверх вода, дороги и
//!   улицы поселений;
//! - `town_city.png`, `town_town.png`, `town_village.png`, `town_hamlet.png`:
//!   ПРЕДЛОЖЕНИЕ, по одному поселению каждой ступени изнутри: районы цветом
//!   (бежевый центр, жёлтый жилой, зелёная окраина, серый склады, зелёный
//!   сельский), улицы, участки, дома с комнатами (красная черта = вход),
//!   места под магазины (рыжие), многоэтажки (сиреневые), склады (серые);
//! - `report.txt`: настройки, высоты, размер файла рельефа, дома, время.

use std::path::PathBuf;
use std::time::Instant;

mod canvas;
mod houses;
mod layers;
mod map;
mod town;

use worldgen::building::{self, HousePlan};
use worldgen::cover::{Cover, land_cover};
use worldgen::hydro::{Stream, generate_hydro};
use worldgen::relief::{Landform, ReliefSettings, generate_varied};
use worldgen::roads::{RoadClass, build_roads};
use worldgen::settlements::{SettlementKind, place_settlements};
use worldgen::special::{BuildingKind, ShopKind};
use worldgen::town::{Lot, TownPlan, plan_town};
use worldgen::terrain::{TerrainSettings, generate};

use houses::{draw_houses, room_name};
use map::{draw_map, height_color, hypso_color};

/// Наибольшая сторона картинки, px, когда шаг не задан.
const MAX_IMAGE: u32 = 2048;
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
    let map = draw_map(&terrain, px, CONTOUR, &|x, z, _| terrain.grass_color(x, z));
    let lo = *terrain.heights.iter().min().unwrap_or(&0) as f32 / 100.0;
    let hi = *terrain.heights.iter().max().unwrap_or(&0) as f32 / 100.0;
    let height_map = draw_map(&terrain, px, CONTOUR, &|_, _, h| height_color((h - lo) / (hi - lo).max(0.01)));
    let draw_time = started.elapsed();

    // Предложение: рельеф по областям.
    let started = Instant::now();
    let varied = generate_varied(&ReliefSettings::new(args.seed, args.size));
    let varied_time = started.elapsed();
    let vt = &varied.terrain;
    let base = vt.settings.base_height;
    let relief_map = draw_map(vt, px, 10.0, &|_, _, h| hypso_color(h - base));
    let landform_map = draw_map(vt, px, 10.0, &|x, z, _| landform_color(varied.landform_at(x, z)));
    let mut landform_share = [0usize; 4];
    for l in &varied.landforms {
        landform_share[Landform::ALL.iter().position(|a| a == l).unwrap_or(0)] += 1;
    }
    let total = varied.landforms.len().max(1) as f32;
    let landform_report: Vec<String> = Landform::ALL
        .iter()
        .zip(landform_share)
        .map(|(l, n)| format!("{} {:.0}%", landform_name(*l), 100.0 * n as f32 / total))
        .collect();
    let vmax = *vt.heights.iter().max().unwrap_or(&0) as f32 / 100.0;

    // Предложение: реки и озёра на этом рельефе.
    let started = Instant::now();
    let (hydro, carved) = generate_hydro(vt);
    let hydro_time = started.elapsed();
    let world_base = draw_map(&carved, px, 10.0, &|_, _, h| hypso_color(h - base));
    let mut world = canvas::Canvas::new(world_base, carved.half_size(), px);
    layers::draw_water(&mut world, &hydro);
    let started = Instant::now();
    let towns = place_settlements(args.seed, &carved, &hydro, &varied.landforms);
    let towns_time = started.elapsed();
    layers::draw_settlements(&mut world, &towns);
    let started = Instant::now();
    let net = build_roads(&carved, &hydro, &varied.landforms, &towns);
    let roads_time = started.elapsed();
    layers::draw_roads(&mut world, &net);

    // Предложение: леса, поля, луга, болота.
    let started = Instant::now();
    let cover = land_cover(args.seed, &carved, &hydro, &varied.landforms, &towns);
    let cover_time = started.elapsed();
    let cover_at = |x: f32, z: f32| cover[hydro.index_at(x, z)];
    let cover_base = draw_map(&carved, px, 10.0, &|x, z, _| layers::cover_color(cover_at(x, z)));
    let mut cover_map = canvas::Canvas::new(cover_base, carved.half_size(), px);
    layers::draw_water(&mut cover_map, &hydro);
    layers::draw_roads(&mut cover_map, &net);
    // Предложение: поселения изнутри. Улицы всех поселений на cover.png,
    // по одному поселению каждой ступени крупно в town_*.png.
    let started = Instant::now();
    let town_plans: Vec<TownPlan> = towns.iter().map(|t| plan_town(args.seed, t, &hydro)).collect();
    let town_time = started.elapsed();
    for plan in &town_plans {
        for st in &plan.streets {
            cover_map.line(st.a, st.b, st.width.max(px), [150, 140, 135]);
        }
    }
    layers::draw_settlement_marks(&mut cover_map, &towns);
    let mut town_images = Vec::new();
    for kind in SettlementKind::ALL {
        if let Some(plan) = town_plans.iter().find(|p| p.kind == kind) {
            let (tpx, extent) = match kind {
                SettlementKind::City => (1.0, 1800.0),
                SettlementKind::Town => (0.5, 950.0),
                SettlementKind::Village => (0.4, 620.0),
                SettlementKind::Hamlet => (0.2, 260.0),
            };
            let name = format!("town_{}.png", town_file(kind));
            town_images.push((name, town::draw_town(plan, &hydro, (extent / tpx) as u32, tpx)));
        }
    }
    let lots = |f: fn(&Lot) -> bool| town_plans.iter().flat_map(|p| &p.plots).filter(|p| f(&p.lot)).count();
    let town_report = format!(
        "улиц {:.1} км, кварталов {}, участков {}, домов {}, магазинов {}, многоэтажек {}, складов {}, \
         построено за {:.2} с",
        town_plans.iter().flat_map(|p| &p.streets).map(|s| ((s.b.0 - s.a.0).powi(2) + (s.b.1 - s.a.1).powi(2)).sqrt()).sum::<f32>()
            / 1000.0,
        town_plans.iter().map(|p| p.blocks.len()).sum::<usize>(),
        town_plans.iter().map(|p| p.plots.len()).sum::<usize>(),
        lots(|l| matches!(l, Lot::House { .. })),
        lots(|l| matches!(l, Lot::Special { kind: BuildingKind::Shop(_), .. })),
        lots(|l| matches!(l, Lot::Special { kind: BuildingKind::Apartments { .. }, .. })),
        lots(|l| matches!(l, Lot::Special { kind: BuildingKind::Warehouse, .. })),
        town_time.as_secs_f32(),
    );
    let cover_report: Vec<String> = Cover::ALL
        .iter()
        .map(|&k| {
            let share = cover.iter().filter(|&&c| c == k).count() as f32 / cover.len().max(1) as f32;
            format!("{} {:.0}%", cover_name(k), 100.0 * share)
        })
        .collect();
    let roads_report = format!(
        "трассы {:.1} км, дороги {:.1} км, грунтовки {:.1} км, мостов {}, проложены за {:.2} с",
        net.length(RoadClass::Highway) / 1000.0,
        net.length(RoadClass::Road) / 1000.0,
        net.length(RoadClass::Track) / 1000.0,
        net.bridges.len(),
        roads_time.as_secs_f32(),
    );
    let towns_report: Vec<String> = SettlementKind::ALL
        .iter()
        .map(|&k| format!("{} {}", settlement_name(k), towns.iter().filter(|s| s.kind == k).count()))
        .collect();
    let count = |class: Stream| (0..hydro.accum.len()).filter(|&i| hydro.stream(i) == Some(class)).count();
    let water_report = format!(
        "озёр {}, ручьи {:.1} км, реки {:.1} км, большие реки {:.1} км, посчитано за {:.2} с",
        hydro.lakes.len(),
        count(Stream::Brook) as f32 * 8.0 / 1000.0,
        count(Stream::River) as f32 * 8.0 / 1000.0,
        count(Stream::BigRiver) as f32 * 8.0 / 1000.0,
        hydro_time.as_secs_f32(),
    );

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

    for (name, img) in [("relief.png", &relief_map), ("landforms.png", &landform_map), ("world.png", &world.img), ("cover.png", &cover_map.img)] {
        let path = args.out.join(name);
        if let Err(e) = img.save(&path) {
            eprintln!("не удалось записать {}: {e}", path.display());
            std::process::exit(1);
        }
    }

    for (name, img) in &town_images {
        let path = args.out.join(name);
        if let Err(e) = img.save(&path) {
            eprintln!("не удалось записать {}: {e}", path.display());
            std::process::exit(1);
        }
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
    // Особые здания: по одному каждого вида, многоэтажка поэтажно.
    let mut special_report = String::new();
    let mut sheets = Vec::new();
    let mut kinds: Vec<BuildingKind> = ShopKind::ALL.iter().map(|&k| BuildingKind::Shop(k)).collect();
    kinds.push(BuildingKind::Warehouse);
    kinds.push(BuildingKind::Apartments { floors: 4 });
    for (i, kind) in kinds.into_iter().enumerate() {
        let seed = args.seed.wrapping_add(i as u64);
        let Some((w, d)) = worldgen::special::pick_size(kind, seed, 30, 30) else { continue };
        let b = worldgen::special::generate(kind, seed, w, d);
        let f = b.furniture();
        let catalog = worldgen::furniture::FurnitureCatalog::builtin();
        let containers = f.iter().filter(|x| catalog.kinds[x.kind as usize].cells > 0).count();
        special_report += &format!(
            "  {kind:?}, зерно {seed}: {} × {} м, этажей {}, мебели {}, хранилищ {containers}\n",
            w as f32 * building::CELL,
            d as f32 * building::CELL,
            b.floors.len(),
            f.len(),
        );
        for p in worldgen::special::problems(&b) {
            special_report += &format!("    ОШИБКА: {p}\n");
        }
        sheets.extend(houses::building_sheets(&b));
    }
    let buildings_path = args.out.join("buildings.png");
    if let Err(e) = houses::draw_sheets(&sheets, 5, 440, 440, 10.0).save(&buildings_path) {
        eprintln!("не удалось записать {}: {e}", buildings_path.display());
        std::process::exit(1);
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
         Рельеф по областям (предложение, relief.png и landforms.png): {}; высоты до {vmax:.0} м, \
         построен за {:.2} с\n\
         Вода (предложение, world.png): {water_report}\n\
         Поселения (предложение, world.png): {}, расставлены за {:.2} с\n\
         Дороги (предложение, world.png): {roads_report}\n\
         Покрытие (предложение, cover.png): {}, посчитано за {:.2} с\n\
         Поселения изнутри (предложение, town_*.png): {town_report}\n\
         Особые здания (buildings.png, многоэтажка по этажам снизу вверх):\n{special_report}\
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
        landform_report.join(", "),
        varied_time.as_secs_f32(),
        towns_report.join(", "),
        towns_time.as_secs_f32(),
        cover_report.join(", "),
        cover_time.as_secs_f32(),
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


fn landform_name(l: Landform) -> &'static str {
    match l {
        Landform::Plain => "равнины",
        Landform::Hills => "холмы",
        Landform::Uplands => "возвышенности",
        Landform::Mountains => "горы",
    }
}

fn settlement_name(k: SettlementKind) -> &'static str {
    match k {
        SettlementKind::City => "города",
        SettlementKind::Town => "городки",
        SettlementKind::Village => "сёла",
        SettlementKind::Hamlet => "хутора",
    }
}

fn town_file(k: SettlementKind) -> &'static str {
    match k {
        SettlementKind::City => "city",
        SettlementKind::Town => "town",
        SettlementKind::Village => "village",
        SettlementKind::Hamlet => "hamlet",
    }
}

fn cover_name(c: Cover) -> &'static str {
    match c {
        Cover::Forest => "лес",
        Cover::Meadow => "луга",
        Cover::Field => "поля",
        Cover::Fallow => "пашня и пар",
        Cover::Swamp => "болота",
        Cover::Rock => "скалы",
        Cover::Built => "застройка",
    }
}

fn landform_color(l: Landform) -> [f32; 3] {
    match l {
        Landform::Plain => [0.55, 0.72, 0.42],
        Landform::Hills => [0.70, 0.70, 0.38],
        Landform::Uplands => [0.76, 0.60, 0.40],
        Landform::Mountains => [0.62, 0.60, 0.62],
    }
}
