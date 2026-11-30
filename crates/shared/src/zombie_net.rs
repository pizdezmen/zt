//! Свой сжатый канал для зомби.
//!
//! Игроков передаёт lightyear (у них предсказание и откаты), а зомби идут
//! отдельно: их тысячи, и lightyear по сущности на зомби на это не рассчитан.
//!
//! Раз в [`ZOMBIE_SEND_INTERVAL`] сервер для каждого игрока собирает зомби в
//! пределах [`ZOMBIE_VIEW_DISTANCE`] от него и шлёт сообщения [`ZombieUpdate`]
//! без гарантии доставки. Зомби в сообщении записан в [`ENTRY_BYTES`] байт:
//! номер, место (с точностью 1/32 м относительно игрока), взгляд, что делает,
//! скорость и модель.
//!
//! Шлётся не всё подряд, а только то, что нужно:
//! - зомби, у которого что-то поменялось, и ещё [`REPEATS`] раза после
//!   последнего изменения (вдруг пакет потерялся). Дальние реже: ближе
//!   [`NEAR_DISTANCE`] каждую рассылку, до [`MID_DISTANCE`] 5 раз в секунду,
//!   дальше раз в секунду (см. [`sends_every`]); между пакетами клиент ведёт
//!   зомби сам по скорости и взгляду. Смена темпа, удара или прыжка идёт сразу;
//! - остальные видимые зомби по очереди, каждый раз в [`REFRESH_SECS`], чтобы
//!   клиент точно знал, что они всё ещё там;
//! - номера зомби, которые ушли из дальности видимости (или исчезли);
//! - номера убитых зомби (клиент оставляет на их месте труп).
//!
//! Стоящий спящий зомби поэтому почти ничего не стоит по сети.

use std::time::Duration;

use bevy::prelude::*;
use lightyear::prelude::*;
use serde::{Deserialize, Serialize};

use crate::movement::{Gait, MotionState};
use crate::zombie::yaw_of;

/// Как часто сервер шлёт зомби игрокам.
pub const ZOMBIE_SEND_INTERVAL: Duration = Duration::from_millis(50);
/// Дальше этого от игрока зомби ему не шлются, м. Это дальность, на которой
/// камера ещё рисует (дальняя плоскость камеры Bevy по умолчанию 1000 м).
pub const ZOMBIE_VIEW_DISTANCE: f32 = 1000.0;
/// Сколько раз повторить изменение после последнего изменения.
pub const REPEATS: u8 = 3;
/// Ближе этого (м) зомби шлётся каждую рассылку (20 раз в секунду).
pub const NEAR_DISTANCE: f32 = 100.0;
/// От [`NEAR_DISTANCE`] до этого (м) раз в [`MID_EVERY`] рассылок, дальше раз
/// в [`FAR_EVERY`].
pub const MID_DISTANCE: f32 = 300.0;
/// 5 раз в секунду.
pub const MID_EVERY: u32 = 4;
/// Раз в секунду.
pub const FAR_EVERY: u32 = 20;
/// Дольше этого клиент не ведёт зомби сам по скорости и взгляду (вдруг
/// пакет потерялся), с.
pub const MAX_EXTRAPOLATION: f32 = 1.5;

/// Раз в сколько рассылок шлётся меняющийся зомби на расстоянии `distance`
/// (м) от игрока. Между пакетами клиент ведёт его по скорости и взгляду.
pub fn sends_every(distance: f32) -> u32 {
    if distance < NEAR_DISTANCE {
        1
    } else if distance < MID_DISTANCE {
        MID_EVERY
    } else {
        FAR_EVERY
    }
}

/// Раз в сколько секунд каждый видимый зомби приходит, даже если не менялся.
pub const REFRESH_SECS: f32 = 2.0;
/// Если зомби столько не приходил, клиент его убирает, с.
pub const FORGET_SECS: f32 = 3.0 * REFRESH_SECS;

