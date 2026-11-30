//! План мира для игры: рельеф по областям, вода и дороги одним вызовом.
//!
//! [`build_world`] собирает то, что раньше рисовалось только на картинках
//! предпросмотра: рельеф по областям ([`crate::relief`]), реки и озёра
//! ([`crate::hydro`]), поселения ([`crate::settlements`]) и дороги между ними
//! ([`crate::roads`]) с улицами внутри поселений ([`crate::town`]). Рельеф
//! уходит в обычный [`TerrainData`], а вода и дороги в [`WorldPlan`]: его
//! сервер хранит в `saves/<мир>/plan.bin` и отдаёт игроку вместе с рельефом.
//!
//! Дома, леса и поля в план пока не входят.

use crate::hydro::{Hydro, generate_hydro};
use crate::relief::{ReliefSettings, generate_varied};
use crate::roads::{RoadClass, build_roads};
use crate::settlements::place_settlements;
use crate::terrain::{GRID_STEP, TerrainData};
use crate::town::plan_town;

/// Озеро: ровная вода на уровне `level` над точками сетки высот `cells`
/// (номер = iz · points + ix).
#[derive(Clone, Debug, PartialEq)]
pub struct LakeWater {
    pub level: f32,
    pub cells: Vec<u32>,
}

/// Точка реки: место, высота воды и ширина русла, м.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RiverPoint {
    pub x: f32,
    pub z: f32,
    pub y: f32,
    pub width: f32,
}

/// Вид дороги в игре.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RoadKind {
    Highway,
    Road,
    Track,
    /// Главная улица поселения.
    MainStreet,
    Street,
}

impl RoadKind {
    /// Ширина полотна, м.
    pub fn width(self) -> f32 {
        match self {
            RoadKind::Highway => 8.0,
            RoadKind::Road => 6.0,
            RoadKind::Track => 3.5,
            RoadKind::MainStreet => 8.0,
            RoadKind::Street => 6.0,
        }
    }

    fn code(self) -> u8 {
        self as u8
    }

    fn from_code(c: u8) -> Option<Self> {
        Some(match c {
            0 => RoadKind::Highway,
            1 => RoadKind::Road,
            2 => RoadKind::Track,
            3 => RoadKind::MainStreet,
            4 => RoadKind::Street,
            _ => return None,
        })
    }
}

/// Дорога: ломаная по земле.
#[derive(Clone, Debug, PartialEq)]
pub struct PlanRoad {
    pub kind: RoadKind,
    pub points: Vec<(f32, f32)>,
}

/// Вода и дороги мира. У старых миров (без файла плана) пустой.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WorldPlan {
    pub lakes: Vec<LakeWater>,
    pub rivers: Vec<Vec<RiverPoint>>,
    pub roads: Vec<PlanRoad>,
    /// Где появляются игроки, м (X, Z).
    pub spawn: (f32, f32),
}

/// Глубина русла, м: ручей, река, большая река.
const CHANNEL_DEPTH: [f32; 3] = [0.7, 1.6, 2.6];
/// Уровень воды в русле (доля глубины ниже берега). Подобран так, чтобы
/// вода пересекала склоны русла на ширине [`RIVER_WIDTH`]: точки сетки
/// через 8 м, русло опущено в точке реки (у большой реки и в соседних
/// вполовину), между точками земля идёт прямо.
const WATER_DEPTH_SHARE: [f32; 3] = [0.8, 0.5, 0.45];
/// Насколько ниже берега вода там, где класса нет (устье в озеро и т. п.), м.
const WATER_BELOW_BANK: f32 = 0.3;
/// Ширина воды, м.
const RIVER_WIDTH: [f32; 3] = [2.5, 8.0, 18.0];

