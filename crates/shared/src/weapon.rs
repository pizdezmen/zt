//! Огнестрельное оружие: описание стволов, полёт пули и сообщения по сети.
//!
//! Пуля летит по-настоящему: у неё скорость, она падает от тяжести и теряет
//! скорость в воздухе ([`bullet_at`]). Полёт считается формулой по времени,
//! поэтому у клиента и сервера он одинаковый, и по сети идёт только сам
//! выстрел (откуда и куда), а не каждая пуля.
//!
//! Кто попал, решает так (вариант «клиент заявляет, сервер проверяет»):
//! 1. Клиент стреляет сразу: шлёт серверу [`Fire`] и сам ведёт пулю.
//! 2. Пуля у клиента задела зомби там, где он нарисован: клиент шлёт
//!    [`HitClaim`] (какой зомби, куда, в какую часть тела).
//! 3. Сервер проверяет (см. `server::weapon`): выстрел был и патрон на него
//!    был, точка лежит на пути этой пули, зомби был рядом с ней, между
//!    стволом и точкой нет земли и машин. Урон и смерть считает сервер.
//!
//! Патроны лежат в самом оружии ([`crate::inventory::ItemStack::loaded`]).
//! Перезарядка ([`Reload`]) забирает их из инвентаря сразу в оружие.

use bevy::prelude::*;
use lightyear::prelude::*;
use serde::{Deserialize, Serialize};

use lightyear::prelude::input::native::ActionState;

use crate::input::PlayerInput;
use crate::movement::{BODY_RADIUS, GRAVITY, STANDING_HEIGHT};
use crate::seat::Seated;

/// Как долго пуля может лететь, с. Дальше её не ведём.
pub const BULLET_MAX_TIME: f32 = 2.0;

/// Описание ствола (часть предмета в `assets/items.ron`, поле `gun`).
#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct GunDef {
    /// Какие патроны (`key` предмета).
    pub ammo: String,
    /// Сколько патронов влезает.
    pub capacity: u16,
    /// Выстрелов в секунду, не чаще.
    pub rate: f32,
    /// Держать кнопку = стрелять очередью.
    #[serde(default)]
    pub auto: bool,
    /// Урон по телу.
    pub damage: f32,
    /// Во сколько раз больше урон в голову.
    pub head_mult: f32,
    /// Сколько тел пробивает одна пуля.
    #[serde(default = "one")]
    pub pierce: u8,
    /// Разброс, градусов (половина угла конуса).
    pub spread: f32,
    /// Скорость пули у дула, м/с.
    pub speed: f32,
    /// Как быстро пуля теряет скорость в воздухе, доля в секунду.
    pub drag: f32,
    /// Перезарядка, с.
    pub reload: f32,
    /// Сколько дробин в одном выстреле (дробовик). У остальных одна пуля.
    #[serde(default = "one")]
    pub pellets: u8,
    /// Длинный ствол: держат двумя руками у плеча (автомат, ружьё).
    /// Короткий (пистолет) держат перед собой на вытянутых руках.
    #[serde(default)]
    pub long: bool,
    /// Модель (`assets/weapons/<model>.glb`).
    pub model: String,
}

fn one() -> u8 {
    1
}

/// Где пуля через `t` секунд после выстрела.
///
/// Скорость падает от сопротивления воздуха (`drag`, доля в секунду), тяжесть
/// тянет вниз. Формула точная, поэтому место не зависит от того, какими
/// шагами считать полёт: сервер и клиент получают одну и ту же точку.
pub fn bullet_at(origin: Vec3, velocity: Vec3, drag: f32, t: f32) -> Vec3 {
    let g = Vec3::NEG_Y * GRAVITY;
    if drag <= 1e-4 {
        return origin + velocity * t + g * (0.5 * t * t);
    }
    let e = (-drag * t).exp();
    let decay = (1.0 - e) / drag;
    origin + velocity * decay + g * ((t - decay) / drag)
}

/// Скорость пули через `t` секунд.
pub fn bullet_velocity(velocity: Vec3, drag: f32, t: f32) -> Vec3 {
    let g = Vec3::NEG_Y * GRAVITY;
    if drag <= 1e-4 {
        return velocity + g * t;
    }
    let e = (-drag * t).exp();
    velocity * e + g * ((1.0 - e) / drag)
}