/// Единиц места на метр.
const POS_SCALE: f32 = 32.0;
/// Единиц скорости на м/с.
const SPEED_SCALE: f32 = 20.0;
/// Байт на одного зомби.
pub const ENTRY_BYTES: usize = 14;
/// Зомби в одном сообщении: чтобы сообщение влезало в один пакет UDP.
pub const ENTRIES_PER_MESSAGE: usize = 70;
/// Номеров ушедших зомби в одном сообщении.
pub const LEFT_PER_MESSAGE: usize = 200;

/// С какого времени в воздухе зомби считается падающим, с. Короткие подлёты
/// на кочках не считаем, как и у игрока.
const AIRBORNE_AFTER: f32 = 0.25;

/// Состояние зомби, как оно идёт по сети (уже округлённое).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ZombieState {
    /// Место в мире, в 1/32 м.
    pub pos: IVec3,
    /// Взгляд: 256 шагов на полный круг.
    pub yaw: u8,
    /// Биты 0–1: темп (0 стоит, 1 шагом, 2 бегом, 3 спринт). Бит 2: в воздухе.
    /// Бит 3: замахнулся и бьёт.
    pub flags: u8,
    /// Скорость по горизонтали, 1/20 м/с.
    pub speed: u8,
    /// Модель (номер в `zombies.glb`).
    pub variant: u8,
}

/// Место в мире в единицах сети.
pub fn quantize(p: Vec3) -> IVec3 {
    (p * POS_SCALE).round().as_ivec3()
}

impl ZombieState {
    /// Состояние тела зомби на сервере.
    pub fn from_body(position: Vec3, facing: Vec2, state: &MotionState, variant: u8) -> Self {
        let turn = yaw_of(facing).rem_euclid(core::f32::consts::TAU) / core::f32::consts::TAU;
        let gait = match state.moving.map(|(gait, _)| gait) {
            None => 0,
            Some(Gait::Walk) => 1,
            Some(Gait::Run) => 2,
            Some(Gait::Sprint) => 3,
        };
        let airborne = if state.air_time > AIRBORNE_AFTER { 4 } else { 0 };
        Self {
            pos: quantize(position),
            yaw: ((turn * 256.0).round() as u32 % 256) as u8,
            flags: gait | airborne,
            speed: (state.speed * SPEED_SCALE).round().clamp(0.0, 255.0) as u8,
            variant,
        }
    }

    pub fn position(&self) -> Vec3 {
        self.pos.as_vec3() / POS_SCALE
    }

    /// Угол поворота модели, рад.
    pub fn yaw(&self) -> f32 {
        self.yaw as f32 / 256.0 * core::f32::consts::TAU
    }

    pub fn gait(&self) -> Option<Gait> {
        match self.flags & 3 {
            1 => Some(Gait::Walk),
            2 => Some(Gait::Run),
            3 => Some(Gait::Sprint),
            _ => None,
        }
    }

    pub fn airborne(&self) -> bool {
        self.flags & 4 != 0
    }

    /// То же состояние, но зомби бьёт (или нет).
    pub fn with_attack(mut self, attacking: bool) -> Self {
        if attacking {
            self.flags |= 8;
        } else {
            self.flags &= !8;
        }
        self
    }

    /// Зомби сейчас бьёт (идёт удар, по нему клиент играет клип удара).
    pub fn attacking(&self) -> bool {
        self.flags & 8 != 0
    }

    pub fn speed(&self) -> f32 {
        self.speed as f32 / SPEED_SCALE
    }
}

/// Сообщение сервера: зомби рядом с игроком.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ZombieUpdate {
    /// Номер рассылки. У всех сообщений одной рассылки он одинаковый.
    /// Клиент не применяет то, что старше уже применённого.
    pub seq: u32,
    /// Точка отсчёта мест, в единицах сети (место игрока).
    pub origin: IVec3,
    /// Зомби подряд по [`ENTRY_BYTES`] байт (см. [`write_entry`]).
    pub entries: Vec<u8>,
    /// Номера зомби, которых больше не видно.
    pub left: Vec<u32>,
    /// Номера убитых зомби.
    pub killed: Vec<u32>,
}

