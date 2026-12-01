//! Мозг зомби (только на сервере): заметить игрока, дойти до него и бить.
//!
//! Каждый тик, до движения ([`shared::simulate_characters`]), мозг пишет
//! каждому зомби его «кнопки» ([`BotInput`]), как игрок жмёт свои:
//! - нет цели: ничего не жмёт, зомби стоит и засыпает ([`shared::Rest`]);
//! - заметил игрока ближе [`SIGHT`]: бежит к нему;
//! - дошёл до [`REACH`]: останавливается, смотрит на игрока и бьёт. Удар
//!   длится [`SWING_SECS`], попадает на [`HIT_AT`] от начала, если игрок ещё
//!   рядом (успел отскочить = промах), отнимает [`DAMAGE`] здоровья. Между
//!   ударами [`COOLDOWN_SECS`];
//! - игрок ушёл дальше [`LOSE`], умер или сел в машину: цель потеряна.
//!
//! Видит зомби во все стороны, но не сквозь стены (см. [`crate::zombie_nav`]).
//! Бежит к игроку по прямой, если она свободна, иначе в обход стен и мебели
//! по полю пути (через двери). Игрок скрылся за стеной: зомби идёт за ним,
//! а если не увидел его снова за [`MEMORY_SECS`], бросает. Бьёт только того,
//! кого видит (не сквозь стену; сквозь окно можно).
//!
//! Дёшево при тысячах зомби: игроков (до 100) раз в тик снимаем в список и
//! раскладываем по крупным клеткам сетки, каждый игрок сразу в свою клетку
//! и восемь соседних. Зомби без цели ищет игрока не каждый тик, а раз в
//! [`LOOK_EVERY`] тиков (по очереди по номеру), и это один поиск в сетке по
//! своей клетке. Зомби идут по ядрам (`par_iter_mut`): каждый пишет только
//! свой ввод и свой мозг, удары собираются в общий список и применяются после.

use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use shared::tick::Tick;
use bevy::utils::Parallel;
use shared::injuries::{Dice, Injuries};
use shared::needs::Needs;
use shared::player_health::{self, PlayerHealth};
use shared::seat::Seated;
use shared::terrain::{Plan, Terrain};
use shared::zombie::ZombieBody;
use crate::zombie_nav;
use shared::{MotionState, Player, PlayerInput, PreviousSim, SimPosition, Velocity, BotInput};

/// Дальше этого зомби игрока не замечает, м.
pub const SIGHT: f32 = 20.0;
/// Дальше этого зомби теряет игрока, за которым шёл, м.
pub const LOSE: f32 = 35.0;
/// С такого расстояния (между центрами тел) зомби начинает удар, м.
pub const REACH: f32 = 1.2;
/// Удар попадает, если к моменту удара игрок не дальше этого, м.
const HIT_REACH: f32 = 1.6;
/// Ближе этого зомби к игроку не подходит, только поворачивается, м.
const STOP: f32 = 0.8;
/// Разница высот, при которой ещё можно ударить, м.
const MAX_HEIGHT_GAP: f32 = 1.5;
/// Длительность удара (клип удара, 31 кадр при 30 кадрах/с), с.
pub const SWING_SECS: f32 = 1.0;
/// Когда в ударе рука доходит до игрока, с от начала.
pub const HIT_AT: f32 = 0.45;
/// Пауза между ударами, с.
pub const COOLDOWN_SECS: f32 = 0.5;
/// Сколько здоровья отнимает удар.
pub const DAMAGE: f32 = 10.0;
/// Сколько секунд зомби идёт за игроком, которого не видит.
pub const MEMORY_SECS: f32 = 8.0;
/// Раз в сколько тиков зомби без цели ищет игрока.
const LOOK_EVERY: u32 = 6;

pub struct ZombieBrainPlugin;

impl Plugin for ZombieBrainPlugin {
    fn build(&self, app: &mut App) {
        // У каждого тела зомби на сервере есть мозг.
        app.register_required_components::<ZombieBody, ZombieMind>()
            .init_resource::<zombie_nav::HouseFootprints>()
            .init_resource::<zombie_nav::NavFields>()
            .init_resource::<zombie_nav::Chased>()
            .add_systems(
                FixedUpdate,
                (zombie_nav::build_fields, think, respawn_dead)
                    .chain()
                    .in_set(Tick::Decide),
            );
    }
}

