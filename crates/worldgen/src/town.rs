//! Поселение изнутри (ПРЕДЛОЖЕНИЕ, в игру пока не подключено): улицы,
//! кварталы, районы, участки и дома на участках.
//!
//! Улицы сеткой кварталов с изломами (выбор «А»): узлы сетки чуть сдвинуты
//! случайно, поэтому улицы ломаются, а кварталы не квадратные. Через центр
//! идут две главные улицы. Село вытянуто вдоль главной улицы (как обычно в
//! сёлах умеренной полосы), за дворами задние проезды. Где вода, узлов и
//! улиц нет.
//!
//! Квартал режется на два ряда участков, каждый ряд смотрит на свою улицу.
//! На участке дом из [`crate::building`] фасадом к улице, если влезает;
//! в центре города вместо домов магазины и многоэтажки, в промышленном
//! районе склады ([`crate::special`]).

use crate::building::{CELL, generate_house};
use crate::special::{BuildingKind, ShopKind, pick_size};
use crate::hydro::{Hydro, Stream};
use crate::noise::{hash2, mix};
use crate::settlements::{Settlement, SettlementKind};

/// Точка на карте, м.
pub type P = (f32, f32);

/// Район.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum District {
    /// Центр города или городка: плотно, магазины, многоэтажки.
    Center,
    /// Жилые кварталы.
    Residential,
    /// Окраина: участки шире.
    Suburb,
    /// Склады и цеха.
    Industrial,
    /// Сельские дворы с огородами.
    Rural,
}

impl District {
    pub const ALL: [District; 5] = [
        District::Center,
        District::Residential,
        District::Suburb,
        District::Industrial,
        District::Rural,
    ];

    /// Ширина участка по улице, м.
    fn plot_width(self) -> f32 {
        match self {
            District::Center => 18.0,
            District::Residential => 22.0,
            District::Suburb => 28.0,
            District::Industrial => 50.0,
            District::Rural => 32.0,
        }
    }
}

/// Улица: отрезок между двумя узлами сетки.
#[derive(Clone, Debug, PartialEq)]
pub struct Street {
    pub a: P,
    pub b: P,
    /// Ширина проезжей части с тротуарами, м.
    pub width: f32,
    pub main: bool,
}

/// Что стоит на участке.
#[derive(Clone, Debug, PartialEq)]
pub enum Lot {
    /// Пусто: сад, огород, пустырь.
    Empty,
    /// Обычный дом: зерно плана и прямоугольник на земле.
    House {
        seed: u64,
        footprint: [P; 4],
    },
    /// Особое здание ([`crate::special`]): магазин, склад, многоэтажка.
    Special {
        kind: BuildingKind,
        seed: u64,
        footprint: [P; 4],
    },
}

/// Участок: четыре угла (перед слева, перед справа, зад справа, зад слева;
/// перед = сторона улицы).
#[derive(Clone, Debug, PartialEq)]
pub struct Plot {
    pub corners: [P; 4],
    pub district: District,
    pub lot: Lot,
}

/// Квартал между четырьмя улицами.
#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub corners: [P; 4],
    pub district: District,
}

/// Поселение изнутри.
#[derive(Clone, Debug, PartialEq)]
pub struct TownPlan {
    pub kind: SettlementKind,
    pub center: P,
    pub streets: Vec<Street>,
    pub blocks: Vec<Block>,
    pub plots: Vec<Plot>,
}

/// Шаг сетки вдоль и поперёк главной улицы, м.
fn block_size(k: SettlementKind) -> (f32, f32) {
    match k {
        SettlementKind::City => (130.0, 95.0),
        SettlementKind::Town => (115.0, 85.0),
        SettlementKind::Village => (110.0, 70.0),
        SettlementKind::Hamlet => (70.0, 60.0),
    }
}

/// Насколько вытянуто вдоль главной улицы (село длинное и узкое).
fn stretch(k: SettlementKind) -> (f32, f32) {
    match k {
        SettlementKind::Village => (1.6, 0.8),
        SettlementKind::Hamlet => (1.3, 0.8),
        _ => (1.0, 1.0),
    }
}

