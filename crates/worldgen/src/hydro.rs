//! Реки и озёра (ПРЕДЛОЖЕНИЕ, слой плана мира, в игру пока не подключён).
//!
//! Считается по сетке высот:
//! 1. Вода стекает за край мира. «Затопление с краёв» (priority flood):
//!    от краёв внутрь, всегда с самой низкой ещё не залитой точки. Каждая
//!    точка запоминает, откуда до неё дошли: туда с неё и течёт вода.
//!    Ямы по пути заливаются до уровня выхода из них: так получаются озёра.
//! 2. Сток: каждая точка получает дождь со своей клетки и всё, что в неё
//!    стекает. Где сток большой, там ручей, ещё больше река.
//! 3. Озеро: связная залитая область заметной глубины и площади.
//!
//! Большие и глубокие ямы (например, равнина в кольце холмов) озером не
//! заливаются: вода прорезает себе выход. От дна ямы вниз по течению,
//! через порог и дальше, прокладывается русло с небольшим уклоном, пока
//! не дойдёт до места ниже дна. Так получаются речные долины и ущелья
//! через холмы, как в настоящей местности. Озёрами остаются только
//! неглубокие и небольшие ямы. Поэтому [`generate_hydro`] отдаёт и рельеф
//! с прорезанными руслами. Всё в целых числах (мм).

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use crate::terrain::{GRID_STEP, TerrainData};

/// Сток, с которого начинается ручей, клеток сетки (клетка 8 × 8 м):
/// 1500 клеток ≈ 0,1 км² водосбора.
pub const STREAM_CELLS: u32 = 1500;
/// Сток реки и большой реки, клеток.
pub const RIVER_CELLS: u32 = 12_000;
pub const BIG_RIVER_CELLS: u32 = 60_000;
/// Озеро: глубже этого, м, и не меньше этого числа клеток.
const LAKE_DEPTH: f64 = 0.6;
const LAKE_MIN_CELLS: usize = 40;
/// Яма глубже этого, мм, или больше этого числа клеток прорезается, а не
/// заливается.
const LAKE_KEEP_DEPTH_MM: i64 = 4_000;
const LAKE_KEEP_CELLS: usize = 20_000;
/// Уклон прорезанного русла: мм на шаг сетки (8 м).
const CARVE_SLOPE_MM: i64 = 8;
/// Сколько раз прорезать заново (после прорезки могут открыться новые ямы).
const CARVE_PASSES: u32 = 4;

/// Класс водотока.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Stream {
    Brook,
    River,
    BigRiver,
}

#[derive(Clone, Debug)]
pub struct Lake {
    /// Уровень воды, м.
    pub level: f64,
    /// Точки сетки под водой.
    pub cells: Vec<u32>,
}

/// Вода на сетке высот мира.
pub struct Hydro {
    /// Точек сетки по стороне (как у рельефа).
    pub points: u32,
    /// Куда течёт вода из точки (номер точки), `u32::MAX` = за край мира.
    pub flow_to: Vec<u32>,
    /// Сток через точку, клеток водосбора.
    pub accum: Vec<u32>,
    /// Номер озера + 1 в точке, 0 = не озеро.
    pub lake_of: Vec<u32>,
    pub lakes: Vec<Lake>,
}

impl Hydro {
    /// Водоток в точке, если сток достаточный и это не озеро.
    pub fn stream(&self, i: usize) -> Option<Stream> {
        if self.lake_of[i] != 0 {
            return None;
        }
        match self.accum[i] {
            a if a >= BIG_RIVER_CELLS => Some(Stream::BigRiver),
            a if a >= RIVER_CELLS => Some(Stream::River),
            a if a >= STREAM_CELLS => Some(Stream::Brook),
            _ => None,
        }
    }

    /// Мировые координаты точки сетки (X, Z), м.
    pub fn point_xz(&self, i: u32) -> (f32, f32) {
        let n = self.points;
        let origin = -((n - 1) as f32) * GRID_STEP / 2.0;
        (origin + (i % n) as f32 * GRID_STEP, origin + (i / n) as f32 * GRID_STEP)
    }

    /// Ближайшая точка сетки к (X, Z).
    pub fn index_at(&self, x: f32, z: f32) -> usize {
        let n = self.points as i64;
        let origin = -((n - 1) as f32) * GRID_STEP / 2.0;
        let ix = (((x - origin) / GRID_STEP).round() as i64).clamp(0, n - 1);
        let iz = (((z - origin) / GRID_STEP).round() as i64).clamp(0, n - 1);
        (iz * n + ix) as usize
    }