/// Строит рельеф и план мира по зерну и размеру.
pub fn build_world(seed: u64, size: u32) -> (TerrainData, WorldPlan) {
    let varied = generate_varied(&ReliefSettings::new(seed, size));
    let (hydro, mut terrain) = generate_hydro(&varied.terrain);
    let towns = place_settlements(seed, &terrain, &hydro, &varied.landforms);
    let net = build_roads(&terrain, &hydro, &varied.landforms, &towns);

    let mut roads: Vec<PlanRoad> = net
        .roads
        .iter()
        .map(|r| PlanRoad {
            kind: match r.class {
                RoadClass::Highway => RoadKind::Highway,
                RoadClass::Road => RoadKind::Road,
                RoadClass::Track => RoadKind::Track,
            },
            points: r.points.clone(),
        })
        .collect();
    for t in &towns {
        for s in plan_town(seed, t, &hydro).streets {
            roads.push(PlanRoad {
                kind: if s.main {
                    RoadKind::MainStreet
                } else {
                    RoadKind::Street
                },
                points: vec![s.a, s.b],
            });
        }
    }

    let rivers = trace_rivers(&hydro, &terrain);
    carve_channels(&hydro, &mut terrain);
    let lakes = hydro
        .lakes
        .iter()
        .map(|l| LakeWater {
            level: l.level as f32,
            cells: l.cells.clone(),
        })
        .collect();

    // Игроки появляются в самом крупном поселении, иначе на сухом месте у центра.
    let spawn = towns
        .iter()
        .min_by_key(|t| t.kind)
        .map(|t| (t.x, t.z))
        .unwrap_or_else(|| dry_near_center(&hydro));
    (
        terrain,
        WorldPlan {
            lakes,
            rivers,
            roads,
            spawn,
        },
    )
}

fn dry_near_center(hydro: &Hydro) -> (f32, f32) {
    (0..hydro.accum.len())
        .filter(|&i| !hydro.is_water(i))
        .map(|i| hydro.point_xz(i as u32))
        .min_by(|a, b| (a.0 * a.0 + a.1 * a.1).total_cmp(&(b.0 * b.0 + b.1 * b.1)))
        .unwrap_or((0.0, 0.0))
}

/// Реки ломаными: от каждого истока вниз по течению, пока не встретится уже
/// пройденная точка (слияние), озеро или край мира.
fn trace_rivers(hydro: &Hydro, terrain: &TerrainData) -> Vec<Vec<RiverPoint>> {
    let n = hydro.accum.len();
    let mut upstream = vec![0u8; n];
    for i in 0..n {
        let to = hydro.flow_to[i];
        if hydro.stream(i).is_some() && to != u32::MAX {
            upstream[to as usize] = upstream[to as usize].saturating_add(1);
        }
    }
    let point = |i: usize| -> RiverPoint {
        let (x, z) = hydro.point_xz(i as u32);
        let h = terrain.heights[i] as f32 / 100.0;
        match hydro.stream(i) {
            Some(s) => RiverPoint {
                x,
                z,
                y: h - CHANNEL_DEPTH[s as usize] * WATER_DEPTH_SHARE[s as usize],
                width: RIVER_WIDTH[s as usize],
            },
            // Устье в озере: вода на уровне озера.
            None => {
                let lake = hydro.lake_of[i];
                let y = if lake != 0 {
                    hydro.lakes[lake as usize - 1].level as f32
                } else {
                    h - WATER_BELOW_BANK
                };
                RiverPoint {
                    x,
                    z,
                    y,
                    width: 2.5,
                }
            }
        }
    };
    let mut seen = vec![false; n];
    let mut out = Vec::new();
    // Истоки по порядку номеров: результат не зависит ни от чего, кроме мира.
    for start in 0..n {
        if hydro.stream(start).is_none() || upstream[start] != 0 {
            continue;
        }
        let mut chain = Vec::new();
        let mut i = start;
        loop {
            chain.push(point(i));
            if seen[i] || hydro.stream(i).is_none() {
                break;
            }
            seen[i] = true;
            let to = hydro.flow_to[i];
            if to == u32::MAX {
                break;
            }
            i = to as usize;
        }
        // Вода не течёт в гору: уровень вниз по течению не выше, чем выше.
        for k in 1..chain.len() {
            chain[k].y = chain[k].y.min(chain[k - 1].y);
        }
        if chain.len() >= 2 {
            out.push(chain);
        }
    }
    out
}

