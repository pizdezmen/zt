//! Разный рельеф по областям (ПРЕДЛОЖЕНИЕ, в игру пока не подключён).
//!
//! Сейчас в игре весь мир одна равнина с небольшими перепадами
//! ([`crate::terrain::generate`]). Здесь мир делится на области разного
//! рельефа, как в настоящей местности умеренной Евразии: равнины, холмы,
//! возвышенности и горы. Области крупные (километры) и плавно переходят друг
//! в друга. Результат того же вида, что и у нынешнего генератора
//! ([`TerrainData`]), так что потом его можно подключить к игре без
//! переделки остального.
//!
//! Как считается высота точки:
//! 1. Медленный шум областей (ширина [`ReliefSettings::region_scale`]) даёт
//!    число 0..1. По нему точка относится к равнине, холмам, возвышенности
//!    или горам; на границах вес плавно перетекает.
//! 2. У каждого типа своя форма: равнина как сейчас (перепад метры), холмы
//!    десятки метров, возвышенность выше и шире, горы острыми хребтами.
//! 3. Высоты смешиваются по весам.

use serde::{Deserialize, Serialize};

use crate::noise::{mix, value_noise_f64};
use crate::terrain::{GRID_STEP, MAX_SIZE, MIN_SIZE, TerrainData, TerrainSettings};

/// Тип рельефа области.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Landform {
    Plain,
    Hills,
    Uplands,
    Mountains,
}

impl Landform {
    pub const ALL: [Landform; 4] = [Landform::Plain, Landform::Hills, Landform::Uplands, Landform::Mountains];
}

/// Настройки рельефа по областям. Одинаковые настройки = одинаковый мир.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReliefSettings {
    pub seed: u64,
    /// Сторона мира, м.
    pub size: u32,
    /// Ширина областей, м: на таком расстоянии рельеф заметно меняется.
    pub region_scale: f64,
    /// Доля мира под каждым типом примерно: границы по шуму областей (0..1).
    /// Ниже `hills_from` равнина, дальше холмы, возвышенность, горы.
    pub hills_from: f64,
    pub uplands_from: f64,
    pub mountains_from: f64,
    /// Наибольшая высота хребтов над подножием, м.
    pub mountain_height: f64,
    /// Самые низкие места мира, м.
    pub base_height: f64,
}

impl ReliefSettings {
    pub fn new(seed: u64, size: u32) -> Self {
        Self {
            seed,
            size: size.clamp(MIN_SIZE, MAX_SIZE),
            region_scale: 2600.0,
            hills_from: 0.46,
            uplands_from: 0.62,
            mountains_from: 0.74,
            mountain_height: 220.0,
            base_height: 50.0,
        }
    }
}

/// Мир с рельефом по областям: высоты в том же виде, что у игры, и тип
/// рельефа в каждой точке сетки высот.
pub struct VariedRelief {
    pub terrain: TerrainData,
    /// Преобладающий тип рельефа в каждой точке сетки (как `terrain.heights`).
    pub landforms: Vec<Landform>,
}

impl VariedRelief {
    /// Тип рельефа в ближайшей точке сетки высот.
    pub fn landform_at(&self, x: f32, z: f32) -> Landform {
        let n = self.terrain.points as i64;
        let origin = -((n - 1) as f32) * GRID_STEP / 2.0;
        let ix = (((x - origin) / GRID_STEP).round() as i64).clamp(0, n - 1);
        let iz = (((z - origin) / GRID_STEP).round() as i64).clamp(0, n - 1);
        self.landforms[(iz * n + ix) as usize]
    }
}

/// Ширина плавного перехода между типами (в единицах шума областей).
const BLEND: f64 = 0.06;

fn smoothstep(e0: f64, e1: f64, x: f64) -> f64 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Каждый слой шума повёрнут на свой угол, чтобы клетки шума не
/// выстраивались по осям (иначе хребты и края областей идут квадратами).
fn rotate(layer: u32, x: f64, z: f64) -> (f64, f64) {
    // Углы заранее: косинус и синус для 0.6 · (номер + 1) рад.
    const ROT: [(f64, f64); 8] = [
        (0.825_335_6, 0.564_642_5),
        (0.362_357_8, 0.932_039_1),
        (-0.227_202_1, 0.973_847_6),
        (-0.737_393_7, 0.675_463_2),
        (-0.989_992_5, 0.141_120_0),
        (-0.896_758_4, -0.442_520_4),
        (-0.490_260_3, -0.871_575_8),
        (0.087_498_6, -0.996_164_6),
    ];
    let (c, s) = ROT[layer as usize % ROT.len()];
    (x * c - z * s, x * s + z * c)
}

/// Сумма слоёв шума −1..1: `octaves` слоёв, каждый вдвое мельче и слабее.
pub(crate) fn fbm(seed: u64, x: f64, z: f64, scale: f64, octaves: u32, gain: f64) -> f64 {
    let mut sum = 0.0;
    let mut amp = 1.0;
    let mut norm = 0.0;
    let mut freq = 1.0 / scale;
    for o in 0..octaves {
        let (rx, rz) = rotate(o, x, z);
        sum += amp * value_noise_f64(mix(seed ^ (o as u64).wrapping_mul(0x9E37_79B9)), rx * freq, rz * freq);
        norm += amp;
        amp *= gain;
        freq *= 2.0;
    }
    sum / norm
}