    /// Вода в точке (озеро или река не меньше ручья).
    pub fn is_water(&self, i: usize) -> bool {
        self.lake_of[i] != 0 || self.stream(i).is_some()
    }
}

/// Восемь соседей: (dx, dz).
const NEIGHBORS: [(i64, i64); 8] = [(-1, 0), (1, 0), (0, -1), (0, 1), (-1, -1), (1, -1), (-1, 1), (1, 1)];

/// Результат затопления с краёв.
struct Flood {
    filled: Vec<i64>,
    flow_to: Vec<u32>,
    /// Точки в порядке заливки (от краёв внутрь).
    order: Vec<u32>,
}

fn flood(h: &[i64], n: usize) -> Flood {
    let total = n * n;
    let mut filled = vec![i64::MAX; total];
    let mut flow_to = vec![u32::MAX; total];
    let mut order: Vec<u32> = Vec::with_capacity(total);
    // (уровень, номер обхода, точка): при равном уровне раньше тот, кто раньше
    // попал в очередь, чтобы вода в залитых ямах текла к выходу.
    let mut heap: BinaryHeap<Reverse<(i64, u64, u32)>> = BinaryHeap::new();
    let mut tick = 0u64;
    for i in 0..total {
        let (x, z) = (i % n, i / n);
        if x == 0 || z == 0 || x == n - 1 || z == n - 1 {
            filled[i] = h[i];
            heap.push(Reverse((h[i], tick, i as u32)));
            tick += 1;
        }
    }
    let mut done = vec![false; total];
    while let Some(Reverse((level, _, i))) = heap.pop() {
        let i = i as usize;
        if done[i] {
            continue;
        }
        done[i] = true;
        order.push(i as u32);
        let (x, z) = ((i % n) as i64, (i / n) as i64);
        for (dx, dz) in NEIGHBORS {
            let (nx, nz) = (x + dx, z + dz);
            if nx < 0 || nz < 0 || nx >= n as i64 || nz >= n as i64 {
                continue;
            }
            let j = (nz as usize) * n + nx as usize;
            if done[j] || filled[j] != i64::MAX {
                continue;
            }
            filled[j] = h[j].max(level);
            flow_to[j] = i as u32;
            heap.push(Reverse((filled[j], tick, j as u32)));
            tick += 1;
        }
    }
    Flood { filled, flow_to, order }
}

/// Залитые области (ямы): точки, глубина и самая низкая точка.
struct Pit {
    cells: Vec<u32>,
    level: i64,
    max_depth: i64,
    bottom: usize,
}

fn pits(h: &[i64], f: &Flood, n: usize) -> Vec<Pit> {
    let total = n * n;
    let mut out = Vec::new();
    let mut seen = vec![false; total];
    for start in 0..total {
        if seen[start] || f.filled[start] <= h[start] {
            continue;
        }
        let level = f.filled[start];
        let mut cells = Vec::new();
        let mut stack = vec![start];
        seen[start] = true;
        let (mut max_depth, mut bottom) = (0, start);
        while let Some(i) = stack.pop() {
            cells.push(i as u32);
            if level - h[i] > max_depth {
                max_depth = level - h[i];
                bottom = i;
            }
            let (x, z) = ((i % n) as i64, (i / n) as i64);
            for (dx, dz) in NEIGHBORS {
                let (nx, nz) = (x + dx, z + dz);
                if nx < 0 || nz < 0 || nx >= n as i64 || nz >= n as i64 {
                    continue;
                }
                let j = (nz as usize) * n + nx as usize;
                if !seen[j] && f.filled[j] == level && f.filled[j] > h[j] {
                    seen[j] = true;
                    stack.push(j);
                }
            }
        }
        out.push(Pit { cells, level, max_depth, bottom });
    }
    out
}