/// Мозг одного зомби.
#[derive(Component, Debug, Default, Clone, Copy, PartialEq)]
pub struct ZombieMind {
    /// За каким игроком идёт.
    pub target: Option<Entity>,
    /// Идёт удар: сколько секунд от начала.
    pub swing: Option<f32>,
    /// Удар этого замаха уже нанесён (или промах).
    struck: bool,
    /// Сколько ещё ждать до следующего удара, с.
    cooldown: f32,
    /// Сколько секунд уже не видит цель.
    unseen: f32,
}

impl ZombieMind {
    /// Уже идёт за игроком `target` (заметил раньше).
    pub fn chasing(target: Entity) -> Self {
        Self {
            target: Some(target),
            ..default()
        }
    }

    /// Зомби сейчас бьёт (по этому клиенты играют клип удара).
    pub fn attacking(&self) -> bool {
        self.swing.is_some()
    }
}

/// Игрок в снимке на этот тик.
#[derive(Clone, Copy)]
struct Target {
    entity: Entity,
    feet: Vec3,
}

/// Клетка сетки поиска: сторона = [`SIGHT`], так что все игроки, которых
/// зомби может заметить, лежат в его клетке или соседних.
fn cell_of(p: Vec3) -> IVec2 {
    IVec2::new((p.x / SIGHT).floor() as i32, (p.z / SIGHT).floor() as i32)
}

/// Что зомби жмёт на этом тике и не ударил ли он кого.
fn decide(
    mind: &mut ZombieMind,
    me: Vec3,
    target: Option<Target>,
    sees: bool,
    way: Option<Vec2>,
    dt: f32,
) -> (PlayerInput, Option<Entity>) {
    let Some(target) = target else {
        *mind = ZombieMind::default();
        return (PlayerInput::default(), None);
    };
    if mind.target != Some(target.entity) {
        *mind = ZombieMind {
            target: Some(target.entity),
            ..default()
        };
    }
    if sees {
        mind.unseen = 0.0;
    } else {
        mind.unseen += dt;
        if mind.unseen > MEMORY_SECS {
            *mind = ZombieMind::default();
            return (PlayerInput::default(), None);
        }
    }
    let to = target.feet.xz() - me.xz();
    let distance = to.length();
    let dir = to.normalize_or(Vec2::Y);
    let level = (target.feet.y - me.y).abs() <= MAX_HEIGHT_GAP;
    let stand = PlayerInput {
        aim: Some(dir),
        ..default()
    };
    mind.cooldown = (mind.cooldown - dt).max(0.0);

    if let Some(t) = mind.swing {
        let t = t + dt;
        let mut hit = None;
        if !mind.struck && t >= HIT_AT {
            mind.struck = true;
            if distance <= HIT_REACH && level && sees {
                hit = Some(target.entity);
            }
        }
        if t >= SWING_SECS {
            mind.swing = None;
            mind.cooldown = COOLDOWN_SECS;
        } else {
            mind.swing = Some(t);
        }
        return (stand, hit);
    }
    if distance <= REACH && level && sees {
        // Рядом: стоит и бьёт, как только пройдёт пауза.
        if mind.cooldown <= 0.0 {
            mind.swing = Some(0.0);
            mind.struck = false;
        }
        return (stand, None);
    }
    if distance <= STOP && sees {
        return (stand, None);
    }
    // В обход стен, если надо (нет пути: всё равно прямо).
    let go = way.unwrap_or(dir);
    (
        PlayerInput {
            move_dir: go,
            aim: Some(go),
            ..default()
        },
        None,
    )
}

