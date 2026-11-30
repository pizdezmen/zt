//! Слои плана мира поверх карты: вода, поселения, дороги, позже леса.

use worldgen::hydro::{Hydro, Stream};
use worldgen::roads::{RoadClass, RoadNet};
use worldgen::settlements::{Settlement, SettlementKind};
use worldgen::terrain::GRID_STEP;

use crate::canvas::Canvas;

pub const WATER: [u8; 3] = [64, 122, 196];

/// Озёра и реки.
pub fn draw_water(c: &mut Canvas, hy: &Hydro) {
    for lake in &hy.lakes {
        for &i in &lake.cells {
            let (x, z) = hy.point_xz(i);
            c.square(x, z, GRID_STEP, WATER, 1.0);
        }
    }
    // Сначала мелкие, потом крупные, чтобы реки лежали поверх ручьёв.
    for class in [Stream::Brook, Stream::River, Stream::BigRiver] {
        let width = match class {
            Stream::Brook => 2.5,
            Stream::River => 8.0,
            Stream::BigRiver => 18.0,
        };
        for i in 0..hy.accum.len() {
            if hy.stream(i) != Some(class) {
                continue;
            }
            let to = hy.flow_to[i];
            if to == u32::MAX {
                continue;
            }
            let a = hy.point_xz(i as u32);
            let b = hy.point_xz(to);
            c.line(a, b, width, WATER);
        }
    }
}

/// Цвет поселения по ступени.
pub fn settlement_color(k: SettlementKind) -> [u8; 3] {
    match k {
        SettlementKind::City => [150, 30, 40],
        SettlementKind::Town => [205, 60, 50],
        SettlementKind::Village => [235, 135, 40],
        SettlementKind::Hamlet => [240, 200, 60],
    }
}

/// Поселения: пятно застройки и тёмная точка в центре.
pub fn draw_settlements(c: &mut Canvas, list: &[Settlement]) {
    for s in list {
        c.disk(s.x, s.z, s.radius, settlement_color(s.kind), 0.65);
    }
    for s in list {
        c.disk(
            s.x,
            s.z,
            (s.radius * 0.18).max(c.px * 1.5),
            [40, 20, 20],
            1.0,
        );
    }
}

/// Дороги: трассы тёмные и широкие, дороги светлее, грунтовки тонкие
/// коричневые; мосты чёрными квадратиками.
pub fn draw_roads(c: &mut Canvas, net: &RoadNet) {
    for class in [RoadClass::Track, RoadClass::Road, RoadClass::Highway] {
        let (w, color) = match class {
            RoadClass::Track => (4.0, [150, 110, 70]),
            RoadClass::Road => (8.0, [235, 225, 205]),
            RoadClass::Highway => (14.0, [60, 55, 60]),
        };
        for r in net.roads.iter().filter(|r| r.class == class) {
            for w2 in r.points.windows(2) {
                c.line(w2[0], w2[1], w, color);
            }
        }
    }
    for &(x, z, _) in &net.bridges {
        c.square(x, z, 24.0, [20, 20, 20], 1.0);
    }
}
