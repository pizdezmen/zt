//! Рельеф мира.
//!
//! [`generate`] один раз, при создании мира, строит сетку высот по зерну,
//! размеру и настройкам. Вызывает его только сервер. Дальше все знают только
//! готовый [`Terrain`]: высоту в любой точке ([`Terrain::height`]) и цвет земли
//! ([`Terrain::grass_color`]).
//!
//! Мир квадратный, его центр в точке (0, 0), края на ±`size / 2` по X и Z.
//! За краем ничего нет.
//!
//! Сервер и клиент обязаны получать одинаковую высоту, поэтому в `height` и
//! `grass_color` только сложение, умножение и целочисленный хэш, без синусов и
//! экспонент: так результат совпадает на любом процессоре.

use std::sync::Arc;

use bevy::prelude::*;
use serde::{Deserialize, Serialize};

/// Шаг сетки высот, м.
pub const GRID_STEP: f32 = 8.0;
/// Шаг самой подробной сетки земли (точки, по которым строится поверхность), м.
/// Земля между этими точками состоит из плоских треугольников (low-poly), и
/// `height` возвращает ровно высоту этих треугольников.
pub const SURFACE_STEP: f32 = 2.0;
/// Наименьший размер мира, м.
pub const MIN_SIZE: u32 = 256;
/// Наибольший размер мира, м.
pub const MAX_SIZE: u32 = 32_768;

/// Мелкие кочки поверх сетки высот: размер пятна, м, и высота, м.
const BUMP_SCALE: f32 = 6.0;
const BUMP_HEIGHT: f32 = 0.12;
/// Случайный разброс каждой точки поверхности, м.
const JITTER_HEIGHT: f32 = 0.05;

/// Всё, из чего генератор строит рельеф. Одинаковые настройки = одинаковый мир.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TerrainSettings {
    pub seed: u64,
    /// Сторона мира, м.
    pub size: u32,
    /// Уровень самых низких мест, м. Чтобы земля не уходила ниже нуля.
    pub base_height: f32,
    /// Насколько холмы выше низин, м.
    pub relief: f32,
    /// Ширина холмов, м. Меньше = чаще и круче, больше = пологие волны.
    pub hill_scale: f32,
    /// Слоёв неровностей: первый даёт крупные холмы, следующие всё мельче.
    pub octaves: u32,
    /// Насколько сильны мелкие слои против крупных (0..1).
    pub roughness: f32,
    /// Насколько чаще попадаются ровные места (0 = нет, 1 = много).
    pub flatness: f32,
}

impl TerrainSettings {
    /// Настройки по умолчанию с этим зерном и размером.
    pub fn new(seed: u64, size: u32) -> Self {
        Self {
            seed,
            size: size.clamp(MIN_SIZE, MAX_SIZE),
            base_height: 50.0,
            relief: 8.0,
            hill_scale: 400.0,
            octaves: 4,
            roughness: 0.5,
            flatness: 0.5,
        }
    }

    pub fn half_size(&self) -> f32 {
        self.size as f32 / 2.0
    }
}

/// Готовый рельеф: настройки и сетка высот. Ресурс есть и на сервере, и у
/// клиента. Внутри `Arc`, поэтому копировать его дёшево (например, в фоновые
/// задачи, которые строят куски земли).
#[derive(Resource, Clone, Debug)]
pub struct Terrain(pub Arc<TerrainData>);

#[derive(Debug, PartialEq)]
pub struct TerrainData {
    pub settings: TerrainSettings,
    /// Точек сетки по одной стороне.
    pub points: u32,
    /// Высоты в сантиметрах, строка за строкой (по Z), в строке по X.
    pub heights: Vec<u16>,
}

impl std::ops::Deref for Terrain {
    type Target = TerrainData;
    fn deref(&self) -> &TerrainData {
        &self.0
    }
}

impl Terrain {
    pub fn new(data: TerrainData) -> Self {
        Self(Arc::new(data))
    }
}

