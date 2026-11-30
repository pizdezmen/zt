//! Дороги между поселениями (ПРЕДЛОЖЕНИЕ, в игру пока не подключено).
//!
//! Три класса, как в настоящей местности:
//! - трасса: связывает города и городки (дерево кратчайших связей плюс
//!   объезды, где по дереву выходит сильно длиннее, чем напрямую);
//! - дорога: от каждого села к ближайшему городку или уже связанному селу;
//! - грунтовка: от хутора к ближайшему селу или городку.
//!
//! Путь ищется по сетке 16 м (A*): подъёмы дорогие, мосты через реки ещё
//! дороже, через озёра нельзя. Уже проложенная дорога дешёвая, поэтому
//! новые дороги вливаются в старые, а не идут рядом.

use std::cmp::Ordering;
use std::collections::BinaryHeap;

use crate::hydro::{Hydro, Stream};
use crate::relief::Landform;
use crate::settlements::{Settlement, SettlementKind};
use crate::terrain::{GRID_STEP, TerrainData};

/// Класс дороги.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RoadClass {
    Track,
    Road,
    Highway,
}

/// Кусок дороги: ломаная в метрах. Там, где новая дорога идёт по старой,
/// куска нет, поэтому дороги не дублируются.
#[derive(Clone, Debug, PartialEq)]
pub struct Road {
    pub class: RoadClass,
    pub points: Vec<(f32, f32)>,
}

/// Дорожная сеть мира.
pub struct RoadNet {
    pub roads: Vec<Road>,
    /// Мосты: место и класс дороги.
    pub bridges: Vec<(f32, f32, RoadClass)>,
}

impl RoadNet {
    /// Длина дорог класса, м.
    pub fn length(&self, class: RoadClass) -> f32 {
        self.roads
            .iter()
            .filter(|r| r.class == class)
            .flat_map(|r| r.points.windows(2))
            .map(|w| ((w[1].0 - w[0].0).powi(2) + (w[1].1 - w[0].1).powi(2)).sqrt())
            .sum()
    }
}

/// Шаг сетки поиска пути, точек сетки высот.
const STEP: usize = 2;
/// Уклон, при котором дорога вчетверо дороже ровной.
const GRADE: f32 = 0.05;
/// Цена моста, м пути: через ручей, реку, большую реку.
const BRIDGE_COST: [f32; 3] = [60.0, 500.0, 1600.0];
/// Во сколько раз дешевле ехать по уже проложенной дороге.
const REUSE: f32 = 0.3;
/// Трасса нужна, если по сети выходит длиннее, чем во столько раз напрямую.
const DETOUR: f32 = 1.6;
/// Сёла ближе этого, м, связываются ещё и между собой.
const VILLAGE_LINK: f32 = 2600.0;

struct Grid<'a> {
    terrain: &'a TerrainData,
    hydro: &'a Hydro,
    landforms: &'a [Landform],
    /// Точек сетки высот по стороне.
    n: usize,
    /// Точек сетки поиска по стороне.
    m: usize,
    /// Класс уже проложенной дороги + 1 в точке сетки поиска, 0 = нет.
    road: Vec<u8>,
}