fn lerp(a: P, b: P, t: f32) -> P {
    (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
}

/// Точка внутри четырёхугольника по долям (s вдоль, t поперёк).
fn quad_point(q: &[P; 4], s: f32, t: f32) -> P {
    lerp(lerp(q[0], q[1], s), lerp(q[3], q[2], s), t)
}

fn sub_quad(q: &[P; 4], s0: f32, s1: f32, t0: f32, t1: f32) -> [P; 4] {
    [
        quad_point(q, s0, t0),
        quad_point(q, s1, t0),
        quad_point(q, s1, t1),
        quad_point(q, s0, t1),
    ]
}

fn len(a: P, b: P) -> f32 {
    ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt()
}

/// Случайное 0..1 из зерна и двух чисел.
fn roll(seed: u64, a: i64, b: i64) -> f32 {
    (hash2(seed, a, b) % 10_000) as f32 / 10_000.0
}

/// Строит поселение изнутри. Одинаковые входы = одинаковый результат.
pub fn plan_town(seed: u64, s: &Settlement, hydro: &Hydro) -> TownPlan {
    let seed = mix(seed ^ hash2(0x7077, s.x as i64, s.z as i64));
    let kind = s.kind;
    let (bw, bh) = block_size(kind);
    let (ru, rv) = (s.radius * stretch(kind).0, s.radius * stretch(kind).1);
    let angle = roll(seed, 1, 0) * std::f32::consts::PI;
    let (ca, sa) = (angle.cos(), angle.sin());
    let to_world = |u: f32, v: f32| (s.x + u * ca - v * sa, s.z + u * sa + v * ca);
    // Ручьи не мешают (труба под улицей), реки и озёра мешают.
    let wet = |p: P| {
        let i = hydro.index_at(p.0, p.1);
        hydro.lake_of[i] != 0 || hydro.stream(i) >= Some(Stream::River)
    };
    let lake = |p: P| hydro.lake_of[hydro.index_at(p.0, p.1)] != 0;

    // Узлы сетки.
    let ni = (ru / bw).ceil() as i64 + 1;
    let nj = (rv / bh).ceil() as i64 + 1;
    let cols = (2 * ni + 1) as usize;
    let at = |i: i64, j: i64| ((j + nj) as usize) * cols + (i + ni) as usize;
    let mut nodes: Vec<Option<P>> = vec![None; cols * (2 * nj + 1) as usize];
    for j in -nj..=nj {
        for i in -ni..=ni {
            // Края поселения неровные.
            let edge = 1.0 + 0.3 * (roll(seed, i * 7 + 3, j * 13 + 5) - 0.5);
            let (u0, v0) = (i as f32 * bw, j as f32 * bh);
            if (u0 / ru).powi(2) + (v0 / rv).powi(2) > edge * edge && (i, j) != (0, 0) {
                continue;
            }
            // Изломы: узел чуть сдвинут, главные улицы сдвинуты меньше.
            let ju = if j == 0 { 0.08 } else { 0.18 };
            let jv = if i == 0 { 0.08 } else { 0.18 };
            let du = (roll(seed, i, j * 31 + 1) - 0.5) * 2.0 * ju * bw;
            let dv = (roll(seed, i * 17 + 2, j) - 0.5) * 2.0 * jv * bh;
            let p = to_world(u0 + du, v0 + dv);
            if !wet(p) {
                nodes[at(i, j)] = Some(p);
            }
        }
    }

    let main_w = match kind {
        SettlementKind::City | SettlementKind::Town => 14.0,
        SettlementKind::Village => 10.0,
        SettlementKind::Hamlet => 7.0,
    };
    let side_w = match kind {
        SettlementKind::City | SettlementKind::Town => 9.0,
        _ => 6.0,
    };
    // Улица между узлами, если оба есть и по пути нет воды. Главные улицы
    // переходят реки по мостам, через озёра не идут.
    let edge = |a: Option<P>, b: Option<P>, main: bool| -> Option<(P, P)> {
        let (a, b) = (a?, b?);
        let blocked = if main {
            &lake as &dyn Fn(P) -> bool
        } else {
            &wet
        };
        let dry = (1..8).all(|k| !blocked(lerp(a, b, k as f32 / 8.0)));
        dry.then_some((a, b))
    };
    let mut streets = Vec::new();
    // Горизонтальные (вдоль главной) и вертикальные рёбра.
    let mut h_edge = vec![false; nodes.len()];
    let mut v_edge = vec![false; nodes.len()];
    for j in -nj..=nj {
        for i in -ni..=ni {
            if i < ni
                && let Some((a, b)) = edge(nodes[at(i, j)], nodes[at(i + 1, j)], j == 0)
            {
                h_edge[at(i, j)] = true;
                let main = j == 0;
                streets.push(Street {
                    a,
                    b,
                    width: if main { main_w } else { side_w },
                    main,
                });
            }
            if j < nj
                && let Some((a, b)) = edge(
                    nodes[at(i, j)],
                    nodes[at(i, j + 1)],
                    i == 0 && kind <= SettlementKind::Town,
                )
            {
                v_edge[at(i, j)] = true;
                let main = i == 0 && kind <= SettlementKind::Town;
                streets.push(Street {
                    a,
                    b,
                    width: if main { main_w } else { side_w },
                    main,
                });
            }
        }
    }

    // Кварталы и участки.
    let mut blocks = Vec::new();
    let mut plots = Vec::new();
    let mut has_block = vec![false; nodes.len()];
    for j in -nj..nj {
        for i in -ni..ni {
            let closed = h_edge[at(i, j)]
                && h_edge[at(i, j + 1)]
                && v_edge[at(i, j)]
                && v_edge[at(i + 1, j)];
            if !closed {
                continue;
            }
            has_block[at(i, j)] = true;
            let (Some(p00), Some(p10), Some(p11), Some(p01)) = (
                nodes[at(i, j)],
                nodes[at(i + 1, j)],
                nodes[at(i + 1, j + 1)],
                nodes[at(i, j + 1)],
            ) else {
                continue;
            };
            let q = [p00, p10, p11, p01];
            let c = quad_point(&q, 0.5, 0.5);
            let r = len(c, (s.x, s.z)) / s.radius;
            let district = match kind {
                SettlementKind::Village | SettlementKind::Hamlet => District::Rural,
                _ if r < 0.35 => District::Center,
                _ if r > 0.55 && roll(seed, i * 101, j * 7 + 9) < 0.15 => District::Industrial,
                _ if r < 0.75 => District::Residential,
                _ => District::Suburb,
            };
            blocks.push(Block {
                corners: q,
                district,
            });
            let w_of = |edge_main: bool| if edge_main { main_w } else { side_w };
            // Отступ от осей улиц: половина ширины улицы и тротуар.
            let s0 = (w_of(i == 0 && kind <= SettlementKind::Town) / 2.0 + 1.5)
                / len(p00, p10).min(len(p01, p11));
            let s1 = 1.0
                - (w_of(i + 1 == 0 && kind <= SettlementKind::Town) / 2.0 + 1.5)
                    / len(p00, p10).min(len(p01, p11));
            let t0 = (w_of(j == 0) / 2.0 + 1.5) / len(p00, p01).min(len(p10, p11));
            let t1 = 1.0 - (w_of(j + 1 == 0) / 2.0 + 1.5) / len(p00, p01).min(len(p10, p11));
            // Два ряда: передний смотрит на улицу j, задний на улицу j + 1.
            for (row, (ta, tb)) in [(t0, 0.5), (t1, 0.5)].into_iter().enumerate() {
                let along = len(quad_point(&q, s0, ta), quad_point(&q, s1, ta));
                let count = ((along / district.plot_width()).round() as usize).max(1);
                for k in 0..count {
                    let (a, b) = (
                        s0 + (s1 - s0) * k as f32 / count as f32,
                        s0 + (s1 - s0) * (k + 1) as f32 / count as f32,
                    );
                    // Перед участка всегда на улице: у заднего ряда углы
                    // переставлены, чтобы перед был первым.
                    let corners = if row == 0 {
                        sub_quad(&q, a, b, ta, tb)
                    } else {
                        let sq = sub_quad(&q, a, b, tb, ta);
                        [sq[3], sq[2], sq[1], sq[0]]
                    };
                    let id = (i * 1000 + j) * 4 + row as i64;
                    let lot = make_lot(seed, kind, district, &corners, id, k as i64, &|p: P| {
                        hydro.is_water(hydro.index_at(p.0, p.1))
                    });
                    plots.push(Plot {
                        corners,
                        district,
                        lot,
                    });
                }
            }
        }
    }

    // Сёла и хутора тянутся вдоль главной улицы: где за ней нет квартала,
    // дворы стоят прямо на улице, без задних проездов.
    if kind >= SettlementKind::Village {
        let depth = 45.0;
        let water = |p: P| hydro.is_water(hydro.index_at(p.0, p.1));
        for i in -ni..ni {
            if !h_edge[at(i, 0)] {
                continue;
            }
            let (Some(a), Some(b)) = (nodes[at(i, 0)], nodes[at(i + 1, 0)]) else {
                continue;
            };
            let l = len(a, b);
            let (ux, uz) = ((b.0 - a.0) / l, (b.1 - a.1) / l);
            for (side, block_at) in [(1.0f32, at(i, 0)), (-1.0, at(i, -1))] {
                if has_block[block_at] {
                    continue;
                }
                // Нормаль от улицы в сторону дворов.
                let (nx, nz) = (-uz * side, ux * side);
                let off = main_w / 2.0 + 1.5;
                let p = |s: f32, t: f32| (a.0 + ux * s + nx * t, a.1 + uz * s + nz * t);
                let count = ((l / District::Rural.plot_width()).round() as usize).max(1);
                for k in 0..count {
                    let (s0, s1) = (
                        l * k as f32 / count as f32,
                        l * (k + 1) as f32 / count as f32,
                    );
                    // Перед слева, перед справа: если смотреть с улицы.
                    let (fl, fr) = if side > 0.0 { (s1, s0) } else { (s0, s1) };
                    let corners = [
                        p(fl, off),
                        p(fr, off),
                        p(fr, off + depth),
                        p(fl, off + depth),
                    ];
                    let id = (i * 1000 + 999) * 4 + if side > 0.0 { 2 } else { 3 };
                    let lot = make_lot(seed, kind, District::Rural, &corners, id, k as i64, &water);
                    plots.push(Plot {
                        corners,
                        district: District::Rural,
                        lot,
                    });
                }
            }
        }
    }

    TownPlan {
        kind,
        center: (s.x, s.z),
        streets,
        blocks,
        plots,
    }
}

/// Прямоугольник на участке: ширина `w` вдоль улицы, глубина `d`, отступ от
/// улицы `front` м; `None`, если не влезает.
fn place_rect(c: &[P; 4], w: f32, d: f32, front: f32) -> Option<[P; 4]> {
    let fw = len(c[0], c[1]).min(len(c[3], c[2]));
    let depth = len(c[0], c[3]).min(len(c[1], c[2]));
    if w + 3.0 > fw || front + d + 3.0 > depth {
        return None;
    }
    // Оси участка: вдоль улицы и вглубь.
    let mid_front = lerp(c[0], c[1], 0.5);
    let mid_back = lerp(c[3], c[2], 0.5);
    let along = (c[1].0 - c[0].0, c[1].1 - c[0].1);
    let la = len((0.0, 0.0), along);
    let ax = (along.0 / la, along.1 / la);
    let inward = (mid_back.0 - mid_front.0, mid_back.1 - mid_front.1);
    let li = len((0.0, 0.0), inward);
    let iz = (inward.0 / li, inward.1 / li);
    let p = |u: f32, v: f32| {
        (
            mid_front.0 + ax.0 * u + iz.0 * v,
            mid_front.1 + ax.1 * u + iz.1 * v,
        )
    };
    Some([
        p(-w / 2.0, front),
        p(w / 2.0, front),
        p(w / 2.0, front + d),
        p(-w / 2.0, front + d),
    ])
}

fn make_lot(
    seed: u64,
    town: SettlementKind,
    district: District,
    c: &[P; 4],
    id: i64,
    k: i64,
    wet: &impl Fn(P) -> bool,
) -> Lot {
    if c.iter().any(|&p| wet(p)) || wet(quad_point(c, 0.5, 0.5)) {
        return Lot::Empty;
    }
    let r = roll(seed, id, k);
    let fw = len(c[0], c[1]).min(len(c[3], c[2]));
    let depth = len(c[0], c[3]).min(len(c[1], c[2]));
    // Особое здание: размер по месту на участке (с отступом `front` от
    // улицы и не глубже доли `share` участка), прямоугольник по размеру.
    let special = |kind: BuildingKind, front: f32, share: f32| {
        let bseed = hash2(seed ^ 0x5BEC, id, k);
        let max_w = ((fw - 4.0) / CELL).floor().max(0.0) as u32;
        let max_d = (((depth - front - 3.0) * share) / CELL).floor().max(0.0) as u32;
        let (w, d) = pick_size(kind, bseed, max_w, max_d)?;
        let footprint = place_rect(c, w as f32 * CELL, d as f32 * CELL, front)?;
        (!footprint.iter().any(|&p| wet(p))).then_some(Lot::Special {
            kind,
            seed: bseed,
            footprint,
        })
    };
    // Вид магазина и этажность по второму броску.
    let r2 = roll(mix(seed ^ 0x5407), id, k);
    let shop = match r2 {
        x if x < 0.4 => ShopKind::Grocery,
        x if x < 0.6 => ShopKind::Pharmacy,
        x if x < 0.8 => ShopKind::Clothing,
        _ => ShopKind::Hardware,
    };
    let floors = match town {
        SettlementKind::City => 4 + (r2 < 0.5) as u8,
        _ => 3 + (r2 < 0.5) as u8,
    };
    match district {
        District::Center if r < 0.55 => {
            special(BuildingKind::Shop(shop), 1.0, 0.6).unwrap_or(Lot::Empty)
        }
        District::Center => {
            special(BuildingKind::Apartments { floors }, 4.0, 0.7).unwrap_or(Lot::Empty)
        }
        District::Industrial if r < 0.85 => {
            special(BuildingKind::Warehouse, 8.0, 0.75).unwrap_or(Lot::Empty)
        }
        District::Industrial => Lot::Empty,
        _ => {
            let empty = match district {
                District::Residential => 0.1,
                District::Suburb => 0.2,
                _ => 0.25,
            };
            if r < empty {
                return Lot::Empty;
            }
            let setback = if district == District::Rural {
                3.0
            } else {
                6.0
            };
            // Пробуем несколько домов, берём первый, что влезает.
            for t in 0..4u64 {
                let hs = hash2(seed ^ 0xB11D, id, k * 8 + t as i64);
                let plan = generate_house(hs);
                let (w, d) = plan.size_m();
                if let Some(footprint) = place_rect(c, w, d, setback)
                    && !footprint.iter().any(|&p| wet(p))
                {
                    return Lot::House {
                        seed: hs,
                        footprint,
                    };
                }
            }
            Lot::Empty
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hydro::generate_hydro;
    use crate::relief::{ReliefSettings, generate_varied};
    use crate::settlements::place_settlements;

    /// У каждого поселения есть улицы и дома, дом лежит внутри своего
    /// участка, результат повторяется.
    #[test]
    fn towns_have_streets_and_houses() {
        let v = generate_varied(&ReliefSettings::new(42, 8192));
        let (hy, t) = generate_hydro(&v.terrain);
        let towns = place_settlements(42, &t, &hy, &v.landforms);
        for s in &towns {
            let plan = plan_town(42, s, &hy);
            assert_eq!(plan, plan_town(42, s, &hy));
            assert!(!plan.streets.is_empty(), "{s:?} без улиц");
            let houses = plan
                .plots
                .iter()
                .filter(|p| matches!(p.lot, Lot::House { .. }))
                .count();
            assert!(houses > 0, "{s:?} без домов");
            for p in &plan.plots {
                if let Lot::House { footprint, .. } = &p.lot {
                    let c = quad_point(&p.corners, 0.5, 0.5);
                    let far = p.corners.iter().map(|&q| len(c, q)).fold(0.0, f32::max);
                    for &f in footprint {
                        assert!(len(c, f) <= far + 0.01, "дом вылез за участок");
                    }
                }
            }
        }
    }
}
