//! Зомби с сервера: приём своего сжатого канала (см. `shared::zombie_net`)
//! и плавный показ между пакетами.
//!
//! Каждый зомби у клиента это сущность с [`Zombie`] и [`ZombieSamples`]:
//! последние присланные места с временем прихода. Показываем зомби немного в
//! прошлом ([`INTERPOLATION_DELAY`]) и ведём его между двумя присланными
//! местами, как lightyear ведёт чужих игроков. Модель и анимации добавляет
//! `zombie.rs`.
//!
//! Убитый зомби становится трупом ([`Corpse`]): он больше не идёт по сети,
//! лежит на месте и через [`CORPSE_SECS`] исчезает.

use std::collections::VecDeque;

use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use lightyear::prelude::{Client, MessageReceiver};
use shared::crowd::Obstacle;
use shared::zombie::{Zombie, ZombieId};
use shared::zombie_net::{FORGET_SECS, MAX_EXTRAPOLATION, ZOMBIE_SEND_INTERVAL, ZombieState, ZombieUpdate, read_entries};

use crate::net::GameState;

/// Насколько в прошлом показываем зомби: две рассылки, чтобы между двумя
/// присланными местами всегда было что показать.
const INTERPOLATION_DELAY: f64 = 2.0 * ZOMBIE_SEND_INTERVAL.as_secs_f64();
/// Сколько мест помнить.
const MAX_SAMPLES: usize = 6;
/// Сколько лежит труп, с.
pub const CORPSE_SECS: f32 = 60.0;

/// Убитый зомби: лежит, пока не выйдет время.
#[derive(Component, Debug)]
pub struct Corpse {
    /// Сколько секунд уже лежит.
    pub age: f32,
}

pub struct ZombieNetPlugin;

impl Plugin for ZombieNetPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<KnownZombies>()
            .add_systems(
                Update,
                (receive_zombies, forget_silent, interpolate, rot_corpses)
                    .chain()
                    .run_if(in_state(GameState::InGame)),
            )
            .add_systems(OnEnter(GameState::Menu), forget_all);
    }
}

/// Что клиент знает о зомби по номеру.
struct Known {
    /// Сущность, если зомби сейчас виден.
    entity: Option<Entity>,
    /// Номер последней применённой рассылки.
    seq: u32,
    /// Когда зомби последний раз приходил, с игрового времени.
    heard: f64,
}

#[derive(Resource, Default)]
struct KnownZombies(HashMap<u32, Known>);

/// Присланные места: время прихода, место, угол поворота, скорость.
#[derive(Component, Default)]
pub struct ZombieSamples(VecDeque<Sample>);

#[derive(Clone, Copy, Debug)]
struct Sample {
    t: f64,
    position: Vec3,
    yaw: f32,
    /// Куда и как быстро шёл, м/с: по горизонтали из взгляда и скорости,
    /// по вертикали из двух последних мест.
    velocity: Vec3,
}

/// Быстрее этого (м/с) по вертикали зомби между пакетами не ведём.
const MAX_CLIMB: f32 = 3.0;

impl ZombieSamples {
    /// Пришло место. `speed`: скорость по горизонтали, м/с, в сторону взгляда.
    fn push(&mut self, now: f64, position: Vec3, yaw: f32, speed: f32) {
        let mut velocity = (shared::zombie::facing_of(yaw) * speed).extend(0.0).xzy();
        if let Some(&last) = self.0.back() {
            if last.position == position && last.yaw == yaw {
                return;
            }
            let dt = (now - last.t) as f32;
            if dt > 0.02 {
                velocity.y = ((position.y - last.position.y) / dt).clamp(-MAX_CLIMB, MAX_CLIMB);
            }
            // Долго не было пакета (стоял или далёкий, их шлют реже): ставим
            // «был тут» чуть раньше там, где клиент его сейчас показывает
            // (стоял или шёл сам), иначе путь растянулся бы на всю паузу
            // или зомби прыгнул бы назад.
            if now - last.t > INTERPOLATION_DELAY {
                let before = now - ZOMBIE_SEND_INTERVAL.as_secs_f64();
                if let Some((p, y)) = self.at(before) {
                    self.0.push_back(Sample {
                        t: before,
                        position: p,
                        yaw: y,
                        velocity: last.velocity,
                    });
                }
            }
        }
        self.0.push_back(Sample {
            t: now,
            position,
            yaw,
            velocity,
        });
        while self.0.len() > MAX_SAMPLES {
            self.0.pop_front();
        }
    }