impl Grid<'_> {
    fn fine(&self, gx: usize, gz: usize) -> usize {
        (gz * STEP).min(self.n - 1) * self.n + (gx * STEP).min(self.n - 1)
    }

    fn xz(&self, g: usize) -> (f32, f32) {
        let origin = -((self.n - 1) as f32) * GRID_STEP / 2.0;
        let (gx, gz) = (g % self.m, g / self.m);
        (
            origin + (gx * STEP) as f32 * GRID_STEP,
            origin + (gz * STEP) as f32 * GRID_STEP,
        )
    }

    fn node(&self, x: f32, z: f32) -> usize {
        let origin = -((self.n - 1) as f32) * GRID_STEP / 2.0;
        let k = |v: f32| {
            (((v - origin) / (GRID_STEP * STEP as f32)).round().max(0.0) as usize).min(self.m - 1)
        };
        let (gx, gz) = (k(x), k(z));
        // Ближайшая точка сетки может попасть в озеро: берём соседнюю сухую.
        let dry = |g: usize| self.hydro.lake_of[self.fine(g % self.m, g / self.m)] == 0;
        let mut best = gz * self.m + gx;
        if !dry(best) {
            for r in 1..4usize {
                let near = (gz.saturating_sub(r)..=(gz + r).min(self.m - 1))
                    .flat_map(|zz| {
                        (gx.saturating_sub(r)..=(gx + r).min(self.m - 1))
                            .map(move |xx| zz * self.m + xx)
                    })
                    .find(|&g| dry(g));
                if let Some(g) = near {
                    best = g;
                    break;
                }
            }
        }
        best
    }

    /// Самый крупный водоток или озеро вокруг точки сетки высот (с соседями,
    /// чтобы шаг по диагонали не проскакивал реку шириной в одну точку).
    fn water(&self, i: usize) -> Option<Option<Stream>> {
        let (x, z) = ((i % self.n) as i64, (i / self.n) as i64);
        let mut best: Option<Option<Stream>> = None;
        for dz in -1..=1 {
            for dx in -1..=1 {
                let (xx, zz) = (x + dx, z + dz);
                if xx < 0 || zz < 0 || xx >= self.n as i64 || zz >= self.n as i64 {
                    continue;
                }
                let j = (zz * self.n as i64 + xx) as usize;
                if self.hydro.lake_of[j] != 0 && dx == 0 && dz == 0 {
                    return Some(None);
                }
                if let Some(s) = self.hydro.stream(j) {
                    best = Some(best.flatten().max(Some(s)));
                }
            }
        }
        best
    }

    /// Цена шага между соседними точками сетки поиска; `None` = нельзя.
    fn step_cost(&self, a: usize, b: usize, diag: bool) -> Option<f32> {
        let (fa, fb) = (
            self.fine(a % self.m, a / self.m),
            self.fine(b % self.m, b / self.m),
        );
        let len = GRID_STEP * STEP as f32 * if diag { std::f32::consts::SQRT_2 } else { 1.0 };
        if self.road[b] != 0 && self.road[a] != 0 {
            return Some(len * REUSE);
        }
        let dh = (self.terrain.heights[fb] as f32 - self.terrain.heights[fa] as f32) / 100.0;
        let g = dh.abs() / len / GRADE;
        let mut cost = len * (1.0 + 3.0 * g * g);
        if self.landforms[fb] == Landform::Mountains {
            cost *= 1.5;
        }
        match self.water(fb) {
            Some(None) => return None,
            Some(Some(s)) if self.water(fa).is_none() => cost += BRIDGE_COST[s as usize],
            _ => {}
        }
        Some(cost)
    }

    /// Самый дешёвый путь из `from` в `to` (A*), точки сетки поиска.
    fn path(&self, from: usize, to: usize) -> Option<Vec<usize>> {
        #[derive(PartialEq)]
        struct Item(f32, usize);
        impl Eq for Item {}
        impl Ord for Item {
            fn cmp(&self, o: &Self) -> Ordering {
                o.0.total_cmp(&self.0).then(o.1.cmp(&self.1))
            }
        }
        impl PartialOrd for Item {
            fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
                Some(self.cmp(o))
            }
        }
        let m = self.m;
        let (tx, tz) = ((to % m) as f32, (to / m) as f32);
        let unit = GRID_STEP * STEP as f32 * REUSE;
        let guess = |g: usize| {
            (((g % m) as f32 - tx).powi(2) + ((g / m) as f32 - tz).powi(2)).sqrt() * unit
        };
        let mut cost = vec![f32::MAX; m * m];
        let mut prev = vec![u32::MAX; m * m];
        let mut heap = BinaryHeap::new();
        cost[from] = 0.0;
        heap.push(Item(guess(from), from));
        while let Some(Item(_, g)) = heap.pop() {
            if g == to {
                let mut out = vec![to];
                let mut c = to;
                while c != from {
                    c = prev[c] as usize;
                    out.push(c);
                }
                out.reverse();
                return Some(out);
            }
            let (x, z) = ((g % m) as i64, (g / m) as i64);
            for (dx, dz) in [
                (-1, 0),
                (1, 0),
                (0, -1),
                (0, 1),
                (-1, -1),
                (1, -1),
                (-1, 1),
                (1, 1),
            ] {
                let (nx, nz) = (x + dx, z + dz);
                if nx < 0 || nz < 0 || nx >= m as i64 || nz >= m as i64 {
                    continue;
                }
                let nb = (nz * m as i64 + nx) as usize;
                let Some(step) = self.step_cost(g, nb, dx != 0 && dz != 0) else {
                    continue;
                };
                let c = cost[g] + step;
                if c < cost[nb] {
                    cost[nb] = c;
                    prev[nb] = g as u32;
                    heap.push(Item(c + guess(nb), nb));
                }
            }
        }
        None
    }
}