/// Хребты: 1 там, где шум проходит через ноль, 0 вдали. Слои острее.
fn ridged(seed: u64, x: f64, z: f64, scale: f64, octaves: u32) -> f64 {
    let mut sum = 0.0;
    let mut amp = 1.0;
    let mut norm = 0.0;
    let mut freq = 1.0 / scale;
    let mut weight = 1.0;
    for o in 0..octaves {
        let (rx, rz) = rotate(o + 3, x, z);
        let n = value_noise_f64(mix(seed ^ 0x5EED ^ (o as u64).wrapping_mul(0x632B_E59B)), rx * freq, rz * freq);
        let r = (1.0 - n.abs() * 1.6).max(0.0);
        let r = r * r * weight;
        weight = (r * 1.5).clamp(0.0, 1.0);
        sum += amp * r;
        norm += amp;
        amp *= 0.5;
        freq *= 2.0;
    }
    sum / norm
}

/// Шум областей 0..1.
pub fn region_value(s: &ReliefSettings, x: f64, z: f64) -> f64 {
    let n = fbm(mix(s.seed ^ 0xA11A), x, z, s.region_scale, 3, 0.45);
    // Растягиваем: сумма слоёв редко доходит до краёв.
    ((n * 1.7).clamp(-1.0, 1.0) + 1.0) / 2.0
}

/// Веса типов рельефа по шуму областей: равнина, холмы, возвышенность, горы.
fn weights(s: &ReliefSettings, r: f64) -> [f64; 4] {
    let h = smoothstep(s.hills_from - BLEND, s.hills_from + BLEND, r);
    let u = smoothstep(s.uplands_from - BLEND, s.uplands_from + BLEND, r);
    let m = smoothstep(s.mountains_from - BLEND, s.mountains_from + BLEND, r);
    [1.0 - h, h - u, u - m, m]
}

/// Высота точки, м.
///
/// Рельеф меняется плавно вместе с шумом областей `r`: чем больше `r`, тем
/// выше подъём местности, крупнее неровности и сильнее хребты. Поэтому между
/// равниной и горами нет ступенек, местность постепенно поднимается.
pub fn height_at(s: &ReliefSettings, x: f64, z: f64) -> (f64, Landform) {
    let seed = s.seed;
    // Края областей чуть изгибаем, чтобы они не были гладкими пятнами.
    let wx = x + 300.0 * fbm(mix(seed ^ 0x77), x, z, 900.0, 2, 0.5);
    let wz = z + 300.0 * fbm(mix(seed ^ 0x78), x, z, 900.0, 2, 0.5);
    let r = region_value(s, wx, wz);
    let w = weights(s, r);

    // Общий подъём местности: от 0 на равнинах до ~120 м под горами.
    let t = smoothstep(s.hills_from - 0.08, s.mountains_from + 0.12, r);
    let lift = 120.0 * t * (0.6 + 0.4 * t);
    // Неровности: на равнине как сейчас (±4 м), на холмах до ±25 м.
    let amp = 4.0 + 21.0 * smoothstep(s.hills_from - BLEND, s.uplands_from + BLEND, r);
    let detail = amp * fbm(mix(seed ^ 0x10), x, z, 450.0, 5, 0.5);
    // Хребты только в горах.
    let ridge_w = smoothstep(s.mountains_from - BLEND, s.mountains_from + 2.0 * BLEND, r);
    let ridges = s.mountain_height * ridge_w * ridged(mix(seed ^ 0x40), wx, wz, 1300.0, 6);
    let h = s.base_height + 6.0 + lift + detail + ridges;
    let main = (0..4).max_by(|&a, &b| w[a].total_cmp(&w[b])).unwrap_or(0);
    (h.max(s.base_height), Landform::ALL[main])
}

/// Строит мир с рельефом по областям на той же сетке высот, что и игра.
pub fn generate_varied(s: &ReliefSettings) -> VariedRelief {
    let cells = (s.size as f32 / (2.0 * GRID_STEP)).ceil() as u32 * 2;
    let points = cells + 1;
    let origin = -(cells as f64) * GRID_STEP as f64 / 2.0;
    let mut heights = Vec::with_capacity((points * points) as usize);
    let mut landforms = Vec::with_capacity((points * points) as usize);
    let mut top = 0.0f64;
    for iz in 0..points {
        let z = origin + iz as f64 * GRID_STEP as f64;
        for ix in 0..points {
            let x = origin + ix as f64 * GRID_STEP as f64;
            let (h, l) = height_at(s, x, z);
            top = top.max(h);
            heights.push((h * 100.0).round().clamp(0.0, u16::MAX as f64) as u16);
            landforms.push(l);
        }
    }
    let mut settings = TerrainSettings::new(s.seed, s.size);
    settings.base_height = s.base_height as f32;
    // Перепад нужен игре для оттенка травы: берём настоящий.
    settings.relief = (top - s.base_height).max(1.0) as f32;
    VariedRelief {
        terrain: TerrainData { settings, points, heights },
        landforms,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_seed_same_relief() {
        let a = generate_varied(&ReliefSettings::new(3, 1024));
        let b = generate_varied(&ReliefSettings::new(3, 1024));
        assert_eq!(a.terrain, b.terrain);
    }

    /// На большой карте есть все типы рельефа, и горы заметно выше равнин.
    #[test]
    fn all_landforms_on_big_map() {
        let v = generate_varied(&ReliefSettings::new(11, 16384));
        for l in Landform::ALL {
            let n = v.landforms.iter().filter(|&&x| x == l).count();
            assert!(n > v.landforms.len() / 50, "{l:?}: {n} точек из {}", v.landforms.len());
        }
        let max = *v.terrain.heights.iter().max().unwrap() as f64 / 100.0;
        assert!(max > 200.0, "горы низкие: {max}");
    }
}