    /// Место и угол на момент `t`. После последнего присланного места зомби
    /// идёт дальше сам с той же скоростью (не дольше [`MAX_EXTRAPOLATION`]).
    fn at(&self, t: f64) -> Option<(Vec3, f32)> {
        let first = self.0.front()?;
        if t <= first.t {
            return Some((first.position, first.yaw));
        }
        for (a, b) in self.0.iter().zip(self.0.iter().skip(1)) {
            if t <= b.t {
                let k = ((t - a.t) / (b.t - a.t).max(1e-6)) as f32;
                let turn = (b.yaw - a.yaw + core::f32::consts::PI).rem_euclid(core::f32::consts::TAU)
                    - core::f32::consts::PI;
                return Some((a.position.lerp(b.position, k), a.yaw + turn * k));
            }
        }
        let last = self.0.back()?;
        let ahead = ((t - last.t) as f32).min(MAX_EXTRAPOLATION);
        Some((last.position + last.velocity * ahead, last.yaw))
    }
}

fn apply(zombie: &mut Zombie, state: &ZombieState) {
    zombie.position = state.position();
    zombie.yaw = state.yaw();
    zombie.variant = state.variant;
    zombie.gait = state.gait();
    zombie.airborne = state.airborne();
    zombie.speed = state.speed();
    zombie.attacking = state.attacking();
}

fn receive_zombies(
    time: Res<Time<Real>>,
    game: Res<Time>,
    mut receivers: Query<&mut MessageReceiver<ZombieUpdate>, With<Client>>,
    mut known: ResMut<KnownZombies>,
    mut zombies: Query<(&mut Zombie, &mut ZombieSamples)>,
    mut commands: Commands,
) {
    let now = time.elapsed_secs_f64();
    let heard = game.elapsed_secs_f64();
    for mut receiver in &mut receivers {
        for update in receiver.receive() {
            for (id, state) in read_entries(update.origin, &update.entries) {
                let entry = known.0.entry(id).or_insert(Known {
                    entity: None,
                    seq: update.seq,
                    heard,
                });
                // Пришло старое (пакеты могут меняться местами): пропускаем.
                if update.seq.wrapping_sub(entry.seq) > u32::MAX / 2 {
                    continue;
                }
                entry.seq = update.seq;
                entry.heard = heard;
                match entry.entity.and_then(|e| zombies.get_mut(e).ok()) {
                    Some((mut zombie, mut samples)) => {
                        if zombie.position != state.position()
                            || zombie.gait != state.gait()
                            || zombie.airborne != state.airborne()
                            || zombie.speed != state.speed()
                            || zombie.variant != state.variant
                        {
                            apply(&mut zombie, &state);
                        }
                        samples.push(now, state.position(), state.yaw(), state.speed());
                    }
                    None => {
                        let mut zombie = Zombie::standing(state.position(), state.yaw(), state.variant);
                        apply(&mut zombie, &state);
                        let mut samples = ZombieSamples::default();
                        samples.push(now, state.position(), state.yaw(), state.speed());
                        entry.entity = Some(
                            commands
                                .spawn((Name::new("Zombie"), zombie, ZombieId(id), samples, Obstacle))
                                .id(),
                        );
                    }
                }
            }
            for id in &update.killed {
                let Some(entry) = known.0.get_mut(id) else {
                    continue;
                };
                // Сущность отвязываем от номера: «ушёл» её больше не уберёт.
                if let Some(entity) = entry.entity.take() {
                    commands
                        .entity(entity)
                        .remove::<(ZombieSamples, Obstacle, ZombieId)>()
                        .insert(Corpse { age: 0.0 });
                }
            }
            for id in &update.left {
                let Some(entry) = known.0.get_mut(id) else {
                    continue;
                };
                if update.seq.wrapping_sub(entry.seq) > u32::MAX / 2 {
                    continue;
                }
                entry.seq = update.seq;
                if let Some(entity) = entry.entity.take() {
                    commands.entity(entity).despawn();
                }
            }
        }
    }
}