/// Вода на рельефе. Отдаёт воду и рельеф с прорезанными руслами (тот же
/// вид, что у входа, другие только высоты вдоль русел).
pub fn generate_hydro(terrain: &TerrainData) -> (Hydro, TerrainData) {
    let n = terrain.points as usize;
    let total = n * n;
    // Высоты в мм, целыми: порядок обхода одинаковый везде.
    let mut h: Vec<i64> = terrain.heights.iter().map(|&v| v as i64 * 10).collect();

    // Прорезаем выходы из больших и глубоких ям: от дна вниз по течению.
    for _pass in 0..CARVE_PASSES {
    let first = flood(&h, n);
    let mut big: Vec<Pit> = pits(&h, &first, n)
        .into_iter()
        .filter(|p| p.max_depth > LAKE_KEEP_DEPTH_MM || p.cells.len() > LAKE_KEEP_CELLS)
        .collect();
    // Сначала самые глубокие: их русла потом подхватят мелкие.
    big.sort_by_key(|p| Reverse(p.max_depth));
    for pit in &big {
        let mut target = h[pit.bottom];
        let mut i = pit.bottom;
        let mut steps = 0;
        while first.flow_to[i] != u32::MAX && steps < total {
            i = first.flow_to[i] as usize;
            steps += 1;
            target -= CARVE_SLOPE_MM;
            if h[i] <= target {
                break;
            }
            let cut = h[i] - target;
            h[i] = target;
            // Склоны долины: соседи опускаются наполовину.
            if cut > 1_500 {
                let (x, z) = ((i % n) as i64, (i / n) as i64);
                for (dx, dz) in NEIGHBORS {
                    let (nx, nz) = (x + dx, z + dz);
                    if nx < 0 || nz < 0 || nx >= n as i64 || nz >= n as i64 {
                        continue;
                    }
                    let j = (nz as usize) * n + nx as usize;
                    h[j] = h[j].min(((h[j] + target) / 2 + 500).max(target));
                }
            }
        }
    }
    if big.is_empty() {
        break;
    }
    }

    let f = flood(&h, n);
    // Сток: от последних залитых (дальних от выхода) к первым.
    let mut accum = vec![1u32; total];
    for &i in f.order.iter().rev() {
        let to = f.flow_to[i as usize];
        if to != u32::MAX {
            accum[to as usize] = accum[to as usize].saturating_add(accum[i as usize]);
        }
    }

    // Озёра: оставшиеся ямы заметной глубины и площади.
    let mut lake_of = vec![0u32; total];
    let mut lakes = Vec::new();
    for pit in pits(&h, &f, n) {
        if pit.max_depth < (LAKE_DEPTH * 1000.0) as i64 || pit.cells.len() < LAKE_MIN_CELLS {
            continue;
        }
        let id = lakes.len() as u32 + 1;
        for &c in &pit.cells {
            lake_of[c as usize] = id;
        }
        lakes.push(Lake { level: pit.level as f64 / 1000.0, cells: pit.cells });
    }

    let carved = TerrainData {
        settings: terrain.settings.clone(),
        points: terrain.points,
        heights: h.iter().map(|&v| (v / 10).clamp(0, u16::MAX as i64) as u16).collect(),
    };
    (Hydro { points: n as u32, flow_to: f.flow_to, accum, lake_of, lakes }, carved)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::relief::{ReliefSettings, generate_varied};

    #[test]
    fn water_flows_off_the_map() {
        let v = generate_varied(&ReliefSettings::new(5, 2048));
        let (hy, _) = generate_hydro(&v.terrain);
        let n = hy.points as usize;
        // Из любой точки по течению выходим за край, без петель.
        for start in (0..n * n).step_by(997) {
            let mut i = start;
            let mut steps = 0;
            while hy.flow_to[i] != u32::MAX {
                i = hy.flow_to[i] as usize;
                steps += 1;
                assert!(steps <= n * n, "петля от точки {start}");
            }
            let (x, z) = (i % n, i / n);
            assert!(x == 0 || z == 0 || x == n - 1 || z == n - 1);
        }
        // Весь дождь уходит за край.
        let out: u64 = (0..n * n).filter(|&i| hy.flow_to[i] == u32::MAX).map(|i| hy.accum[i] as u64).sum();
        assert_eq!(out, (n * n) as u64);
    }

    #[test]
    fn big_map_has_rivers() {
        let v = generate_varied(&ReliefSettings::new(42, 8192));
        let (hy, _) = generate_hydro(&v.terrain);
        let rivers = (0..hy.accum.len()).filter(|&i| hy.stream(i) >= Some(Stream::River)).count();
        assert!(rivers > 200, "рек почти нет: {rivers}");
    }
}