/// Генератор рельефа: по настройкам строит сетку высот с шагом [`GRID_STEP`].
pub fn generate(settings: &TerrainSettings) -> TerrainData {
    let settings = TerrainSettings {
        size: settings.size.clamp(MIN_SIZE, MAX_SIZE),
        ..settings.clone()
    };
    // Число клеток чётное: тогда точки сетки лежат на целых шагах от центра,
    // и у миров разного размера с одним зерном сетки совпадают.
    let cells = (settings.size as f32 / (2.0 * GRID_STEP)).ceil() as u32 * 2;
    let points = cells + 1;
    let origin = -(cells as f64) * GRID_STEP as f64 / 2.0;

    // Сумма амплитуд всех слоёв, чтобы итог был в пределах -1..1.
    let octaves = settings.octaves.max(1);
    let total: f64 = (0..octaves)
        .map(|i| (settings.roughness as f64).powi(i as i32))
        .sum();
    // Сумма нескольких слоёв шума почти никогда не доходит до краёв,
    // растягиваем, чтобы перепад был близок к заданному.
    const SPREAD: f64 = 1.6;
    let exponent = 1.0 + 2.0 * settings.flatness.clamp(0.0, 1.0) as f64;

    let mut heights = Vec::with_capacity((points * points) as usize);
    for iz in 0..points {
        let z = origin + iz as f64 * GRID_STEP as f64;
        for ix in 0..points {
            let x = origin + ix as f64 * GRID_STEP as f64;
            let mut n = 0.0;
            let mut amplitude = 1.0;
            let mut frequency = 1.0 / settings.hill_scale.max(1.0) as f64;
            for octave in 0..octaves {
                let layer_seed = mix(settings.seed ^ (octave as u64).wrapping_mul(0x9E37_79B9));
                n += amplitude * value_noise_f64(layer_seed, x * frequency, z * frequency);
                amplitude *= settings.roughness as f64;
                frequency *= 2.0;
            }
            let n = (n / total * SPREAD).clamp(-1.0, 1.0);
            // 0..1, ровные места = низины, холмы остаются.
            let t = ((n + 1.0) / 2.0).powf(exponent);
            let h = settings.base_height as f64 + settings.relief as f64 * t;
            heights.push((h * 100.0).round().clamp(0.0, u16::MAX as f64) as u16);
        }
    }

    TerrainData {
        settings,
        points,
        heights,
    }
}

impl TerrainData {
    /// Половина стороны мира, м: края на ±`half_size`.
    pub fn half_size(&self) -> f32 {
        self.settings.half_size()
    }

    /// Не даёт выйти за край мира.
    pub fn clamp_to_map(&self, p: Vec2) -> Vec2 {
        let h = self.half_size();
        p.clamp(Vec2::splat(-h), Vec2::splat(h))
    }

    fn grid_origin(&self) -> f32 {
        -((self.points - 1) as f32) * GRID_STEP / 2.0
    }

    fn grid_point(&self, ix: i64, iz: i64) -> f32 {
        let max = self.points as i64 - 1;
        let ix = ix.clamp(0, max) as usize;
        let iz = iz.clamp(0, max) as usize;
        self.heights[iz * self.points as usize + ix] as f32 / 100.0
    }

    /// Высота по сетке высот, плавно между её точками, без мелких кочек.
    pub fn plan_height(&self, x: f32, z: f32) -> f32 {
        let origin = self.grid_origin();
        let gx = (x - origin) / GRID_STEP;
        let gz = (z - origin) / GRID_STEP;
        let ix = gx.floor();
        let iz = gz.floor();
        let fx = gx - ix;
        let fz = gz - iz;
        let (ix, iz) = (ix as i64, iz as i64);
        let h00 = self.grid_point(ix, iz);
        let h10 = self.grid_point(ix + 1, iz);
        let h01 = self.grid_point(ix, iz + 1);
        let h11 = self.grid_point(ix + 1, iz + 1);
        let a = h00 + (h10 - h00) * fx;
        let b = h01 + (h11 - h01) * fx;
        a + (b - a) * fz
    }

    /// Высота точки поверхности с номером (ix, iz): мир в точке
    /// (ix · `SURFACE_STEP`, iz · `SURFACE_STEP`).
    pub fn surface_point(&self, ix: i32, iz: i32) -> f32 {
        let x = ix as f32 * SURFACE_STEP;
        let z = iz as f32 * SURFACE_STEP;
        let seed = self.settings.seed;
        let bumps = BUMP_HEIGHT * value_noise(mix(seed ^ 0xB0B0), x / BUMP_SCALE, z / BUMP_SCALE);
        let jitter = JITTER_HEIGHT * hash_unit(mix(seed ^ 0x51), ix, iz);
        self.plan_height(x, z) + bumps + jitter
    }