/// Через сколько секунд пуля окажется дальше `distance` от места выстрела
/// (по прямой). `None`, если за [`BULLET_MAX_TIME`] не долетает.
pub fn time_to_distance(origin: Vec3, velocity: Vec3, drag: f32, distance: f32) -> Option<f32> {
    let far = |t: f32| bullet_at(origin, velocity, drag, t).distance(origin);
    if far(BULLET_MAX_TIME) < distance {
        return None;
    }
    let (mut lo, mut hi) = (0.0f32, BULLET_MAX_TIME);
    for _ in 0..40 {
        let mid = 0.5 * (lo + hi);
        if far(mid) < distance {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    Some(hi)
}

/// В какую часть тела попала пуля.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum HitZone {
    Head,
    Body,
    Legs,
}

/// Голова: верхние столько метров тела.
pub const HEAD_SIZE: f32 = 0.3;
/// Ноги: нижние столько метров тела.
pub const LEGS_SIZE: f32 = 0.8;

impl HitZone {
    /// Часть тела по высоте точки над ступнями.
    pub fn at_height(h: f32) -> Self {
        if h >= STANDING_HEIGHT - HEAD_SIZE {
            HitZone::Head
        } else if h < LEGS_SIZE {
            HitZone::Legs
        } else {
            HitZone::Body
        }
    }

    /// Во сколько раз урон больше обычного.
    pub fn multiplier(self, gun: &GunDef) -> f32 {
        match self {
            HitZone::Head => gun.head_mult,
            HitZone::Body => 1.0,
            HitZone::Legs => 0.7,
        }
    }
}

/// Урон от каждого следующего пробитого тела меньше на эту долю.
pub const PIERCE_FALLOFF: f32 = 0.6;

/// Где отрезок `a`–`b` первый раз входит в тело стоящего персонажа
/// (вертикальный цилиндр радиусом [`BODY_RADIUS`], высотой [`STANDING_HEIGHT`],
/// снизу `feet`). Возвращает долю пути от `a` (0..1).
pub fn segment_hits_body(a: Vec3, b: Vec3, feet: Vec3) -> Option<f32> {
    let d = b - a;
    // По горизонтали: когда отрезок внутри круга.
    let p = a.xz() - feet.xz();
    let v = d.xz();
    let (mut t0, mut t1) = (0.0f32, 1.0f32);
    let vv = v.length_squared();
    let c = p.length_squared() - BODY_RADIUS * BODY_RADIUS;
    if vv < 1e-12 {
        if c > 0.0 {
            return None;
        }
    } else {
        let half_b = p.dot(v);
        let disc = half_b * half_b - vv * c;
        if disc < 0.0 {
            return None;
        }
        let s = disc.sqrt();
        t0 = t0.max((-half_b - s) / vv);
        t1 = t1.min((-half_b + s) / vv);
    }
    // По высоте: когда отрезок между ступнями и макушкой.
    let (y0, y1) = (feet.y, feet.y + STANDING_HEIGHT);
    if d.y.abs() < 1e-9 {
        if a.y < y0 || a.y > y1 {
            return None;
        }
    } else {
        let (ta, tb) = ((y0 - a.y) / d.y, (y1 - a.y) / d.y);
        t0 = t0.max(ta.min(tb));
        t1 = t1.min(ta.max(tb));
    }
    (t0 <= t1).then_some(t0)
}

// ------------------------------------------------------------------ сеть

/// Выстрел, от клиента серверу. Направления уже с разбросом.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Fire {
    /// Номер первой пули выстрела у этого игрока. Номера растут на 1 на
    /// каждую пулю (у дробовика дробины `shot`, `shot + 1`, ...) и идут по кругу.
    pub shot: u16,
    /// Откуда вылетели пули (дуло).
    pub origin: Vec3,
    /// Куда летит каждая пуля, длина 1. Одна, у дробовика [`GunDef::pellets`].
    pub dirs: Vec<Vec3>,
}

