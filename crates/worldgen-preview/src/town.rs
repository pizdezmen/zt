//! Картинка поселения изнутри: районы, улицы, участки, дома с комнатами.

use worldgen::building::{CELL, Edge, HousePlan, generate_house};
use worldgen::special::{BuildingKind, generate};
use worldgen::town::{District, Lot, TownPlan};

use worldgen::hydro::Hydro;

use crate::canvas::Canvas;
use crate::houses::room_color;
use crate::layers::draw_water;

pub fn district_color(d: District) -> [u8; 3] {
    match d {
        District::Center => [222, 196, 178],
        District::Residential => [214, 222, 186],
        District::Suburb => [196, 222, 176],
        District::Industrial => [200, 200, 206],
        District::Rural => [188, 214, 150],
    }
}

/// Поселение на картинке `side` px, `px` метров в пикселе.
pub fn draw_town(plan: &TownPlan, hydro: &Hydro, side: u32, px: f32) -> image::RgbImage {
    let mut c = Canvas::around(plan.center, side, px, [150, 186, 120]);
    draw_water(&mut c, hydro);
    for b in &plan.blocks {
        c.polygon(&b.corners, district_color(b.district), 1.0);
    }
    for s in plan
        .streets
        .iter()
        .filter(|s| !s.main)
        .chain(plan.streets.iter().filter(|s| s.main))
    {
        c.line(
            s.a,
            s.b,
            s.width,
            if s.main {
                [120, 116, 112]
            } else {
                [158, 154, 150]
            },
        );
    }
    for p in &plan.plots {
        c.outline(&p.corners, 0.4_f32.max(px * 0.6), [140, 150, 120]);
        match &p.lot {
            Lot::Empty => {}
            Lot::House { seed, footprint } => draw_house(&mut c, &generate_house(*seed), footprint),
            Lot::Special { kind, seed, footprint } => {
                // Первый этаж здания, обведён цветом вида: рыжий магазин,
                // сиреневая многоэтажка, серый склад.
                let len = |a: (f32, f32), b: (f32, f32)| ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt();
                let cells = |m: f32| (m / CELL).round() as u32;
                let (w, d) = (cells(len(footprint[0], footprint[1])), cells(len(footprint[0], footprint[3])));
                let b = generate(*kind, *seed, w, d);
                let color = match kind {
                    BuildingKind::Shop(_) => [196, 120, 96],
                    BuildingKind::Apartments { .. } => [150, 120, 150],
                    _ => [130, 136, 150],
                };
                block(&mut c, footprint, color);
                draw_house(&mut c, &b.floors[0], footprint);
            }
        }
    }
    c.img
}

fn block(c: &mut Canvas, q: &[(f32, f32); 4], color: [u8; 3]) {
    c.polygon(q, color, 1.0);
    c.outline(q, c.px.max(0.4), [60, 50, 50]);
}

/// Дом: комнаты цветом, стены тёмным, входная дверь красной.
fn draw_house(c: &mut Canvas, plan: &HousePlan, q: &[(f32, f32); 4]) {
    let (w, d) = (plan.width as f32, plan.depth as f32);
    // Клетка плана (x, z) → точка мира внутри прямоугольника дома.
    let at = |x: f32, z: f32| {
        let (s, t) = (x / w, z / d);
        let a = (
            q[0].0 + (q[1].0 - q[0].0) * s,
            q[0].1 + (q[1].1 - q[0].1) * s,
        );
        let b = (
            q[3].0 + (q[2].0 - q[3].0) * s,
            q[3].1 + (q[2].1 - q[3].1) * s,
        );
        (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
    };
    for z in 0..plan.depth {
        for x in 0..plan.width {
            if let Some(r) = plan.room_at(x as i64, z as i64) {
                let (xf, zf) = (x as f32, z as f32);
                let cell = [
                    at(xf, zf),
                    at(xf + 1.0, zf),
                    at(xf + 1.0, zf + 1.0),
                    at(xf, zf + 1.0),
                ];
                c.polygon(&cell, room_color(plan.rooms[r as usize].kind), 1.0);
            }
        }
    }
    let wall = c.px.max(0.25);
    let color = |e: Edge| match e {
        Edge::Wall => Some([60, 50, 45]),
        Edge::Window => Some([90, 150, 220]),
        Edge::FrontDoor => Some([210, 40, 40]),
        Edge::Gate => Some([214, 140, 30]),
        Edge::Railing => Some([120, 120, 130]),
        Edge::Door | Edge::None => None,
    };
    for z in 0..plan.depth {
        for x in 0..=plan.width {
            if let Some(col) = color(plan.edge_x(x, z)) {
                c.line(
                    at(x as f32, z as f32),
                    at(x as f32, z as f32 + 1.0),
                    wall,
                    col,
                );
            }
        }
    }
    for z in 0..=plan.depth {
        for x in 0..plan.width {
            if let Some(col) = color(plan.edge_z(x, z)) {
                c.line(
                    at(x as f32, z as f32),
                    at(x as f32 + 1.0, z as f32),
                    wall,
                    col,
                );
            }
        }
    }
}