#[allow(clippy::type_complexity)]
fn think(
    time: Res<Time>,
    mut tick: Local<u32>,
    mut hits: Local<Parallel<Vec<Entity>>>,
    mut dice: Local<Dice>,
    mut chasing: Local<Parallel<Vec<Entity>>>,
    fields: Res<zombie_nav::NavFields>,
    mut chased: ResMut<zombie_nav::Chased>,
    mut players: Query<(Entity, &SimPosition, &mut PlayerHealth, Has<Seated>, Option<&mut Injuries>), With<Player>>,
    mut zombies: Query<(&ZombieBody, &SimPosition, &mut BotInput, &mut ZombieMind), Without<Player>>,
) {
    let dt = time.delta_secs();
    *tick = tick.wrapping_add(1);
    let tick = *tick;

    // Снимок игроков, которых можно бить: живые и не в машине.
    let targets: Vec<Target> = players
        .iter()
        .filter(|(_, _, h, seated, _)| !h.is_dead() && !seated)
        .map(|(entity, p, _, _, _)| Target { entity, feet: p.0 })
        .collect();
    let by_entity: HashMap<Entity, usize> =
        targets.iter().enumerate().map(|(i, t)| (t.entity, i)).collect();
    let mut grid: HashMap<IVec2, Vec<usize>> = HashMap::default();
    for (i, t) in targets.iter().enumerate() {
        let home = cell_of(t.feet);
        for dz in -1..=1 {
            for dx in -1..=1 {
                grid.entry(home + IVec2::new(dx, dz)).or_default().push(i);
            }
        }
    }

    let field_of = |e: Entity| fields.0.get(&e);
    zombies.par_iter_mut().for_each_init(
        || (hits.borrow_local_mut(), chasing.borrow_local_mut()),
        |(hits, chasing), (body, position, mut input, mut mind)| {
            let me = position.0;
            // Цель есть: держим, пока она жива и не дальше LOSE.
            let mut target = mind
                .target
                .and_then(|e| by_entity.get(&e))
                .map(|&i| targets[i])
                .filter(|t| t.feet.xz().distance_squared(me.xz()) <= LOSE * LOSE);
            // Нет цели: ищем, по очереди раз в LOOK_EVERY тиков.
            if target.is_none() && body.id.0.wrapping_add(tick) % LOOK_EVERY == 0 {
                target = grid.get(&cell_of(me)).and_then(|near| {
                    near.iter()
                        .map(|&i| targets[i])
                        .map(|t| (t, t.feet.xz().distance_squared(me.xz())))
                        .filter(|(_, d)| *d <= SIGHT * SIGHT)
                        // Сквозь стены не замечает.
                        .filter(|(t, _)| field_of(t.entity).is_none_or(|f| f.sees(me.xz(), t.feet.xz())))
                        .min_by(|a, b| a.1.total_cmp(&b.1))
                        .map(|(t, _)| t)
                });
            }
            if target.is_none() && mind.target.is_none() && input.0 == PlayerInput::default() {
                // Самый частый случай (стоит один): ничего не трогаем.
                return;
            }
            let field = target.and_then(|t| field_of(t.entity));
            let sees = match (target, field) {
                (Some(t), Some(f)) => f.sees(me.xz(), t.feet.xz()),
                _ => true,
            };
            // По прямой, если она свободна (видно бывает и сквозь окно, а
            // пройти нельзя), иначе в обход по полю пути.
            let way = match (target, field) {
                (Some(t), Some(f)) if !(sees && f.walkable(me.xz(), t.feet.xz())) => f.way(me.xz()),
                _ => None,
            };
            let (wanted, hit) = decide(&mut mind, me, target, sees, way, dt);
            if let Some(t) = mind.target {
                chasing.push(t);
            }
            if input.0 != wanted {
                input.0 = wanted;
            }
            if let Some(entity) = hit {
                hits.push(entity);
            }
        },
    );

    chased.0.clear();
    chased.0.extend(chasing.drain());

    for entity in hits.drain() {
        let Ok((_, _, mut h, _, injuries)) = players.get_mut(entity) else { continue };
        // Удар может ранить: кровотечение или перелом (см. `injuries`).
        if let Some(mut injuries) = injuries
            && !h.is_dead()
        {
            let (bleed, fracture) = (dice.roll(), dice.roll());
            injuries.zombie_hit(bleed, fracture);
        }
        if player_health::damage(&mut h, DAMAGE) {
            info!("Игрок {entity:?} погиб");
        }
    }
}

