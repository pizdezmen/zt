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
use shared::zombie_net::{FORGET_SECS, ZOMBIE_SEND_INTERVAL, ZombieState, ZombieUpdate, read_entries};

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
    /// Когда зомби последний раз приходил, с.
    heard: f64,
}

#[derive(Resource, Default)]
struct KnownZombies(HashMap<u32, Known>);

/// Присланные места: время прихода, место, угол поворота.
#[derive(Component, Default)]
pub struct ZombieSamples(VecDeque<(f64, Vec3, f32)>);

impl ZombieSamples {
    fn push(&mut self, now: f64, position: Vec3, yaw: f32) {
        if let Some(&(t, p, y)) = self.0.back() {
            if p == position && y == yaw {
                return;
            }
            // Долго стоял и тронулся: ставим «стоял тут» чуть раньше, иначе
            // первый шаг растянулся бы на всё время стояния.
            if now - t > INTERPOLATION_DELAY {
                self.0.push_back((now - ZOMBIE_SEND_INTERVAL.as_secs_f64(), p, y));
            }
        }
        self.0.push_back((now, position, yaw));
        while self.0.len() > MAX_SAMPLES {
            self.0.pop_front();
        }
    }

    /// Место и угол на момент `t`.
    fn at(&self, t: f64) -> Option<(Vec3, f32)> {
        let first = self.0.front()?;
        if t <= first.0 {
            return Some((first.1, first.2));
        }
        for (a, b) in self.0.iter().zip(self.0.iter().skip(1)) {
            if t <= b.0 {
                let k = ((t - a.0) / (b.0 - a.0).max(1e-6)) as f32;
                let turn = (b.2 - a.2 + core::f32::consts::PI).rem_euclid(core::f32::consts::TAU)
                    - core::f32::consts::PI;
                return Some((a.1.lerp(b.1, k), a.2 + turn * k));
            }
        }
        let last = self.0.back()?;
        Some((last.1, last.2))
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
    mut receivers: Query<&mut MessageReceiver<ZombieUpdate>, With<Client>>,
    mut known: ResMut<KnownZombies>,
    mut zombies: Query<(&mut Zombie, &mut ZombieSamples)>,
    mut commands: Commands,
) {
    let now = time.elapsed_secs_f64();
    for mut receiver in &mut receivers {
        for update in receiver.receive() {
            for (id, state) in read_entries(update.origin, &update.entries) {
                let entry = known.0.entry(id).or_insert(Known {
                    entity: None,
                    seq: update.seq,
                    heard: now,
                });
                // Пришло старое (пакеты могут меняться местами): пропускаем.
                if update.seq.wrapping_sub(entry.seq) > u32::MAX / 2 {
                    continue;
                }
                entry.seq = update.seq;
                entry.heard = now;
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
                        samples.push(now, state.position(), state.yaw());
                    }
                    None => {
                        let mut zombie = Zombie::standing(state.position(), state.yaw(), state.variant);
                        apply(&mut zombie, &state);
                        let mut samples = ZombieSamples::default();
                        samples.push(now, state.position(), state.yaw());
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
fn forget_silent(time: Res<Time<Real>>, mut known: ResMut<KnownZombies>, mut commands: Commands) {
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
        s.push(1.0, Vec3::ZERO, 0.0);
        s.push(1.05, Vec3::X, 0.2);
        let (p, y) = s.at(1.025).unwrap();
        assert!((p.x - 0.5).abs() < 1e-4 && (y - 0.1).abs() < 1e-4);
        assert_eq!(s.at(0.5).unwrap().0, Vec3::ZERO);
        assert_eq!(s.at(2.0).unwrap().0, Vec3::X);
        // Угол через ±π идёт коротким путём.
        let mut s = ZombieSamples::default();
        s.push(0.0, Vec3::ZERO, 3.0);
        s.push(0.05, Vec3::ZERO, -3.0);
        let (_, y) = s.at(0.025).unwrap();
        assert!((y.abs() - core::f32::consts::PI).abs() < 0.05, "{y}");
    }

    #[test]
    fn standing_then_moving_starts_smoothly() {
        let mut s = ZombieSamples::default();
        s.push(0.0, Vec3::ZERO, 0.0);
        s.push(10.0, Vec3::X * 0.18, 0.0);
        // Сразу после начала движения зомби ещё почти на месте.
        let (p, _) = s.at(9.96).unwrap();
        assert!(p.x < 0.1, "{p}");
    }
}
