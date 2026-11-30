//! Рисование поверх карты в мировых координатах (метры).

/// Картинка карты и как метры переводятся в пиксели.
pub struct Canvas {
    pub img: image::RgbImage,
    /// Половина стороны мира, м: левый верхний угол картинки = (−half, −half).
    pub half: f32,
    /// Метров в пикселе.
    pub px: f32,
    /// Центр картинки в мире, м.
    pub center: (f32, f32),
}

impl Canvas {
    pub fn new(img: image::RgbImage, half: f32, px: f32) -> Self {
        Self {
            img,
            half,
            px,
            center: (0.0, 0.0),
        }
    }

    /// Пустая картинка `side` × `side` px с центром в точке мира `center`.
    pub fn around(center: (f32, f32), side: u32, px: f32, background: [u8; 3]) -> Self {
        Self {
            img: image::RgbImage::from_pixel(side, side, image::Rgb(background)),
            half: side as f32 * px / 2.0,
            px,
            center,
        }
    }

    /// Закрашивает многоугольник (точки мира).
    pub fn polygon(&mut self, pts: &[(f32, f32)], c: [u8; 3], alpha: f32) {
        let p: Vec<(f32, f32)> = pts.iter().map(|&(x, z)| self.to_px(x, z)).collect();
        let (y0, y1) = p
            .iter()
            .fold((f32::MAX, f32::MIN), |a, q| (a.0.min(q.1), a.1.max(q.1)));
        for iy in y0.floor() as i64..=y1.ceil() as i64 {
            let y = iy as f32 + 0.5;
            let mut xs: Vec<f32> = Vec::new();
            for k in 0..p.len() {
                let (a, b) = (p[k], p[(k + 1) % p.len()]);
                if (a.1 <= y) != (b.1 <= y) {
                    xs.push(a.0 + (y - a.1) / (b.1 - a.1) * (b.0 - a.0));
                }
            }
            xs.sort_by(f32::total_cmp);
            for pair in xs.chunks(2) {
                if let [xa, xb] = pair {
                    for ix in (xa - 0.5).ceil() as i64..=(xb - 0.5).floor() as i64 {
                        self.blend(ix, iy, c, alpha);
                    }
                }
            }
        }
    }

    /// Контур многоугольника линией шириной `w` м.
    pub fn outline(&mut self, pts: &[(f32, f32)], w: f32, c: [u8; 3]) {
        for k in 0..pts.len() {
            self.line(pts[k], pts[(k + 1) % pts.len()], w, c);
        }
    }

    /// Пиксель (дробный) для точки мира.
    pub fn to_px(&self, x: f32, z: f32) -> (f32, f32) {
        (
            (x - self.center.0 + self.half) / self.px,
            (z - self.center.1 + self.half) / self.px,
        )
    }

    fn blend(&mut self, ix: i64, iy: i64, c: [u8; 3], alpha: f32) {
        if ix < 0 || iy < 0 || ix as u32 >= self.img.width() || iy as u32 >= self.img.height() {
            return;
        }
        let p = self.img.get_pixel_mut(ix as u32, iy as u32);
        for k in 0..3 {
            p.0[k] = (p.0[k] as f32 * (1.0 - alpha) + c[k] as f32 * alpha).round() as u8;
        }
    }

    /// Круг радиусом `r` м (не меньше полпикселя).
    pub fn disk(&mut self, x: f32, z: f32, r: f32, c: [u8; 3], alpha: f32) {
        let (cx, cy) = self.to_px(x, z);
        let rp = (r / self.px).max(0.5);
        let (x0, x1) = ((cx - rp).floor() as i64, (cx + rp).ceil() as i64);
        let (y0, y1) = ((cy - rp).floor() as i64, (cy + rp).ceil() as i64);
        for iy in y0..=y1 {
            for ix in x0..=x1 {
                let (dx, dy) = (ix as f32 + 0.5 - cx, iy as f32 + 0.5 - cy);
                if dx * dx + dy * dy <= rp * rp {
                    self.blend(ix, iy, c, alpha);
                }
            }
        }
    }

    /// Отрезок шириной `w` м.
    pub fn line(&mut self, a: (f32, f32), b: (f32, f32), w: f32, c: [u8; 3]) {
        let len = ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt();
        let steps = (len / (self.px * 0.5)).ceil().max(1.0) as u32;
        for s in 0..=steps {
            let t = s as f32 / steps as f32;
            self.disk(
                a.0 + (b.0 - a.0) * t,
                a.1 + (b.1 - a.1) * t,
                w / 2.0,
                c,
                1.0,
            );
        }
    }

    /// Квадрат со стороной `side` м с центром в (x, z).
    pub fn square(&mut self, x: f32, z: f32, side: f32, c: [u8; 3], alpha: f32) {
        let (x0, y0) = self.to_px(x - side / 2.0, z - side / 2.0);
        let (x1, y1) = self.to_px(x + side / 2.0, z + side / 2.0);
        for iy in y0.floor() as i64..(y1.ceil() as i64).max(y0.floor() as i64 + 1) {
            for ix in x0.floor() as i64..(x1.ceil() as i64).max(x0.floor() as i64 + 1) {
                self.blend(ix, iy, c, alpha);
            }
        }
    }
}
