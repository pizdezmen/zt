//! Рассылка зомби игрокам своим сжатым каналом (что и как шлётся, см.
//! [`shared::zombie_net`]).
//!
//! Раз в [`ZOMBIE_SEND_INTERVAL`] сервер раскладывает всех зомби по клеткам
//! сетки, и для каждого игрока берёт только клетки в пределах дальности
//! видимости. Что этому игроку уже отправлено, помнит [`ZombieSync`] на его
//! подключении.

use bevy::platform::collections::{HashMap, HashSet};
use bevy::prelude::*;
use lightyear::prelude::server::*;
use lightyear::prelude::*;
use shared::zombie::ZombieBody;

use crate::population::{self, Population};
use crate::zombie_damage::ZombieKilled;
use shared::tick::Tick;
use crate::zombie_brain::ZombieMind;
use shared::zombie_net::{
    ENTRIES_PER_MESSAGE, ENTRY_BYTES, FAR_EVERY, MID_EVERY, LEFT_PER_MESSAGE, REFRESH_SECS, REPEATS,
    ZOMBIE_SEND_INTERVAL, ZOMBIE_VIEW_DISTANCE, ZombieState, ZombieUpdate, ZombieUpdateChannel,
    quantize, sends_every, write_entry,
};
use shared::seat::Seated;
use shared::vehicle::{Vehicle, VehicleState, occupant_place};
use shared::{Facing, MotionState, Player, SimPosition};

/// Сторона клетки сетки, по которой ищем зомби рядом с игроком, м.
const CELL: f32 = 64.0;
/// Сколько рассылок между обязательными повторами одного зомби.
const REFRESH_SENDS: u32 = (REFRESH_SECS / (ZOMBIE_SEND_INTERVAL.as_millis() as f32 / 1000.0)) as u32;
/// Пришла ли очередь зомби `id` (раз в `every` рассылок) в одной из
/// рассылок после `prev` по `seq` включительно.
fn due_between(id: u32, prev: u32, seq: u32, every: u32) -> bool {
    let rounds = seq.wrapping_sub(prev);
    rounds >= every || (1..=rounds).any(|k| id.wrapping_add(prev.wrapping_add(k)) % every == 0)
}

// Обязательный повтор попадает в рассылку, когда дальнего зомби можно слать.
const _: () = assert!(REFRESH_SENDS % FAR_EVERY == 0 && REFRESH_SENDS % MID_EVERY == 0);

/// Что уже отправлено одному игроку.
#[derive(Component, Default)]
pub struct ZombieSync {
    /// Зомби, которых игрок сейчас знает: последнее отправленное состояние
    /// и сколько раз его ещё повторить.
    sent: HashMap<u32, (ZombieState, u8)>,
    /// Ушедшие зомби: номер и сколько раз ещё сообщить.
    leaving: Vec<(u32, u8)>,
    /// Убитые зомби, которых игрок видел: номер и сколько раз ещё сообщить.
    dying: Vec<(u32, u8)>,
}

/// Зомби, убитые с прошлой рассылки (номера): копятся из [`ZombieKilled`]
/// каждый тик, рассылка сообщает о них игрокам и очищает список.
#[derive(Resource, Default)]
struct PendingKills(Vec<u32>);

pub fn plugin(app: &mut App) {
    app.init_resource::<ZombieSendClock>()
        .init_resource::<PendingKills>()
        .add_observer(start_sync)
        .add_systems(
            FixedUpdate,
            (
                remember_kills.in_set(Tick::Effects),
                send_zombies.in_set(Tick::Send),
            ),
        );
}

/// Подключился игрок: с этого момента ему шлются зомби.
fn start_sync(trigger: On<Add<lightyear::connection::client::Connected>>, clients: Query<(), With<ClientOf>>, mut commands: Commands) {
    if clients.contains(trigger.entity) {
        commands.entity(trigger.entity).insert(ZombieSync::default());
    }
}

fn remember_kills(mut killed: MessageReader<ZombieKilled>, mut pending: ResMut<PendingKills>) {
    pending.0.extend(killed.read().map(|k| k.id.0));
}