    /// Высота земли в любой точке, м. Ровно та поверхность, которую видно на
    /// экране вблизи: треугольники между точками [`surface_point`](Self::surface_point).
    pub fn height(&self, x: f32, z: f32) -> f32 {
        let gx = x / SURFACE_STEP;
        let gz = z / SURFACE_STEP;
        let ix = gx.floor();
        let iz = gz.floor();
        let fx = gx - ix;
        let fz = gz - iz;
        let (ix, iz) = (ix as i32, iz as i32);
        let h00 = self.surface_point(ix, iz);
        let h11 = self.surface_point(ix + 1, iz + 1);
        // Квадрат делится диагональю от (0, 0) к (1, 1), как в сетке земли у клиента.
        if fx >= fz {
            let h10 = self.surface_point(ix + 1, iz);
            h00 + (h10 - h00) * fx + (h11 - h10) * fz
        } else {
            let h01 = self.surface_point(ix, iz + 1);
            h00 + (h01 - h00) * fz + (h11 - h01) * fx
        }
    }

    /// Нормаль земли в точке (вверх от склона), по соседним точкам.
    pub fn normal(&self, x: f32, z: f32) -> Vec3 {
        let e = 0.25;
        let dx = self.height(x + e, z) - self.height(x - e, z);
        let dz = self.height(x, z + e) - self.height(x, z - e);
        Vec3::new(-dx, 2.0 * e, -dz).normalize()
    }

    /// Цвет травы в точке (sRGB, 0..1): пятна из нескольких оттенков
    /// зелёного, местами суше и желтее, в низинах темнее.
    pub fn grass_color(&self, x: f32, z: f32) -> [f32; 3] {
        const GREENS: [[f32; 3]; 4] = [
            [0.33, 0.45, 0.22],
            [0.38, 0.50, 0.25],
            [0.30, 0.42, 0.21],
            [0.42, 0.52, 0.27],
        ];
        const DRY: [f32; 3] = [0.56, 0.54, 0.31];
        let seed = self.settings.seed;

        // Крупные пятна разных оттенков.
        let patch = (value_noise(mix(seed ^ 0xC0), x / 40.0, z / 40.0) + 1.0) / 2.0;
        let pos = (patch * 3.0).clamp(0.0, 2.999);
        let i = pos as usize;
        let f = pos - i as f32;
        let mut c = lerp3(GREENS[i], GREENS[i + 1], f);

        // Сухие места.
        let dry = value_noise(mix(seed ^ 0xD7), x / 120.0, z / 120.0);
        let dry = ((dry - 0.35) / 0.4).clamp(0.0, 1.0) * 0.7;
        c = lerp3(c, DRY, dry);

        // В низинах темнее и сочнее, на холмах чуть светлее.
        let s = &self.settings;
        let t = ((self.plan_height(x, z) - s.base_height) / s.relief.max(0.01)).clamp(0.0, 1.0);
        let shade = 0.88 + 0.17 * t;

        // Лёгкий разброс на каждый треугольник.
        let grain = 1.0
            + 0.04 * hash_unit(mix(seed ^ 0xE1), (x * 2.0).floor() as i32, (z * 2.0).floor() as i32);

        c.map(|v| (v * shade * grain).clamp(0.0, 1.0))
    }
}

fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

/// Перемешивание битов (splitmix64).
fn mix(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

fn hash2(seed: u64, ix: i64, iz: i64) -> u64 {
    mix(seed ^ mix((ix as u64).wrapping_mul(0x8CB9_2BA7_2F3D_8DD7) ^ (iz as u64)))
}

/// Случайное число -1..1 для целой точки.
fn hash_unit(seed: u64, ix: i32, iz: i32) -> f32 {
    let h = hash2(seed, ix as i64, iz as i64) >> 40; // 24 бита
    h as f32 / (1u64 << 23) as f32 - 1.0
}

fn fade(t: f32) -> f32 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

/// Плавный шум -1..1: случайные значения в целых точках, сглаженно между ними.
fn value_noise(seed: u64, x: f32, z: f32) -> f32 {
    let ix = x.floor();
    let iz = z.floor();
    let fx = fade(x - ix);
    let fz = fade(z - iz);
    let (ix, iz) = (ix as i32, iz as i32);
    let a = hash_unit(seed, ix, iz);
    let b = hash_unit(seed, ix + 1, iz);
    let c = hash_unit(seed, ix, iz + 1);
    let d = hash_unit(seed, ix + 1, iz + 1);
    let ab = a + (b - a) * fx;
    let cd = c + (d - c) * fx;
    ab + (cd - ab) * fz
}

/// То же для генератора, в f64 (он работает только на сервере).
fn value_noise_f64(seed: u64, x: f64, z: f64) -> f64 {
    let fade = |t: f64| t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
    let unit = |ix: i64, iz: i64| (hash2(seed, ix, iz) >> 11) as f64 / (1u64 << 52) as f64 - 1.0;
    let ix = x.floor();
    let iz = z.floor();
    let fx = fade(x - ix);
    let fz = fade(z - iz);
    let (ix, iz) = (ix as i64, iz as i64);
    let ab = unit(ix, iz) + (unit(ix + 1, iz) - unit(ix, iz)) * fx;
    let cd = unit(ix, iz + 1) + (unit(ix + 1, iz + 1) - unit(ix, iz + 1)) * fx;
    ab + (cd - ab) * fz
}

// --- Файл рельефа ---
//
// Один и тот же формат и в `saves/<мир>/terrain.bin`, и по сети:
// метка "ZTTR", версия, настройки, число точек, сжатые высоты.
// Высоты хранятся разницей с соседней точкой: она маленькая и хорошо сжимается.

const MAGIC: &[u8; 4] = b"ZTTR";
const FORMAT_VERSION: u32 = 1;

#[derive(Debug)]
pub struct TerrainFormatError(pub String);

impl std::fmt::Display for TerrainFormatError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "файл рельефа повреждён: {}", self.0)
    }
}