impl Fire {
    /// Номер последней пули этого выстрела.
    pub fn last_shot(&self) -> u16 {
        self.shot
            .wrapping_add(self.dirs.len().max(1) as u16 - 1)
    }
}

/// Клиент: пуля выстрела `shot` попала в зомби `zombie` в точке `point`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct HitClaim {
    pub shot: u16,
    pub zombie: u32,
    pub point: Vec3,
    pub zone: HitZone,
}

/// Клиент просит перезарядить оружие в руках.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reload;

/// Сервер хозяину: до какого выстрела дошёл и идёт ли перезарядка
/// (сколько секунд осталось). Идёт следом за инвентарём, в том же канале.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct WeaponStatus {
    pub last_shot: u16,
    pub reload_left: f32,
}

/// Своё последнее [`WeaponStatus`] у клиента (и в одиночной игре тоже
/// приходит сообщением).
#[derive(Resource, Default, Debug)]
pub struct MyWeaponStatus(pub Option<WeaponStatus>);

/// Клиент: запоминает присланное сервером.
pub fn receive_status(
    mut receivers: Query<&mut MessageReceiver<WeaponStatus>, With<Client>>,
    mut mine: ResMut<MyWeaponStatus>,
) {
    for mut receiver in &mut receivers {
        for status in receiver.receive() {
            mine.0 = Some(status);
        }
    }
}

/// Сервер остальным игрокам рядом: кто-то выстрелил (рисуют вспышку и пулю).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ShotFired {
    pub origin: Vec3,
    pub dirs: Vec<Vec3>,
    pub item: crate::inventory::ItemId,
}

/// Поза персонажа с оружием, видна всем: целится ли и куда по высоте.
/// Сервер пишет её из ввода игрока ([`update_aim_pose`]), клиенты по ней
/// поднимают руки (см. клиентский `weapon::pose`).
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AimPose {
    pub raised: bool,
    /// Радианы, вверх больше нуля.
    pub pitch: f32,
}

impl Ease for AimPose {
    fn interpolating_curve_unbounded(start: Self, end: Self) -> impl Curve<Self> {
        FunctionCurve::new(Interval::UNIT, move |t| AimPose {
            raised: if t < 0.5 { start.raised } else { end.raised },
            pitch: start.pitch + (end.pitch - start.pitch) * t,
        })
    }
}

/// Насколько можно поднять или опустить оружие, радианы.
pub const MAX_PITCH: f32 = 1.2;

/// Поза из ввода: тот же расчёт у сервера и у предсказания своего игрока.
pub fn update_aim_pose(
    mut players: Query<
        (&ActionState<PlayerInput>, &mut AimPose, Has<Seated>),
        Without<Interpolated>,
    >,
) {
    for (input, mut pose, seated) in &mut players {
        let new = AimPose {
            raised: input.0.aiming && !seated,
            pitch: input.0.pitch.clamp(-MAX_PITCH, MAX_PITCH),
        };
        if *pose != new {
            *pose = new;
        }
    }
}

/// Стрельба от клиента: надёжно и по порядку (патроны считаются точно).
pub struct WeaponChannel;
/// Чужие выстрелы: без гарантии, потеря одного не страшна.
pub struct ShotChannel;

pub fn register(app: &mut App) {
    app.add_channel::<WeaponChannel>(ChannelSettings {
        mode: ChannelMode::OrderedReliable(ReliableSettings::default()),
        ..default()
    })
    .add_direction(NetworkDirection::ClientToServer);
    app.add_channel::<ShotChannel>(ChannelSettings {
        mode: ChannelMode::UnorderedUnreliable,
        ..default()
    })
    .add_direction(NetworkDirection::ServerToClient);
    app.register_message::<Fire>()
        .add_direction(NetworkDirection::ClientToServer);
    app.register_message::<HitClaim>()
        .add_direction(NetworkDirection::ClientToServer);
    app.register_message::<Reload>()
        .add_direction(NetworkDirection::ClientToServer);
    app.register_message::<WeaponStatus>()
        .add_direction(NetworkDirection::ServerToClient);
    app.register_message::<ShotFired>()
        .add_direction(NetworkDirection::ServerToClient);
    app.component::<AimPose>()
        .replicate()
        .predict()
        .add_linear_interpolation();
}