/// Номер рассылки и время до следующей.
#[derive(Resource)]
pub struct ZombieSendClock {
    timer: Timer,
    seq: u32,
}

impl Default for ZombieSendClock {
    fn default() -> Self {
        Self {
            timer: Timer::new(ZOMBIE_SEND_INTERVAL, TimerMode::Repeating),
            seq: 0,
        }
    }
}

fn cell_of(p: Vec3) -> IVec2 {
    IVec2::new((p.x / CELL).floor() as i32, (p.z / CELL).floor() as i32)
}

fn send_zombies(
    time: Res<Time>,
    mut clock: ResMut<ZombieSendClock>,
    bodies: Query<(&ZombieBody, &SimPosition, &Facing, &MotionState, Option<&ZombieMind>)>,
    players: Query<(&SimPosition, Option<&Seated>), With<Player>>,
    vehicles: Query<(&Vehicle, &VehicleState)>,
    mut clients: Query<
        (&mut ZombieSync, &mut MessageSender<ZombieUpdate>, Option<&crate::PlayerEntity>),
        With<ClientOf>,
    >,
    mut kills: ResMut<PendingKills>,
    population: Option<Res<Population>>,
) {
    // Рассылка по таймеру внутри тиков: если тиков меньше 20 в секунду
    // (сервер не успевает), рассылки пропускаются; номер рассылки сдвигаем на
    // все прошедшие, иначе очередь повторов (каждый
    // зомби раз в REFRESH_SECS) замедляется, клиент забывает стоящих зомби
    // и создаёт их модели заново, отчего кадр ещё медленнее.
    let rounds = clock.timer.tick(time.delta()).times_finished_this_tick();
    if rounds == 0 {
        return;
    }
    let killed: HashSet<u32> = kills.0.drain(..).collect();
    let prev = clock.seq;
    clock.seq = clock.seq.wrapping_add(rounds);
    let seq = clock.seq;

    // Все зомби: номер, состояние, место; и сетка клеток.
    let zombies: Vec<(u32, ZombieState, Vec3)> = bodies
        .iter()
        .map(|(body, position, facing, state, mind)| {
            (
                body.id.0,
                ZombieState::from_body(position.0, facing.0, state, body.variant)
                    .with_attack(mind.is_some_and(ZombieMind::attacking)),
                position.0,
            )
        })
        .collect();
    let mut grid: HashMap<IVec2, Vec<usize>> = HashMap::default();
    for (i, (_, _, p)) in zombies.iter().enumerate() {
        grid.entry(cell_of(*p)).or_default().push(i);
    }
    let reach = (ZOMBIE_VIEW_DISTANCE / CELL).ceil() as i32;

    for (mut sync, mut sender, me) in &mut clients {
        let Some(center) = me
            .and_then(|me| players.get(me.0).ok())
            .map(|(p, seated)| occupant_place(p, seated, &vehicles))
        else {
            continue;
        };
        let origin = quantize(center);
        let home = cell_of(center);
        let sync = &mut *sync;

        let mut visible = HashSet::new();
        let mut out: Vec<(u32, ZombieState)> = Vec::new();
        let mut see = |id: u32, state: ZombieState, distance: f32| {
            visible.insert(id);
            // Дальних шлём реже (см. `sends_every`): между пакетами клиент
            // ведёт их сам. Смену темпа, удара или прыжка шлём сразу.
            let due = due_between(id, prev, seq, sends_every(distance));
            let send = match sync.sent.get_mut(&id) {
                None => {
                    sync.sent.insert(id, (state, REPEATS));
                    true
                }
                Some((last, repeats)) if *last != state && (due || last.flags != state.flags) => {
                    *last = state;
                    *repeats = REPEATS;
                    true
                }
                Some((last, _)) if *last != state => false,
                Some((_, repeats)) if due && *repeats > 0 => {
                    *repeats -= 1;
                    true
                }
                // Не менялся: по очереди, раз в REFRESH_SECS.
                Some(_) => due_between(id, prev, seq, REFRESH_SENDS),
            };
            if send {
                out.push((id, state));
            }
        };
        for dz in -reach..=reach {
            for dx in -reach..=reach {
                let Some(cell) = grid.get(&(home + IVec2::new(dx, dz))) else {
                    continue;
                };
                for &i in cell {
                    let (id, state, p) = zombies[i];
                    let distance = p.xz().distance(center.xz());
                    if distance > ZOMBIE_VIEW_DISTANCE {
                        continue;
                    }
                    see(id, state, distance);
                }
            }
        }
        // Зомби мира, которые сейчас записями: стоят на месте.
        if let Some(population) = population.as_deref() {
            let home = population::cell_of(center);
            let reach = (ZOMBIE_VIEW_DISTANCE / population::CELL).ceil() as i32;
            for dz in -reach..=reach {
                for dx in -reach..=reach {
                    for r in population.in_cell(home + IVec2::new(dx, dz)) {
                        let distance = r.feet.xz().distance(center.xz());
                        if distance <= ZOMBIE_VIEW_DISTANCE {
                            see(r.id.0, r.state, distance);
                        }
                    }
                }
            }
        }
        // Убитые, которых игрок знал: сообщить несколько раз.
        for &id in &killed {
            if sync.sent.remove(&id).is_some() {
                sync.dying.push((id, REPEATS + 1));
            }
        }
        let dead: Vec<u32> = sync.dying.iter().map(|(id, _)| *id).collect();
        for (_, times) in &mut sync.dying {
            *times -= 1;
        }
        sync.dying.retain(|(_, times)| *times > 0);

        // Кого больше не видно: сообщить несколько раз.
        let gone: Vec<u32> = sync
            .sent
            .keys()
            .copied()
            .filter(|id| !visible.contains(id))
            .collect();
        for id in gone {
            sync.sent.remove(&id);
            sync.leaving.push((id, REPEATS + 1));
        }
        sync.leaving.retain(|(id, _)| !visible.contains(id));
        let left: Vec<u32> = sync.leaving.iter().map(|(id, _)| *id).collect();
        for (_, times) in &mut sync.leaving {
            *times -= 1;
        }
        sync.leaving.retain(|(_, times)| *times > 0);

        for chunk in out.chunks(ENTRIES_PER_MESSAGE) {
            let mut entries = Vec::with_capacity(chunk.len() * ENTRY_BYTES);
            for (id, state) in chunk {
                write_entry(&mut entries, origin, *id, state);
            }
            sender.send::<ZombieUpdateChannel>(ZombieUpdate {
                seq,
                origin,
                entries,
                left: Vec::new(),
                killed: Vec::new(),
            });
        }
        for chunk in left.chunks(LEFT_PER_MESSAGE) {
            sender.send::<ZombieUpdateChannel>(ZombieUpdate {
                seq,
                origin,
                entries: Vec::new(),
                left: chunk.to_vec(),
                killed: Vec::new(),
            });
        }
        for chunk in dead.chunks(LEFT_PER_MESSAGE) {
            sender.send::<ZombieUpdateChannel>(ZombieUpdate {
                seq,
                origin,
                entries: Vec::new(),
                left: Vec::new(),
                killed: chunk.to_vec(),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Медленный кадр, пропустивший несколько рассылок, не пропускает очередь
    /// повтора: за любые REFRESH_SENDS рассылок каждый зомби приходит.
    #[test]
    fn refresh_survives_slow_frames() {
        for step in [1u32, 3, 7, 18, 40, 55] {
            for id in 0..200u32 {
                let (mut prev, mut seq, mut last) = (0u32, 0u32, 0u32);
                while seq < 400 {
                    seq += step;
                    if due_between(id, prev, seq, REFRESH_SENDS) {
                        assert!(seq - last <= REFRESH_SENDS + step, "id {id} шаг {step}");
                        last = seq;
                    }
                    prev = seq;
                }
            }
        }
    }
}
