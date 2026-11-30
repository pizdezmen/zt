//! Мир на диске: создание нового мира и загрузка готового.
//!
//! ```text
//! saves/<имя>/
//!   world.ron      зерно, размер и настройки рельефа, чтобы их можно было прочитать
//!   terrain.bin    рельеф: настройки и сжатая сетка высот
//!   plan.bin       план мира: озёра, реки, дороги, место появления
//!                  (у миров, созданных до него, файла нет: вода и дороги пустые)
//! ```
//!
//! Новый мир строится [`worldgen::plan::build_world`]: рельеф по областям
//! (равнины, холмы, возвышенности, горы), реки, озёра и дороги.
//!
//! Флаги запуска (и у игры, и у выделенного сервера):
//! - `--new-world имя [--size метры] [--seed число]` — создать новый мир;
//! - `--world имя` — загрузить готовый;
//! - без флагов загружается мир `world`, а если его нет, он создаётся.

use std::path::{Path, PathBuf};

use bevy::prelude::*;
use shared::terrain::{Plan, Terrain, TerrainData, TerrainSettings, WorldPlan};

/// Папка с мирами (от папки, из которой запущена игра).
pub const SAVES_DIR: &str = "saves";
/// Мир по умолчанию.
pub const DEFAULT_WORLD: &str = "world";
/// Размер нового мира по умолчанию, м.
pub const DEFAULT_SIZE: u32 = 4096;

#[derive(Debug, Clone, PartialEq)]
pub struct WorldArgs {
    pub name: String,
    /// `--new-world`: создать новый мир, а не загрузить.
    pub create: bool,
    pub size: Option<u32>,
    pub seed: Option<u64>,
}

impl WorldArgs {
    pub fn from_env() -> Self {
        Self::parse(std::env::args().skip(1))
    }

    pub fn parse(args: impl IntoIterator<Item = String>) -> Self {
        let mut out = WorldArgs {
            name: DEFAULT_WORLD.into(),
            create: false,
            size: None,
            seed: None,
        };
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--new-world" => {
                    out.create = true;
                    out.name = args.next().expect("После --new-world нужно имя мира");
                }
                "--world" => out.name = args.next().expect("После --world нужно имя мира"),
                "--size" => {
                    let v = args.next().unwrap_or_default();
                    out.size = Some(v.parse().unwrap_or_else(|_| {
                        panic!("--size: нужен размер мира в метрах, например 4096, а не «{v}»")
                    }));
                }
                "--seed" => {
                    let v = args.next().unwrap_or_default();
                    out.seed = Some(v.parse().unwrap_or_else(|_| {
                        panic!("--seed: нужно целое число, а не «{v}»")
                    }));
                }
                _ => {}
            }
        }
        out
    }
}

#[derive(serde::Serialize)]
struct WorldInfo<'a> {
    name: &'a str,
    terrain: &'a TerrainSettings,
}

/// Папка `saves/`: рядом с exe у собранной игры, см. [`shared::data_dir`].
pub fn saves_dir() -> PathBuf {
    shared::data_dir().join(SAVES_DIR)
}

pub fn world_dir(name: &str) -> PathBuf {
    saves_dir().join(name)
}

/// Создаёт или загружает мир по флагам запуска и возвращает его рельеф и план.
/// При ошибке (мира нет, имя занято, файл битый) останавливает программу:
/// так ведёт себя выделенный сервер. Меню игры берёт [`try_load_or_create`].
pub fn load_or_create(args: &WorldArgs) -> (Terrain, Plan) {
    try_load_or_create(args).unwrap_or_else(|e| panic!("{e}"))
}

/// То же, что [`load_or_create`], но ошибку возвращает текстом для игрока.
pub fn try_load_or_create(args: &WorldArgs) -> Result<(Terrain, Plan), String> {
    let dir = world_dir(&args.name);
    let exists = dir.join("terrain.bin").exists();
    if args.create && exists {
        return Err(format!(
            "Мир «{}» уже есть ({}). Выбери другое имя или удали папку.",
            args.name,
            dir.display()
        ));
    }
    if !args.create && exists {
        if args.size.is_some() || args.seed.is_some() {
            warn!("--size и --seed действуют только с --new-world, мир «{}» уже создан", args.name);
        }
        let (terrain, plan) =
            load(&dir).map_err(|e| format!("Мир «{}» не загрузился: {e}", args.name))?;
        info!(
            "Загружен мир «{}»: {} м, зерно {}",
            args.name, terrain.settings.size, terrain.settings.seed
        );
        return Ok((terrain, plan));
    }
    if !args.create && args.name != DEFAULT_WORLD {
        return Err(format!(
            "Мира «{}» нет. Создать: --new-world {}",
            args.name, args.name
        ));
    }
    if let Err(e) = check_name(&args.name) {
        return Err(e.into());
    }

    let started = std::time::Instant::now();
    let (terrain, plan) = worldgen::plan::build_world(
        args.seed.unwrap_or_else(random_seed),
        args.size.unwrap_or(DEFAULT_SIZE),
    );
    info!(
        "Создан мир «{}»: {} м, зерно {}, озёр {}, рек {}, дорог {}, за {:.2} с",
        args.name,
        terrain.settings.size,
        terrain.settings.seed,
        plan.lakes.len(),
        plan.rivers.len(),
        plan.roads.len(),
        started.elapsed().as_secs_f32()
    );
    save(&dir, &args.name, &terrain, &plan)
        .map_err(|e| format!("Не удалось сохранить мир в {}: {e}", dir.display()))?;
    let plan = Plan::new(plan, &terrain);
    Ok((Terrain::new(terrain), plan))
}