impl std::error::Error for TerrainFormatError {}

impl TerrainData {
    pub fn to_bytes(&self) -> Vec<u8> {
        let s = &self.settings;
        let mut out = Vec::new();
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&FORMAT_VERSION.to_le_bytes());
        out.extend_from_slice(&s.seed.to_le_bytes());
        out.extend_from_slice(&s.size.to_le_bytes());
        for v in [s.base_height, s.relief, s.hill_scale] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(&s.octaves.to_le_bytes());
        for v in [s.roughness, s.flatness] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(&self.points.to_le_bytes());

        let mut raw = Vec::with_capacity(self.heights.len() * 2);
        let mut prev = 0u16;
        for &h in &self.heights {
            raw.extend_from_slice(&h.wrapping_sub(prev).to_le_bytes());
            prev = h;
        }
        out.extend_from_slice(&miniz_oxide::deflate::compress_to_vec(&raw, 6));
        out
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, TerrainFormatError> {
        let err = |m: &str| TerrainFormatError(m.into());
        let mut r = bytes;
        let mut take = |n: usize| -> Result<&[u8], TerrainFormatError> {
            if r.len() < n {
                return Err(err("файл обрезан"));
            }
            let (a, b) = r.split_at(n);
            r = b;
            Ok(a)
        };
        if take(4)? != MAGIC {
            return Err(err("это не файл рельефа"));
        }
        let u32_ = |b: &[u8]| u32::from_le_bytes(b.try_into().unwrap());
        let f32_ = |b: &[u8]| f32::from_le_bytes(b.try_into().unwrap());
        let version = u32_(take(4)?);
        if version != FORMAT_VERSION {
            return Err(err(&format!("неизвестная версия формата {version}")));
        }
        let seed = u64::from_le_bytes(take(8)?.try_into().unwrap());
        let size = u32_(take(4)?);
        let base_height = f32_(take(4)?);
        let relief = f32_(take(4)?);
        let hill_scale = f32_(take(4)?);
        let octaves = u32_(take(4)?);
        let roughness = f32_(take(4)?);
        let flatness = f32_(take(4)?);
        let points = u32_(take(4)?);
        if !(2..=MAX_SIZE / GRID_STEP as u32 + 2).contains(&points) {
            return Err(err("неверный размер сетки"));
        }
        let count = points as usize * points as usize;
        let raw = miniz_oxide::inflate::decompress_to_vec_with_limit(r, count * 2)
            .map_err(|_| err("не удалось распаковать высоты"))?;
        if raw.len() != count * 2 {
            return Err(err("не то число высот"));
        }
        let mut heights = Vec::with_capacity(count);
        let mut prev = 0u16;
        for pair in raw.chunks_exact(2) {
            prev = prev.wrapping_add(u16::from_le_bytes([pair[0], pair[1]]));
            heights.push(prev);
        }
        Ok(Self {
            settings: TerrainSettings {
                seed,
                size,
                base_height,
                relief,
                hill_scale,
                octaves,
                roughness,
                flatness,
            },
            points,
            heights,
        })
    }
}

// --- Передача рельефа по сети ---

/// Кусок файла рельефа. Сервер шлёт файл подключившемуся игроку кусками,
/// клиент собирает их и создаёт у себя ресурс [`Terrain`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TerrainPiece {
    pub index: u32,
    pub total: u32,
    pub bytes: Vec<u8>,
}

