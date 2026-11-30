//! Хэши и шум. Только целочисленные операции, сложение и умножение, чтобы
//! результат совпадал на любом процессоре (сервер и клиент считают одно и то же).

/// Перемешивание битов (splitmix64).
pub fn mix(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

pub fn hash2(seed: u64, ix: i64, iz: i64) -> u64 {
    mix(seed ^ mix((ix as u64).wrapping_mul(0x8CB9_2BA7_2F3D_8DD7) ^ (iz as u64)))
}

/// Случайное число -1..1 для целой точки.
pub fn hash_unit(seed: u64, ix: i32, iz: i32) -> f32 {
    let h = hash2(seed, ix as i64, iz as i64) >> 40; // 24 бита
    h as f32 / (1u64 << 23) as f32 - 1.0
}

pub fn fade(t: f32) -> f32 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

/// Плавный шум -1..1: случайные значения в целых точках, сглаженно между ними.
pub fn value_noise(seed: u64, x: f32, z: f32) -> f32 {
    let ix = x.floor();
    let iz = z.floor();
    let fx = fade(x - ix);
    let fz = fade(z - iz);
    let (ix, iz) = (ix as i32, iz as i32);
    let a = hash_unit(seed, ix, iz);
    let b = hash_unit(seed, ix + 1, iz);
    let c = hash_unit(seed, ix, iz + 1);
    let d = hash_unit(seed, ix + 1, iz + 1);
    let ab = a + (b - a) * fx;
    let cd = c + (d - c) * fx;
    ab + (cd - ab) * fz
}

/// То же для генератора, в f64 (он работает только на сервере).
pub fn value_noise_f64(seed: u64, x: f64, z: f64) -> f64 {
    let fade = |t: f64| t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
    let unit = |ix: i64, iz: i64| (hash2(seed, ix, iz) >> 11) as f64 / (1u64 << 52) as f64 - 1.0;
    let ix = x.floor();
    let iz = z.floor();
    let fx = fade(x - ix);
    let fz = fade(z - iz);
    let (ix, iz) = (ix as i64, iz as i64);
    let ab = unit(ix, iz) + (unit(ix + 1, iz) - unit(ix, iz)) * fx;
    let cd = unit(ix, iz + 1) + (unit(ix + 1, iz + 1) - unit(ix, iz + 1)) * fx;
    ab + (cd - ab) * fz
}
