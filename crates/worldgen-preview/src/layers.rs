//! Слои плана мира поверх карты: вода, позже поселения, дороги, леса.

use worldgen::hydro::{Hydro, Stream};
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