/// Размер одного куска, байт.
pub const PIECE_SIZE: usize = 16 * 1024;

/// Канал для рельефа: надёжный, по порядку.
pub struct TerrainChannel;

/// Куски, которые клиент уже получил.
#[derive(Resource, Default)]
pub struct TerrainDownload {
    pieces: Vec<Option<Vec<u8>>>,
}

/// Собирает куски рельефа, пришедшие с сервера. Когда пришли все, создаёт
/// ресурс [`Terrain`]. На сервере сообщений нет, система ничего не делает.
pub fn receive_terrain(
    mut receivers: Query<&mut lightyear::prelude::MessageReceiver<TerrainPiece>>,
    mut download: ResMut<TerrainDownload>,
    mut commands: Commands,
) {
    for mut receiver in &mut receivers {
        for piece in receiver.receive() {
            let total = piece.total as usize;
            if download.pieces.len() != total {
                download.pieces = vec![None; total];
            }
            if let Some(slot) = download.pieces.get_mut(piece.index as usize) {
                *slot = Some(piece.bytes);
            }
            if !download.pieces.is_empty() && download.pieces.iter().all(Option::is_some) {
                let bytes: Vec<u8> = download.pieces.drain(..).flatten().flatten().collect();
                match TerrainData::from_bytes(&bytes) {
                    Ok(data) => {
                        info!(
                            "Рельеф получен: мир {} м, зерно {}",
                            data.settings.size, data.settings.seed
                        );
                        commands.insert_resource(Terrain::new(data));
                    }
                    Err(e) => error!("Рельеф с сервера не прочитан: {e}"),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn small() -> TerrainData {
        generate(&TerrainSettings::new(12345, 512))
    }

    #[test]
    fn same_seed_same_world() {
        assert_eq!(small(), small());
        let other = generate(&TerrainSettings::new(777, 512));
        assert_ne!(small().heights, other.heights);
    }

    #[test]
    fn heights_in_range() {
        let t = small();
        let s = &t.settings;
        assert_eq!(t.points, 65);
        for &h in &t.heights {
            let h = h as f32 / 100.0;
            assert!(h >= s.base_height - 0.01 && h <= s.base_height + s.relief + 0.01);
        }
        let min = *t.heights.iter().min().unwrap() as f32 / 100.0;
        let max = *t.heights.iter().max().unwrap() as f32 / 100.0;
        assert!(max - min > 2.0, "рельеф почти плоский: {min}..{max}");
    }

    /// Карта поменьше с тем же зерном = центр карты побольше.
    #[test]
    fn smaller_map_is_center_of_bigger() {
        let a = Terrain::new(generate(&TerrainSettings::new(5, 512)));
        let b = Terrain::new(generate(&TerrainSettings::new(5, 2048)));
        for (x, z) in [(0.0, 0.0), (100.0, -37.5), (-250.0, 250.0)] {
            assert!((a.height(x, z) - b.height(x, z)).abs() < 1e-3);
        }
    }

    #[test]
    fn file_round_trip() {
        let t = small();
        let bytes = t.to_bytes();
        assert_eq!(TerrainData::from_bytes(&bytes).unwrap(), t);
        assert!(TerrainData::from_bytes(&bytes[..bytes.len() / 2]).is_err());
    }

    /// Высота совпадает с точками поверхности и меняется без скачков.
    #[test]
    fn height_matches_surface_points() {
        let t = small();
        for (ix, iz) in [(0, 0), (3, -7), (-20, 15)] {
            let h = t.height(ix as f32 * SURFACE_STEP, iz as f32 * SURFACE_STEP);
            assert!((h - t.surface_point(ix, iz)).abs() < 1e-4);
        }
        let mut prev = t.height(-50.0, 10.0);
        let mut x = -50.0;
        while x < 50.0 {
            x += 0.05;
            let h = t.height(x, 10.0);
            assert!((h - prev).abs() < 0.1, "скачок высоты у x = {x}");
            prev = h;
        }
    }

    /// Ответы записаны заранее: если высота поменялась, старые миры и
    /// игроки с другой версией разойдутся с сервером.
    #[test]
    fn height_is_stable() {
        let t = small();
        let got = [t.height(0.0, 0.0), t.height(123.4, -56.7), t.height(-200.0, 199.0)];
        assert_eq!(got, [52.566177, 53.119858, 54.254105]);
    }
}
