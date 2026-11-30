//! Карта мира сверху: земля, тень склонов, линии высот, сетка.

use worldgen::terrain::TerrainData;

/// Линии сетки на карте, м.
const GRID_LINES: f32 = 256.0;

/// Цвет высоты: от самых низких мест мира (0) до самых высоких (1).
pub fn height_color(t: f32) -> [f32; 3] {
    const RAMP: [[f32; 3]; 5] = [
        [0.18, 0.36, 0.22],
        [0.33, 0.55, 0.32],
        [0.62, 0.66, 0.38],
        [0.66, 0.50, 0.32],
        [0.55, 0.40, 0.30],
    ];
    let pos = (t.clamp(0.0, 1.0) * 4.0).min(3.999);
    let i = pos as usize;
    let f = pos - i as f32;
    std::array::from_fn(|k| RAMP[i][k] + (RAMP[i + 1][k] - RAMP[i][k]) * f)
}

/// Карта мира сверху: север (−Z) вверху, восток (+X) справа.
/// `color(x, z, высота по сетке)` даёт цвет земли, `contour` = шаг линий высот, м.
pub fn draw_map(
    terrain: &TerrainData,
    px: f32,
    contour: f32,
    color: &(dyn Fn(f32, f32, f32) -> [f32; 3] + Sync),
) -> image::RgbImage {
    let half = terrain.half_size();
    let side = ((2.0 * half) / px).ceil().max(1.0) as u32;
    let world = |i: u32| -half + (i as f32 + 0.5) * px;

    // Высоты в центрах пикселей, по строкам в несколько потоков.
    let heights = rows_parallel(side, |row, out| {
        let z = world(row);
        for col in 0..side {
            out.push(terrain.height(world(col), z));
        }
    });
    let h = |c: u32, r: u32| heights[(r.min(side - 1) * side + c.min(side - 1)) as usize];
    // Линии высот по сетке высот, без мелких кочек: так они ровные.
    let plan = rows_parallel(side, |row, out| {
        let z = world(row);
        for col in 0..side {
            out.push(terrain.plan_height(world(col), z));
        }
    });
    let ph = |c: u32, r: u32| plan[(r.min(side - 1) * side + c.min(side - 1)) as usize];
    let pixels = rows_parallel(side, |row, out: &mut Vec<[u8; 3]>| {
        let z = world(row);
        for col in 0..side {
            let x = world(col);
            let mut c = color(x, z, ph(col, row));

            // Тень склонов: свет с северо-запада и сверху.
            let dx = (h(col + 1, row) - h(col.saturating_sub(1), row)) / (2.0 * px);
            let dz = (h(col, row + 1) - h(col, row.saturating_sub(1))) / (2.0 * px);
            let light = (1.0 + 4.0 * (dx + dz) * 0.7071).clamp(0.55, 1.35);
            c = c.map(|v| v * light);

            // Линии высот: соседний пиксель в другой полосе высоты.
            let band = |v: f32| (v / contour).floor();
            let here = band(ph(col, row));
            if band(ph(col + 1, row)) != here || band(ph(col, row + 1)) != here {
                c = c.map(|v| v * 0.78);
            }

            // Сетка и центр мира.
            let on_line = |v: f32| ((v + 0.5 * px).rem_euclid(GRID_LINES)) < px;
            if on_line(x) || on_line(z) {
                c = c.map(|v| v * 0.8 + 0.2);
            }
            if (x.abs() < px && z.abs() < 12.0) || (z.abs() < px && x.abs() < 12.0) {
                c = [0.9, 0.15, 0.1];
            }

            out.push(c.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8));
        }
    });

    let mut img = image::RgbImage::new(side, side);
    for (i, p) in pixels.into_iter().enumerate() {
        img.put_pixel(i as u32 % side, i as u32 / side, image::Rgb(p));
    }
    img
}

/// Считает строки картинки в нескольких потоках и склеивает по порядку.
pub fn rows_parallel<T: Send>(rows: u32, fill: impl Fn(u32, &mut Vec<T>) + Sync) -> Vec<T> {
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()) as u32;
    let per = rows.div_ceil(threads).max(1);
    std::thread::scope(|scope| {
        let handles: Vec<_> = (0..rows)
            .step_by(per as usize)
            .map(|start| {
                let fill = &fill;
                scope.spawn(move || {
                    let mut out = Vec::new();
                    for row in start..(start + per).min(rows) {
                        fill(row, &mut out);
                    }
                    out
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().unwrap())
            .collect()
    })
}


/// Цвет высоты в метрах над самыми низкими местами, как на физической карте:
/// низины зелёные, холмы жёлто-бурые, горы серые, вершины белые.
pub fn hypso_color(meters: f32) -> [f32; 3] {
    const STOPS: [(f32, [f32; 3]); 7] = [
        (0.0, [0.30, 0.50, 0.28]),
        (10.0, [0.42, 0.60, 0.32]),
        (30.0, [0.66, 0.70, 0.40]),
        (60.0, [0.74, 0.62, 0.42]),
        (110.0, [0.62, 0.48, 0.36]),
        (180.0, [0.58, 0.56, 0.54]),
        (260.0, [0.95, 0.95, 0.97]),
    ];
    let m = meters.max(0.0);
    for w in STOPS.windows(2) {
        let ((h0, c0), (h1, c1)) = (w[0], w[1]);
        if m <= h1 {
            let t = (m - h0) / (h1 - h0);
            return std::array::from_fn(|k| c0[k] + (c1[k] - c0[k]) * t);
        }
    }
    STOPS[STOPS.len() - 1].1
}