/// Номер `a` новее `b` (номера идут по кругу).
pub fn shot_newer(a: u16, b: u16) -> bool {
    a != b && a.wrapping_sub(b) < u16::MAX / 2
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bullet_falls_and_slows() {
        let v = Vec3::new(0.0, 0.0, -360.0);
        let p = bullet_at(Vec3::ZERO, v, 0.3, 0.5);
        assert!(p.y < -1.0 && p.y > -1.3, "{p}");
        assert!(p.z < -150.0 && p.z > -180.0, "{p}");
        let s = bullet_velocity(v, 0.3, 0.5);
        assert!(s.length() < 360.0 && s.length() > 300.0);
        // Без сопротивления формула та же, что школьная.
        let p = bullet_at(Vec3::ZERO, Vec3::X * 100.0, 0.0, 1.0);
        assert!((p - Vec3::new(100.0, -GRAVITY / 2.0, 0.0)).length() < 1e-4);
    }

    #[test]
    fn steps_do_not_change_path() {
        // Скорость в каждой точке совпадает с производной места.
        let (o, v, k) = (Vec3::new(1.0, 2.0, 3.0), Vec3::new(200.0, 30.0, -50.0), 0.4);
        for t in [0.1f32, 0.7, 1.5] {
            let h = 1e-3;
            let num = (bullet_at(o, v, k, t + h) - bullet_at(o, v, k, t - h)) / (2.0 * h);
            assert!((num - bullet_velocity(v, k, t)).length() < 0.05);
        }
    }

    #[test]
    fn time_to_distance_finds_point() {
        let v = Vec3::new(0.0, 0.0, -360.0);
        let t = time_to_distance(Vec3::ZERO, v, 0.3, 100.0).unwrap();
        let d = bullet_at(Vec3::ZERO, v, 0.3, t).length();
        assert!((d - 100.0).abs() < 0.01, "{d}");
        assert!(time_to_distance(Vec3::ZERO, v, 0.3, 5000.0).is_none());
    }

    #[test]
    fn body_hit() {
        let feet = Vec3::new(0.0, 10.0, -20.0);
        // Прямо в грудь.
        let t = segment_hits_body(Vec3::new(0.0, 11.4, 0.0), Vec3::new(0.0, 11.4, -40.0), feet)
            .unwrap();
        let hit = Vec3::new(0.0, 11.4, 0.0).lerp(Vec3::new(0.0, 11.4, -40.0), t);
        assert!((hit.z - (-20.0 + BODY_RADIUS)).abs() < 1e-3, "{hit}");
        // Мимо сбоку и над головой.
        assert!(
            segment_hits_body(Vec3::new(0.5, 11.0, 0.0), Vec3::new(0.5, 11.0, -40.0), feet)
                .is_none()
        );
        assert!(
            segment_hits_body(Vec3::new(0.0, 12.0, 0.0), Vec3::new(0.0, 12.0, -40.0), feet)
                .is_none()
        );
        // Отрезок не доходит.
        assert!(
            segment_hits_body(Vec3::new(0.0, 11.0, 0.0), Vec3::new(0.0, 11.0, -10.0), feet)
                .is_none()
        );
        // Сверху вниз в макушку.
        let t = segment_hits_body(
            Vec3::new(0.1, 13.0, -20.0),
            Vec3::new(0.1, 9.0, -20.0),
            feet,
        )
        .unwrap();
        assert!((t - (3.0 - STANDING_HEIGHT) / 4.0).abs() < 1e-3, "{t}");
    }

    #[test]
    fn zones() {
        assert_eq!(HitZone::at_height(1.7), HitZone::Head);
        assert_eq!(HitZone::at_height(1.2), HitZone::Body);
        assert_eq!(HitZone::at_height(0.3), HitZone::Legs);
    }

    #[test]
    fn shot_numbers_wrap() {
        assert!(shot_newer(5, 4));
        assert!(!shot_newer(4, 5));
        assert!(shot_newer(1, u16::MAX));
        assert!(!shot_newer(7, 7));
    }
}