/// Дописывает зомби в `buf`. `false`, если он слишком далеко от `origin`.
pub fn write_entry(buf: &mut Vec<u8>, origin: IVec3, id: u32, s: &ZombieState) -> bool {
    let d = s.pos - origin;
    let (Ok(dx), Ok(dy), Ok(dz)) = (i16::try_from(d.x), i16::try_from(d.y), i16::try_from(d.z))
    else {
        return false;
    };
    buf.extend_from_slice(&id.to_le_bytes());
    buf.extend_from_slice(&dx.to_le_bytes());
    buf.extend_from_slice(&dy.to_le_bytes());
    buf.extend_from_slice(&dz.to_le_bytes());
    buf.extend_from_slice(&[s.yaw, s.flags, s.speed, s.variant]);
    true
}

/// Зомби из сообщения: номер и состояние.
pub fn read_entries(origin: IVec3, bytes: &[u8]) -> impl Iterator<Item = (u32, ZombieState)> + '_ {
    bytes.chunks_exact(ENTRY_BYTES).map(move |e| {
        let id = u32::from_le_bytes([e[0], e[1], e[2], e[3]]);
        let dx = i16::from_le_bytes([e[4], e[5]]) as i32;
        let dy = i16::from_le_bytes([e[6], e[7]]) as i32;
        let dz = i16::from_le_bytes([e[8], e[9]]) as i32;
        (
            id,
            ZombieState {
                pos: origin + IVec3::new(dx, dy, dz),
                yaw: e[10],
                flags: e[11],
                speed: e[12],
                variant: e[13],
            },
        )
    })
}

pub struct ZombieUpdateChannel;

pub fn register(app: &mut App) {
    app.add_channel::<ZombieUpdateChannel>(ChannelSettings {
        mode: ChannelMode::UnorderedUnreliable,
        // Если трафик упёрся в потолок, сначала идут игроки и машины, а
        // зомби, что не влезли, не ждут: через 50 мс будет свежее.
        priority: 0.5,
        retry_unsent_messages: false,
        ..default()
    })
    .add_direction(NetworkDirection::ServerToClient);
    app.register_message::<ZombieUpdate>()
        .add_direction(NetworkDirection::ServerToClient);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::movement::MoveDir;

    #[test]
    fn entry_round_trip() {
        let state = MotionState {
            moving: Some((Gait::Run, MoveDir::Forward)),
            speed: 3.6,
            ..default()
        };
        let p = Vec3::new(812.31, 41.7, -655.02);
        let s = ZombieState::from_body(p, Vec2::new(0.6, -0.8), &state, 41);
        let origin = quantize(Vec3::new(500.0, 30.0, -300.0));
        let mut buf = Vec::new();
        assert!(write_entry(&mut buf, origin, 123_456, &s));
        assert_eq!(buf.len(), ENTRY_BYTES);
        let back: Vec<_> = read_entries(origin, &buf).collect();
        assert_eq!(back, vec![(123_456, s)]);
        let r = back[0].1;
        assert!(r.position().distance(p) < 0.02, "{}", r.position());
        assert_eq!(r.gait(), Some(Gait::Run));
        assert!(!r.airborne());
        assert!(!r.attacking());
        assert!(r.with_attack(true).attacking());
        assert_eq!(r.with_attack(true).gait(), Some(Gait::Run));
        assert!((r.speed() - 3.6).abs() < 0.05);
        assert_eq!(r.variant, 41);
        let yaw = yaw_of(Vec2::new(0.6, -0.8)).rem_euclid(core::f32::consts::TAU);
        assert!((r.yaw() - yaw).abs() < 0.03, "{} {}", r.yaw(), yaw);
    }

    #[test]
    fn far_entry_is_refused() {
        let s = ZombieState::from_body(Vec3::new(1100.0, 0.0, 0.0), Vec2::Y, &default(), 0);
        let mut buf = Vec::new();
        assert!(!write_entry(&mut buf, IVec3::ZERO, 1, &s));
        assert!(buf.is_empty());
        // В пределах дальности видимости влезает.
        let s = ZombieState::from_body(Vec3::new(ZOMBIE_VIEW_DISTANCE, -50.0, 0.0), Vec2::Y, &default(), 0);
        assert!(write_entry(&mut buf, IVec3::ZERO, 1, &s));
    }
}