/// Подходит ли имя для папки мира.
pub fn check_name(name: &str) -> Result<(), &'static str> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("Введи имя мира.");
    }
    if trimmed != name || name.ends_with('.') {
        return Err("Имя не может начинаться или кончаться пробелом или точкой.");
    }
    if name.chars().any(|c| matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control()) {
        return Err("В имени нельзя использовать знаки / \\ : * ? \" < > |");
    }
    if name.chars().count() > 40 {
        return Err("Имя слишком длинное, не больше 40 букв.");
    }
    Ok(())
}

/// Мир в списке: имя и то, что о нём записано в `world.ron`.
#[derive(Debug, Clone, PartialEq)]
pub struct WorldSummary {
    pub name: String,
    pub size: Option<u32>,
    pub seed: Option<u64>,
}

#[derive(serde::Deserialize)]
struct WorldInfoFile {
    terrain: TerrainBrief,
}

#[derive(serde::Deserialize)]
struct TerrainBrief {
    seed: u64,
    size: u32,
}

/// Все миры в папке `saves/` (там, где есть рельеф), по имени.
pub fn list_worlds() -> Vec<WorldSummary> {
    let Ok(entries) = std::fs::read_dir(saves_dir()) else {
        return Vec::new();
    };
    let mut worlds: Vec<WorldSummary> = entries
        .flatten()
        .filter(|e| e.path().join("terrain.bin").exists())
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let info = std::fs::read_to_string(e.path().join("world.ron"))
                .ok()
                .and_then(|text| ron::from_str::<WorldInfoFile>(&text).ok());
            Some(WorldSummary {
                name,
                size: info.as_ref().map(|i| i.terrain.size),
                seed: info.as_ref().map(|i| i.terrain.seed),
            })
        })
        .collect();
    worlds.sort_by_key(|w| w.name.to_lowercase());
    worlds
}

/// Есть ли мир с таким именем.
pub fn world_exists(name: &str) -> bool {
    world_dir(name).join("terrain.bin").exists()
}

pub fn save(dir: &Path, name: &str, terrain: &TerrainData, plan: &WorldPlan) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let info = WorldInfo {
        name,
        terrain: &terrain.settings,
    };
    let text = ron::ser::to_string_pretty(&info, ron::ser::PrettyConfig::default())
        .map_err(std::io::Error::other)?;
    write_atomic(&dir.join("world.ron"), text.as_bytes())?;
    write_atomic(&dir.join("plan.bin"), &plan.to_bytes())?;
    write_atomic(&dir.join("terrain.bin"), &terrain.to_bytes())
}

pub fn load(dir: &Path) -> Result<(Terrain, Plan), Box<dyn std::error::Error>> {
    let bytes = std::fs::read(dir.join("terrain.bin"))?;
    let terrain = Terrain::new(TerrainData::from_bytes(&bytes)?);
    // Мир, созданный до плана: без воды и дорог.
    let mut plan = match std::fs::read(dir.join("plan.bin")) {
        Ok(bytes) => WorldPlan::from_bytes(&bytes)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => WorldPlan::default(),
        Err(e) => return Err(e.into()),
    };
    // Мир до лесов и мостов: досчитываем их по зерну, если генератор
    // выдаёт тот же мир, и сохраняем, чтобы не считать при каждой загрузке.
    if plan.cover.is_empty() && !plan.roads.is_empty() {
        let started = std::time::Instant::now();
        if worldgen::plan::upgrade(&terrain, &mut plan) {
            info!(
                "В мир добавлены леса и мосты ({} мостов) за {:.2} с",
                plan.bridges.len(),
                started.elapsed().as_secs_f32()
            );
            if let Err(e) = write_atomic(&dir.join("plan.bin"), &plan.to_bytes()) {
                warn!("План мира с лесами не сохранён: {e}");
            }
        } else {
            warn!("Мир создан другой версией генератора: лесов и мостов в нём не будет");
        }
    }
    let plan = Plan::new(plan, &terrain);
    Ok((terrain, plan))
}

/// Сначала во временный файл, потом переименование: если игра упадёт посреди
/// записи, старый файл останется целым.
fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)
}

fn random_seed() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos(),
    );
    // Короткое число, чтобы его было удобно записать и повторить.
    hasher.finish() % 1_000_000_000
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_args() {
        let args = |s: &str| WorldArgs::parse(s.split_whitespace().map(String::from));
        assert_eq!(args("").name, "world");
        let a = args("--connect 1.2.3.4 --new-world mir --size 6000 --seed 42");
        assert_eq!(
            a,
            WorldArgs {
                name: "mir".into(),
                create: true,
                size: Some(6000),
                seed: Some(42)
            }
        );
        assert!(!args("--world mir").create);
    }

    #[test]
    fn save_and_load() {
        let dir = std::env::temp_dir().join(format!("zt-world-test-{}", std::process::id()));
        let (terrain, plan) = worldgen::plan::build_world(9, 512);
        save(&dir, "test", &terrain, &plan).unwrap();
        let (loaded, loaded_plan) = load(&dir).unwrap();
        assert_eq!(*loaded.0, terrain);
        assert_eq!(*loaded_plan.0, plan);
        // Старый мир без plan.bin грузится с пустым планом.
        std::fs::remove_file(dir.join("plan.bin")).unwrap();
        assert_eq!(*load(&dir).unwrap().1, WorldPlan::default());
        assert!(std::fs::read_to_string(dir.join("world.ron")).unwrap().contains("seed: 9"));
        std::fs::remove_dir_all(dir).ok();
    }
}
