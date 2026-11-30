//! Проверка [`worldgen::GENERATOR_VERSION`].
//!
//! Изменения в сохранении мира ссылаются на вещи по номерам, которые генератор
//! считает на лету по плану: мебель N в доме M, зомби N, место машины N. Если
//! код генератора поменял, что стоит под каким номером (или где), а версия
//! осталась прежней, в старых мирах взятый лут и убитые зомби укажут на чужие
//! вещи.
//!
//! Тест берёт сохранённый мир из `tests/data/generator-world/` (рельеф и план
//! лежат файлами, поэтому изменения в генераторе плана на тест не влияют),
//! считает по нему всё, на что ссылаются изменения, и сравнивает отпечаток с
//! записанным.
//!
//! Тест упал: генератор теперь даёт другие номера или места. Если так и надо,
//! поднять [`worldgen::GENERATOR_VERSION`] на 1 и записать в [`EXPECTED`] новую
//! версию и отпечаток из сообщения. Файлы мира при этом не трогать.
//!
//! Пересоздать файлы мира (только если поменялся их формат и старые больше не
//! читаются): `cargo test -p server --test generator_version -- --ignored`.

use std::path::PathBuf;

use server::world_cars::car_spots;
use shared::houses::house_furniture;
use worldgen::plan::WorldPlan;
use worldgen::population::populate;
use worldgen::terrain::TerrainData;

/// Версия генератора и отпечаток всего, на что ссылаются изменения мира.
const EXPECTED: (u32, u64) = (1, 0xe4db_1a73_5d41_85b0);

/// Мир для проверки: зерно и сторона, м.
const SEED: u64 = 42;
const SIZE: u32 = 2048;

fn data_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/generator-world")
}

fn load() -> (TerrainData, WorldPlan) {
    let dir = data_dir();
    let terrain = TerrainData::from_bytes(&std::fs::read(dir.join("terrain.bin")).unwrap()).unwrap();
    let plan = WorldPlan::from_bytes(&std::fs::read(dir.join("plan.bin")).unwrap()).unwrap();
    (terrain, plan)
}

/// FNV-1a: свой, чтобы число не зависело от версии Rust.
struct Fnv(u64);

impl Fnv {
    fn bytes(&mut self, b: &[u8]) {
        for &x in b {
            self.0 ^= x as u64;
            self.0 = self.0.wrapping_mul(0x0100_0000_01b3);
        }
    }
    fn u64(&mut self, v: u64) {
        self.bytes(&v.to_le_bytes());
    }
    /// Место с точностью до 10 см: от последних знаков дробей на разных
    /// процессорах отпечаток не меняется.
    fn place(&mut self, v: f32) {
        self.u64((v * 10.0).round() as i64 as u64);
    }
}

/// Отпечаток и сколько чего посчитано.
fn fingerprint(terrain: &TerrainData, plan: &WorldPlan) -> (u64, [usize; 3]) {
    let mut h = Fnv(0xcbf2_9ce4_8422_2325);
    let mut furniture = 0;
    for (i, house) in plan.houses.iter().enumerate() {
        for (index, f, at) in house_furniture(house) {
            h.u64(i as u64);
            h.u64(index as u64);
            h.u64(f.kind as u64);
            h.place(at.x);
            h.place(at.z);
            furniture += 1;
        }
    }
    let zombies = populate(terrain.settings.seed, terrain, plan);
    for z in &zombies {
        h.u64(z.id as u64);
        h.place(z.x);
        h.place(z.z);
    }
    let cars = car_spots(plan, terrain);
    for c in &cars {
        h.u64(c.id);
        h.place(c.at.x);
        h.place(c.at.y);
    }
    (h.0, [furniture, zombies.len(), cars.len()])
}

#[test]
fn generator_version_matches() {
    let (terrain, plan) = load();
    let (print, [furniture, zombies, cars]) = fingerprint(&terrain, &plan);
    assert!(furniture > 100 && zombies > 100 && cars > 10, "мир для проверки почти пустой");
    let now = (worldgen::GENERATOR_VERSION, print);
    assert_eq!(
        now, EXPECTED,
        "\nГенератор дал другие номера или места мебели, зомби или машин мира \
         (мебели {furniture}, зомби {zombies}, мест машин {cars}).\n\
         Если так и задумано: поднять worldgen::GENERATOR_VERSION на 1 и записать в \
         EXPECTED (новая версия, {print:#x}). Подробнее в начале этого файла.\n"
    );
}

#[test]
#[ignore = "пересоздаёт файлы мира для проверки"]
fn write_world() {
    let (terrain, plan) = worldgen::plan::build_world(SEED, SIZE);
    let dir = data_dir();
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("terrain.bin"), terrain.to_bytes()).unwrap();
    std::fs::write(dir.join("plan.bin"), plan.to_bytes()).unwrap();
}