/// Погибший игрок сразу появляется заново у места появления мира, с полным
/// здоровьем, сытый, напоенный и без травм. Сидящий в машине ждёт, пока выйдет (зомби в машине не бьют,
/// так что пока так не бывает).
#[allow(clippy::type_complexity)]
fn respawn_dead(
    terrain: Option<Res<Terrain>>,
    plan: Option<Res<Plan>>,
    mut players: Query<
        (
            &mut PlayerHealth,
            &mut SimPosition,
            &mut Velocity,
            &mut PreviousSim,
            &mut MotionState,
            Option<&mut Needs>,
            Option<&mut Injuries>,
        ),
        (With<Player>, Without<Seated>, Without<ZombieBody>),
    >,
) {
    for (mut health, mut position, mut velocity, mut previous, mut state, needs, injuries) in &mut players {
        if !health.is_dead() {
            continue;
        }
        let spawn = plan.as_ref().map_or((0.0, 0.0), |p| p.spawn);
        let y = terrain.as_ref().map_or(0.0, |t| t.height(spawn.0, spawn.1));
        position.0 = Vec3::new(spawn.0, y, spawn.1);
        velocity.0 = Vec3::ZERO;
        previous.position = position.0;
        *state = MotionState::default();
        *health = PlayerHealth {
            current: health.max,
            deaths: health.deaths.wrapping_add(1),
            ..*health
        };
        if let Some(mut needs) = needs {
            *needs = Needs::default();
        }
        if let Some(mut injuries) = injuries {
            *injuries = Injuries::default();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(x: f32, z: f32) -> Option<Target> {
        Some(Target {
            entity: Entity::from_raw_u32(7).unwrap(),
            feet: Vec3::new(x, 0.0, z),
        })
    }

    #[test]
    fn runs_to_far_player() {
        let mut mind = ZombieMind::default();
        let (input, hit) = decide(&mut mind, Vec3::ZERO, target(10.0, 0.0), true, None, 1.0 / 30.0);
        assert_eq!(input.move_dir, Vec2::X);
        assert_eq!(input.aim, Some(Vec2::X));
        assert!(hit.is_none());
        assert!(!mind.attacking());
    }

    #[test]
    fn swings_and_hits_once() {
        let dt = 1.0 / 30.0;
        let mut mind = ZombieMind::default();
        let mut hits = 0;
        // 2,5 с рядом с игроком: удар, пауза, второй удар (третий ещё не начат).
        for _ in 0..75 {
            let (input, hit) = decide(&mut mind, Vec3::ZERO, target(1.0, 0.0), true, None, dt);
            assert_eq!(input.move_dir, Vec2::ZERO, "стоит, пока бьёт");
            hits += hit.is_some() as u32;
        }
        assert_eq!(hits, 2);
    }

    #[test]
    fn player_who_stepped_away_is_missed() {
        let dt = 1.0 / 30.0;
        let mut mind = ZombieMind::default();
        decide(&mut mind, Vec3::ZERO, target(1.0, 0.0), true, None, dt);
        assert!(mind.attacking());
        // Игрок отскочил на 3 м, пока зомби замахивался.
        for _ in 0..30 {
            let (_, hit) = decide(&mut mind, Vec3::ZERO, target(3.0, 0.0), true, None, dt);
            assert!(hit.is_none());
        }
    }

    #[test]
    fn no_target_means_idle() {
        let mut mind = ZombieMind {
            target: Some(Entity::from_raw_u32(7).unwrap()),
            swing: Some(0.2),
            ..default()
        };
        let (input, hit) = decide(&mut mind, Vec3::ZERO, None, true, None, 0.1);
        assert_eq!(input, PlayerInput::default());
        assert!(hit.is_none());
        assert_eq!(mind, ZombieMind::default());
    }

    #[test]
    fn unseen_player_followed_around_then_forgotten() {
        let dt = 1.0 / 30.0;
        let mut mind = ZombieMind::default();
        // За стеной: идёт туда, куда ведёт поле пути, а не прямо к игроку.
        let (input, hit) = decide(&mut mind, Vec3::ZERO, target(1.0, 0.0), false, Some(Vec2::Y), dt);
        assert_eq!(input.move_dir, Vec2::Y);
        assert!(hit.is_none() && !mind.attacking(), "бьёт сквозь стену");
        // Долго не видит: бросает (встаёт).
        let mut gave_up = false;
        for _ in 0..((MEMORY_SECS / dt) as usize + 2) {
            let (input, _) = decide(&mut mind, Vec3::ZERO, target(1.0, 0.0), false, Some(Vec2::Y), dt);
            if input == PlayerInput::default() {
                gave_up = true;
                break;
            }
        }
        assert!(gave_up);
        assert_eq!(mind, ZombieMind::default());
    }
}