/// Зомби, который давно не приходил (потерялось сообщение, что он ушёл),
/// убираем.
///
/// Время игровое, не настоящее: сервер повторяет зомби по своему игровому
/// времени, а при кадре дольше 0,25 с игровое время отстаёт от настоящего.
/// По настоящему времени клиент на 3 кадрах в секунду забывал и заново
/// создавал сотни зомби каждый кадр, и кадр от этого становился ещё дольше.
fn forget_silent(time: Res<Time>, mut known: ResMut<KnownZombies>, mut commands: Commands) {
    let now = time.elapsed_secs_f64();
    known.0.retain(|_, entry| {
        let silent = now - entry.heard > FORGET_SECS as f64;
        if silent && let Some(entity) = entry.entity.take() {
            commands.entity(entity).despawn();
        }
        !silent
    });
}

fn interpolate(time: Res<Time<Real>>, mut zombies: Query<(&ZombieSamples, &mut Transform)>) {
    let t = time.elapsed_secs_f64() - INTERPOLATION_DELAY;
    for (samples, mut transform) in &mut zombies {
        let Some((position, yaw)) = samples.at(t) else {
            continue;
        };
        let rotation = Quat::from_rotation_y(yaw);
        if transform.translation != position || transform.rotation != rotation {
            transform.translation = position;
            transform.rotation = rotation;
        }
    }
}

fn forget_all(
    mut known: ResMut<KnownZombies>,
    corpses: Query<Entity, With<Corpse>>,
    mut commands: Commands,
) {
    for (_, entry) in known.0.drain() {
        if let Some(entity) = entry.entity {
            commands.entity(entity).despawn();
        }
    }
    for entity in &corpses {
        commands.entity(entity).despawn();
    }
}

/// Трупы через [`CORPSE_SECS`] убираем.
fn rot_corpses(time: Res<Time>, mut corpses: Query<(Entity, &mut Corpse)>, mut commands: Commands) {
    for (entity, mut corpse) in &mut corpses {
        corpse.age += time.delta_secs();
        if corpse.age > CORPSE_SECS {
            commands.entity(entity).despawn();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_interpolate() {
        let mut s = ZombieSamples::default();
        s.push(1.0, Vec3::ZERO, 0.0, 0.0);
        s.push(1.05, Vec3::X, 0.2, 0.0);
        let (p, y) = s.at(1.025).unwrap();
        assert!((p.x - 0.5).abs() < 1e-4 && (y - 0.1).abs() < 1e-4);
        assert_eq!(s.at(0.5).unwrap().0, Vec3::ZERO);
        assert_eq!(s.at(2.0).unwrap().0, Vec3::X);
        // Угол через ±π идёт коротким путём.
        let mut s = ZombieSamples::default();
        s.push(0.0, Vec3::ZERO, 3.0, 0.0);
        s.push(0.05, Vec3::ZERO, -3.0, 0.0);
        let (_, y) = s.at(0.025).unwrap();
        assert!((y.abs() - core::f32::consts::PI).abs() < 0.05, "{y}");
    }

    #[test]
    fn standing_then_moving_starts_smoothly() {
        let mut s = ZombieSamples::default();
        s.push(0.0, Vec3::ZERO, 0.0, 0.0);
        s.push(10.0, Vec3::X * 0.18, 0.0, 1.5);
        // Сразу после начала движения зомби ещё почти на месте.
        let (p, _) = s.at(9.96).unwrap();
        assert!(p.x < 0.1, "{p}");
    }

    #[test]
    fn far_zombie_walks_between_packets() {
        // Идёт на +X со скоростью 1,5 м/с, пакеты раз в секунду.
        let east = core::f32::consts::FRAC_PI_2;
        let mut s = ZombieSamples::default();
        s.push(0.0, Vec3::ZERO, east, 1.5);
        let (p, _) = s.at(0.5).unwrap();
        assert!((p.x - 0.75).abs() < 1e-3 && p.z.abs() < 1e-3, "{p}");
        // Ведём не дольше MAX_EXTRAPOLATION.
        let (p, _) = s.at(10.0).unwrap();
        assert!((p.x - 1.5 * MAX_EXTRAPOLATION).abs() < 1e-3, "{p}");
        // Следующий пакет: там, где показываем сейчас, зомби не прыгает.
        let shown = s.at(0.9).unwrap().0;
        s.push(1.0, Vec3::new(1.5, 0.0, 0.2), east, 1.5);
        let after = s.at(0.9).unwrap().0;
        assert!(shown.distance(after) < 1e-3, "{shown} {after}");
        // И дальше приходит к присланному месту.
        let (p, _) = s.at(1.0).unwrap();
        assert!(p.distance(Vec3::new(1.5, 0.0, 0.2)) < 1e-3, "{p}");
    }
}