/// Упрощает ломаную: убирает точки, отходящие от прямой меньше `tol` м.
fn simplify(p: &[(f32, f32)], tol: f32) -> Vec<(f32, f32)> {
    if p.len() < 3 {
        return p.to_vec();
    }
    let (a, b) = (p[0], p[p.len() - 1]);
    let (dx, dz) = (b.0 - a.0, b.1 - a.1);
    let len = (dx * dx + dz * dz).sqrt().max(1e-3);
    let (mut far, mut at) = (0.0, 0);
    for (k, q) in p.iter().enumerate().take(p.len() - 1).skip(1) {
        let d = ((q.0 - a.0) * dz - (q.1 - a.1) * dx).abs() / len;
        if d > far {
            far = d;
            at = k;
        }
    }
    if far <= tol {
        return vec![a, b];
    }
    let mut left = simplify(&p[..=at], tol);
    left.pop();
    left.extend(simplify(&p[at..], tol));
    left
}

fn dist(a: &Settlement, b: &Settlement) -> f32 {
    ((a.x - b.x).powi(2) + (a.z - b.z).powi(2)).sqrt()
}

/// Прокладывает дороги между поселениями. Одинаковые входы = одинаковый
/// результат.
pub fn build_roads(
    terrain: &TerrainData,
    hydro: &Hydro,
    landforms: &[Landform],
    towns: &[Settlement],
) -> RoadNet {
    let n = terrain.points as usize;
    let m = (n - 1) / STEP + 1;
    let mut grid = Grid {
        terrain,
        hydro,
        landforms,
        n,
        m,
        road: vec![0; m * m],
    };
    let mut net = RoadNet {
        roads: Vec::new(),
        bridges: Vec::new(),
    };

    // Какие пары связать и каким классом.
    let mut links: Vec<(usize, usize, RoadClass)> = Vec::new();
    let big: Vec<usize> = (0..towns.len())
        .filter(|&i| towns[i].kind <= SettlementKind::Town)
        .collect();
    // Трассы: дерево кратчайших связей (Прим) между городами и городками.
    let mut in_tree = vec![false; towns.len()];
    if let Some(&first) = big.first() {
        in_tree[first] = true;
        for _ in 1..big.len() {
            let best = big
                .iter()
                .filter(|&&a| in_tree[a])
                .flat_map(|&a| big.iter().filter(|&&b| !in_tree[b]).map(move |&b| (a, b)))
                .min_by(|p, q| {
                    dist(&towns[p.0], &towns[p.1]).total_cmp(&dist(&towns[q.0], &towns[q.1]))
                });
            if let Some((a, b)) = best {
                in_tree[b] = true;
                links.push((a, b, RoadClass::Highway));
            }
        }
        // Объезды: пара, между которыми по дереву сильно длиннее, чем напрямую.
        let mut extra = Vec::new();
        for (k, &a) in big.iter().enumerate() {
            for &b in &big[k + 1..] {
                let direct = dist(&towns[a], &towns[b]);
                if tree_distance(towns, &links, a, b) > DETOUR * direct {
                    extra.push((direct, a, b));
                }
            }
        }
        extra.sort_by(|p, q| p.0.total_cmp(&q.0));
        for (direct, a, b) in extra {
            if tree_distance(towns, &links, a, b) > DETOUR * direct {
                links.push((a, b, RoadClass::Highway));
            }
        }
    }
    // Дороги: каждое село к ближайшему городку или уже связанному селу.
    let mut joined: Vec<usize> = big.clone();
    let mut villages: Vec<usize> = (0..towns.len())
        .filter(|&i| towns[i].kind == SettlementKind::Village)
        .collect();
    let near_big = |v: usize| {
        big.iter()
            .map(|&b| dist(&towns[v], &towns[b]))
            .fold(f32::MAX, f32::min)
    };
    villages.sort_by(|&a, &b| near_big(a).total_cmp(&near_big(b)).then(a.cmp(&b)));
    for &v in &villages {
        if let Some(&to) = joined
            .iter()
            .min_by(|&&a, &&b| dist(&towns[v], &towns[a]).total_cmp(&dist(&towns[v], &towns[b])))
        {
            links.push((v, to, RoadClass::Road));
        }
        joined.push(v);
    }
    for (k, &a) in villages.iter().enumerate() {
        for &b in &villages[k + 1..] {
            let linked = links
                .iter()
                .any(|l| (l.0, l.1) == (a, b) || (l.0, l.1) == (b, a));
            if !linked && dist(&towns[a], &towns[b]) < VILLAGE_LINK {
                links.push((a, b, RoadClass::Road));
            }
        }
    }
    // Грунтовки: хутор к ближайшему не-хутору.
    for h in (0..towns.len()).filter(|&i| towns[i].kind == SettlementKind::Hamlet) {
        if let Some(&to) = joined
            .iter()
            .min_by(|&&a, &&b| dist(&towns[h], &towns[a]).total_cmp(&dist(&towns[h], &towns[b])))
        {
            links.push((h, to, RoadClass::Track));
        }
    }

    // Прокладка: сначала крупные, чтобы мелкие вливались в них.
    for (a, b, class) in links {
        let from = grid.node(towns[a].x, towns[a].z);
        let to = grid.node(towns[b].x, towns[b].z);
        let Some(path) = grid.path(from, to) else {
            continue;
        };
        // Режем путь на куски там, где он идёт не по старой дороге.
        let mut piece: Vec<(f32, f32)> = Vec::new();
        let flush = |piece: &mut Vec<(f32, f32)>, net: &mut RoadNet| {
            if piece.len() >= 2 {
                net.roads.push(Road {
                    class,
                    points: simplify(piece, 4.0),
                });
            }
            piece.clear();
        };
        for (k, &g) in path.iter().enumerate() {
            let old = grid.road[g] != 0 && k > 0 && grid.road[path[k - 1]] != 0;
            if old {
                flush(&mut piece, &mut net);
                piece.push(grid.xz(g));
                continue;
            }
            piece.push(grid.xz(g));
            if k > 0 {
                let (fa, fb) = (
                    grid.fine(path[k - 1] % m, path[k - 1] / m),
                    grid.fine(g % m, g / m),
                );
                if grid.water(fb).flatten().is_some() && grid.water(fa).is_none() {
                    let (x, z) = grid.xz(g);
                    net.bridges.push((x, z, class));
                }
            }
        }
        flush(&mut piece, &mut net);
        for &g in &path {
            grid.road[g] = grid.road[g].max(class as u8 + 1);
        }
    }
    net
}