/// Опускает землю под реками, чтобы вода текла в русле, а не поверх травы.
fn carve_channels(hydro: &Hydro, terrain: &mut TerrainData) {
    let n = terrain.points as i64;
    let mut lower = vec![0.0f32; terrain.heights.len()];
    for i in 0..hydro.accum.len() {
        let Some(s) = hydro.stream(i) else { continue };
        let depth = CHANNEL_DEPTH[s as usize];
        let (x, z) = ((i as i64) % n, (i as i64) / n);
        // Большая река шире шага сетки: опускает и соседние точки (вполовину).
        let reach = if RIVER_WIDTH[s as usize] > 2.0 * GRID_STEP {
            1
        } else {
            0
        };
        for dz in -reach..=reach {
            for dx in -reach..=reach {
                let (xx, zz) = (x + dx, z + dz);
                if xx < 0 || zz < 0 || xx >= n || zz >= n {
                    continue;
                }
                let d = if dx == 0 && dz == 0 {
                    depth
                } else {
                    depth * 0.5
                };
                let j = (zz * n + xx) as usize;
                lower[j] = lower[j].max(d);
            }
        }
        // Шаг по диагонали: опускаем и два угла между точками, иначе
        // посередине шага земля выше воды и река рвётся на лужи.
        let to = hydro.flow_to[i];
        if to != u32::MAX {
            let (tx, tz) = ((to as i64) % n, (to as i64) / n);
            if tx != x && tz != z {
                for (cx, cz) in [(tx, z), (x, tz)] {
                    let j = (cz * n + cx) as usize;
                    lower[j] = lower[j].max(depth * 0.6);
                }
            }
        }
    }
    for (h, d) in terrain.heights.iter_mut().zip(lower) {
        *h = h.saturating_sub((d * 100.0).round() as u16);
    }
}

// --- Файл плана ---
//
// `saves/<мир>/plan.bin` и то же по сети: метка "ZTPL", версия, затем
// сжатое тело (озёра, реки, дороги, точка появления).

const MAGIC: &[u8; 4] = b"ZTPL";
const FORMAT_VERSION: u32 = 1;

#[derive(Debug)]
pub struct PlanFormatError(pub String);

impl std::fmt::Display for PlanFormatError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "файл плана мира повреждён: {}", self.0)
    }
}

impl std::error::Error for PlanFormatError {}

struct Writer(Vec<u8>);

impl Writer {
    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn f32(&mut self, v: f32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8], PlanFormatError> {
        if self.0.len() < n {
            return Err(PlanFormatError("файл обрезан".into()));
        }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Ok(a)
    }
    fn u32(&mut self) -> Result<u32, PlanFormatError> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn f32(&mut self) -> Result<f32, PlanFormatError> {
        Ok(f32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn u8(&mut self) -> Result<u8, PlanFormatError> {
        Ok(self.take(1)?[0])
    }
    /// Длина списка, не больше того, что вообще может уместиться в остатке.
    fn len(&mut self, item: usize) -> Result<usize, PlanFormatError> {
        let n = self.u32()? as usize;
        if n.saturating_mul(item) > self.0.len() {
            return Err(PlanFormatError("неверная длина списка".into()));
        }
        Ok(n)
    }
}

impl WorldPlan {
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut w = Writer(Vec::new());
        w.f32(self.spawn.0);
        w.f32(self.spawn.1);
        w.u32(self.lakes.len() as u32);
        for l in &self.lakes {
            w.f32(l.level);
            w.u32(l.cells.len() as u32);
            for &c in &l.cells {
                w.u32(c);
            }
        }
        w.u32(self.rivers.len() as u32);
        for r in &self.rivers {
            w.u32(r.len() as u32);
            for p in r {
                for v in [p.x, p.z, p.y, p.width] {
                    w.f32(v);
                }
            }
        }
        w.u32(self.roads.len() as u32);
        for r in &self.roads {
            w.0.push(r.kind.code());
            w.u32(r.points.len() as u32);
            for &(x, z) in &r.points {
                w.f32(x);
                w.f32(z);
            }
        }
        let mut out = Vec::new();
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&FORMAT_VERSION.to_le_bytes());
        out.extend_from_slice(&(w.0.len() as u32).to_le_bytes());
        out.extend_from_slice(&miniz_oxide::deflate::compress_to_vec(&w.0, 6));
        out
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, PlanFormatError> {
        let err = |m: &str| PlanFormatError(m.into());
        let mut head = Reader(bytes);
        if head.take(4)? != MAGIC {
            return Err(err("это не файл плана мира"));
        }
        let version = head.u32()?;
        if version != FORMAT_VERSION {
            return Err(err(&format!("неизвестная версия формата {version}")));
        }
        let size = head.u32()? as usize;
        if size > 512 << 20 {
            return Err(err("слишком большой"));
        }
        let body = miniz_oxide::inflate::decompress_to_vec_with_limit(head.0, size)
            .map_err(|_| err("не удалось распаковать"))?;
        let mut r = Reader(&body);
        let spawn = (r.f32()?, r.f32()?);
        let mut lakes = Vec::new();
        for _ in 0..r.len(8)? {
            let level = r.f32()?;
            let cells = (0..r.len(4)?).map(|_| r.u32()).collect::<Result<_, _>>()?;
            lakes.push(LakeWater { level, cells });
        }
        let mut rivers = Vec::new();
        for _ in 0..r.len(4)? {
            let mut chain = Vec::new();
            for _ in 0..r.len(16)? {
                let (x, z, y, width) = (r.f32()?, r.f32()?, r.f32()?, r.f32()?);
                chain.push(RiverPoint { x, z, y, width });
            }
            rivers.push(chain);
        }
        let mut roads = Vec::new();
        for _ in 0..r.len(5)? {
            let kind = RoadKind::from_code(r.u8()?).ok_or_else(|| err("неизвестный вид дороги"))?;
            let points = (0..r.len(8)?)
                .map(|_| Ok((r.f32()?, r.f32()?)))
                .collect::<Result<_, PlanFormatError>>()?;
            roads.push(PlanRoad { kind, points });
        }
        Ok(WorldPlan {
            lakes,
            rivers,
            roads,
            spawn,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn world_has_water_roads_and_saves() {
        let (t, plan) = build_world(42, 4096);
        assert!(!plan.rivers.is_empty(), "нет рек");
        assert!(!plan.roads.is_empty(), "нет дорог");
        let back = WorldPlan::from_bytes(&plan.to_bytes()).unwrap();
        assert_eq!(plan, back);
        // Тот же мир по тому же зерну.
        let (t2, plan2) = build_world(42, 4096);
        assert_eq!(t, t2);
        assert_eq!(plan, plan2);
        // Точка появления на суше.
        let (x, z) = plan.spawn;
        assert!(x.abs() < t.half_size() && z.abs() < t.half_size());
        // Вода в реке не выше берега.
        for r in &plan.rivers {
            for p in r {
                assert!(
                    p.y <= t.plan_height(p.x, p.z) + 3.0,
                    "вода над землёй в {p:?}"
                );
            }
        }
        assert!(WorldPlan::from_bytes(b"ZTPL").is_err());
        assert_eq!(
            WorldPlan::from_bytes(&WorldPlan::default().to_bytes()).unwrap(),
            WorldPlan::default()
        );
    }
}