/// Расстояние по уже выбранным связям (по прямым), `f32::MAX` если не связаны.
fn tree_distance(
    towns: &[Settlement],
    links: &[(usize, usize, RoadClass)],
    a: usize,
    b: usize,
) -> f32 {
    let mut best = vec![f32::MAX; towns.len()];
    let mut done = vec![false; towns.len()];
    best[a] = 0.0;
    loop {
        let Some(u) = (0..towns.len())
            .filter(|&i| !done[i] && best[i] < f32::MAX)
            .min_by(|&i, &j| best[i].total_cmp(&best[j]))
        else {
            return f32::MAX;
        };
        if u == b {
            return best[u];
        }
        done[u] = true;
        for &(p, q, _) in links {
            let v = if p == u {
                q
            } else if q == u {
                p
            } else {
                continue;
            };
            let d = best[u] + dist(&towns[u], &towns[v]);
            if d < best[v] {
                best[v] = d;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hydro::generate_hydro;
    use crate::relief::{ReliefSettings, generate_varied};
    use crate::settlements::place_settlements;

    /// На большой карте есть все классы дорог, ни одна точка дороги не стоит
    /// в озере, и результат повторяется.
    #[test]
    fn roads_on_big_map() {
        let v = generate_varied(&ReliefSettings::new(42, 8192));
        let (hy, t) = generate_hydro(&v.terrain);
        let towns = place_settlements(42, &t, &hy, &v.landforms);
        let net = build_roads(&t, &hy, &v.landforms, &towns);
        for c in [RoadClass::Highway, RoadClass::Road, RoadClass::Track] {
            assert!(net.length(c) > 500.0, "мало {c:?}: {} м", net.length(c));
        }
        for r in &net.roads {
            for &(x, z) in &r.points {
                assert_eq!(
                    hy.lake_of[hy.index_at(x, z)],
                    0,
                    "дорога в озере в ({x}, {z})"
                );
            }
        }
        let again = build_roads(&t, &hy, &v.landforms, &towns);
        assert_eq!(net.roads, again.roads);
    }
}
