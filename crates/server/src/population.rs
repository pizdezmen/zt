//! Постоянные зомби мира: записи по карте, тела рядом с игроками.
//!
//! Где стоят зомби, когда мир только создан, считает
//! [`worldgen::population::populate`] по зерну и плану (в городах гуще, в
//! домах, вне поселений редкими ордами). Сервер держит их записями
//! ([`Record`]: место, поворот, модель, здоровье) в клетках по [`CELL`] м.
//!
//! - Игрок подошёл ближе [`WAKE_RADIUS`]: запись становится телом (обычный
//!   [`ZombieBody`] с мозгом, его двигает, бьёт и убивает тот же код, что и
//!   зомби из меню F1). Тело встаёт спящим ([`Rest`]): стоит, пока его не
//!   растолкали или пока он не заметил игрока.
//! - Ни одного игрока ближе [`SLEEP_RADIUS`]: тело снова становится записью
//!   там, где стоит сейчас, с тем же здоровьем.
//! - Записи дальше [`WAKE_RADIUS`], но в пределах дальности видимости,
//!   игроки тоже видят: рассылка ([`crate::zombie_net`]) шлёт их как стоящих
//!   зомби. Пуля попадает и в запись ([`Population::wound`]).
//! - Убитый (тело или запись) пропадает насовсем: в изменения мира
//!   ([`WorldChanges`]) пишется `Thing::Zombie(номер) = Gone` по месту, где
//!   он стоял при создании мира, и при следующей загрузке его уже нет.
//!
//! Записи есть только у мира с папкой сохранения (есть [`WorldChanges`]).
//! Куда ушли живые зомби и сколько у них здоровья, на диск не пишется: после
//! перезапуска они снова стоят на своих местах целыми.

use std::sync::Arc;

use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use shared::seat::Seated;
use shared::terrain::{Plan, Terrain, WorldPlan};
use shared::vehicle::{Vehicle, VehicleState, occupant_place};
use shared::zombie::{self, Health, ZOMBIE_HEALTH, ZombieBody};
use shared::zombie_net::ZombieState;
use shared::{Facing, MotionState, Player, Rest, SimPosition};
use worldgen::population::populate;

use crate::changes::{Change, Thing, WorldChanges};
use crate::zombie_brain::ZombieMind;
use crate::zombie_damage::{DamageZombie, ZombieKilled};
use shared::tick::Tick;

/// Ближе этого к игроку запись становится телом, м.
pub const WAKE_RADIUS: f32 = 150.0;
/// Дальше этого от всех игроков тело снова становится записью, м.
pub const SLEEP_RADIUS: f32 = 200.0;
/// Как часто проверять, кого будить и кого усыплять.
pub const CHECK_EVERY: core::time::Duration = core::time::Duration::from_millis(250);
/// Сторона клетки записей, м.
pub const CELL: f32 = 64.0;
/// Номера зомби мира у клиентов и в [`ZombieBody::id`] начинаются отсюда,
/// чтобы не совпасть с зомби из меню разработчика (те с 1).
pub const RESIDENT_ID_BASE: u32 = 1 << 31;

pub struct PopulationPlugin;

impl Plugin for PopulationPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(
            FixedUpdate,
            (
                wound_records.in_set(Tick::Damage),
                (build_population, record_kills, wake_and_sleep)
                    .chain()
                    .in_set(Tick::Effects),
            ),
        );
    }
}

/// Зомби мира, пока он записью.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Record {
    /// Номер ([`ZombieBody::id`]).
    pub id: u32,
    /// Где стоял при создании мира: по этому месту хранится, что он убит.
    pub home: Vec2,
    pub feet: Vec3,
    pub yaw: f32,
    pub variant: u8,
    pub health: f32,
    /// Как его видят игроки (стоит), посчитано заранее для рассылки.
    pub state: ZombieState,
}

impl Record {
    fn new(id: u32, home: Vec2, feet: Vec3, yaw: f32, variant: u8, health: f32) -> Self {
        let state = ZombieState::from_body(feet, zombie::facing_of(yaw), &MotionState::default(), variant);
        Self {
            id,
            home,
            feet,
            yaw,
            variant,
            health,
            state,
        }
    }
}

/// Зомби мира, пока он телом: где стоял при создании мира.
#[derive(Component, Clone, Copy, Debug, PartialEq)]
pub struct Resident {
    pub home: Vec2,
}

/// Все зомби мира: записи по клеткам и кто сейчас телом.
#[derive(Resource)]
pub struct Population {
    plan: Arc<WorldPlan>,
    cells: HashMap<IVec2, Vec<Record>>,
    /// В какой клетке лежит запись.
    cell_of: HashMap<u32, IVec2>,
    /// Кто сейчас телом: номер → где стоял при создании мира.
    awake: HashMap<u32, Vec2>,
    /// Сколько всего было при создании мира и сколько убито.
    pub generated: u32,
    pub killed: u32,
}

pub fn cell_of(p: Vec3) -> IVec2 {
    IVec2::new((p.x / CELL).floor() as i32, (p.z / CELL).floor() as i32)
}

impl Population {
    /// Записи по зерну и плану, без убитых раньше.
    pub fn new(seed: u64, terrain: &shared::terrain::TerrainData, plan: Arc<WorldPlan>, changes: &mut WorldChanges) -> Self {
        let all = populate(seed, terrain, &plan);
        let mut pop = Self {
            plan,
            cells: HashMap::default(),
            cell_of: HashMap::default(),
            awake: HashMap::default(),
            generated: all.len() as u32,
            killed: 0,
        };
        for r in all {
            let home = Vec2::new(r.x, r.z);
            let id = RESIDENT_ID_BASE + r.id;
            if changes.get(home, &thing(id)) == Some(&Change::Gone) {
                pop.killed += 1;
                continue;
            }
            pop.insert(Record::new(id, home, Vec3::new(r.x, r.y, r.z), r.yaw, r.variant, ZOMBIE_HEALTH));
        }
        pop
    }

    fn insert(&mut self, record: Record) {
        let cell = cell_of(record.feet);
        self.cell_of.insert(record.id, cell);
        self.cells.entry(cell).or_default().push(record);
    }

    fn take(&mut self, id: u32) -> Option<Record> {
        let cell = self.cell_of.remove(&id)?;
        let records = self.cells.get_mut(&cell)?;
        let i = records.iter().position(|r| r.id == id)?;
        let record = records.swap_remove(i);
        if records.is_empty() {
            self.cells.remove(&cell);
        }
        Some(record)
    }

    /// Запись зомби (если он сейчас записью).
    pub fn record(&self, id: u32) -> Option<&Record> {
        let cell = self.cell_of.get(&id)?;
        self.cells.get(cell)?.iter().find(|r| r.id == id)
    }

    /// Записи в клетке.
    pub fn in_cell(&self, cell: IVec2) -> &[Record] {
        self.cells.get(&cell).map_or(&[], Vec::as_slice)
    }

    /// Сколько зомби сейчас записями и сколько телами.
    pub fn counts(&self) -> (usize, usize) {
        (self.cell_of.len(), self.awake.len())
    }

    /// Урон зомби, который сейчас записью. `true`: убит (запись уберёт
    /// [`record_kills`]).
    pub fn wound(&mut self, id: u32, damage: f32) -> bool {
        let Some(cell) = self.cell_of.get(&id) else { return false };
        let Some(record) = self.cells.get_mut(cell).and_then(|rs| rs.iter_mut().find(|r| r.id == id)) else {
            return false;
        };
        record.health -= damage;
        record.health <= 0.0
    }

    /// Зомби убит: убрать насовсем и записать в изменения мира.
    fn kill(&mut self, id: u32, changes: &mut WorldChanges) {
        let home = match self.awake.remove(&id) {
            Some(home) => home,
            None => match self.take(id) {
                Some(record) => record.home,
                None => return,
            },
        };
        changes.set(home, thing(id), Change::Gone);
        self.killed += 1;
    }
}

/// Под каким номером зомби лежит в изменениях мира.
fn thing(id: u32) -> Thing {
    Thing::Zombie((id - RESIDENT_ID_BASE) as u64)
}

/// Мир загружен (или сменился): расставить зомби мира записями.
fn build_population(
    terrain: Option<Res<Terrain>>,
    plan: Option<Res<Plan>>,
    changes: Option<ResMut<WorldChanges>>,
    population: Option<Res<Population>>,
    residents: Query<Entity, With<Resident>>,
    mut commands: Commands,
) {
    let (Some(terrain), Some(plan), Some(mut changes)) = (terrain, plan, changes) else {
        return;
    };
    if population.is_some_and(|p| Arc::ptr_eq(&p.plan, &plan.0)) {
        return;
    }
    for entity in &residents {
        commands.entity(entity).despawn();
    }
    let started = std::time::Instant::now();
    let pop = Population::new(terrain.settings.seed, &terrain, plan.0.clone(), &mut changes);
    info!(
        "Зомби мира: {} (убито раньше {}, всего было {}), расстановка {:.0} мс",
        pop.generated - pop.killed,
        pop.killed,
        pop.generated,
        started.elapsed().as_secs_f32() * 1000.0
    );
    commands.insert_resource(pop);
}

/// Урон зомби мира, который сейчас записью (тела нет, урон телам снимает
/// `zombie_damage`). Убит: [`ZombieKilled`], как и для тела. Убитый на этом
/// тике второй раз не умирает.
fn wound_records(
    mut damage: MessageReader<DamageZombie>,
    mut killed: MessageWriter<ZombieKilled>,
    population: Option<ResMut<Population>>,
) {
    let Some(mut population) = population else {
        damage.clear();
        return;
    };
    let mut dead = bevy::platform::collections::HashSet::new();
    for hit in damage.read() {
        if !dead.contains(&hit.id) && population.wound(hit.id, hit.amount) {
            dead.insert(hit.id);
            killed.write(ZombieKilled { id: hit.id });
        }
    }
}

/// Убитые зомби мира пропадают насовсем (кто умер, решает `zombie_damage`).
fn record_kills(
    mut kills: MessageReader<ZombieKilled>,
    population: Option<ResMut<Population>>,
    changes: Option<ResMut<WorldChanges>>,
) {
    let (Some(mut population), Some(mut changes)) = (population, changes) else {
        kills.clear();
        return;
    };
    for id in kills.read().map(|k| k.id).filter(|&id| id >= RESIDENT_ID_BASE) {
        population.kill(id, &mut changes);
    }
}

#[allow(clippy::too_many_arguments)]
fn wake_and_sleep(
    time: Res<Time>,
    mut since: Local<core::time::Duration>,
    population: Option<ResMut<Population>>,
    players: Query<(&SimPosition, Option<&Seated>), With<Player>>,
    vehicles: Query<(&Vehicle, &VehicleState)>,
    residents: Query<(Entity, &ZombieBody, &SimPosition, &Facing, &Health, &Resident)>,
    mut commands: Commands,
) {
    let Some(mut population) = population else { return };
    *since += time.delta();
    if *since < CHECK_EVERY {
        return;
    }
    *since = core::time::Duration::ZERO;
    let places: Vec<Vec2> = players
        .iter()
        .map(|(p, seated)| occupant_place(p, seated, &vehicles).xz())
        .collect();

    // Далеко от всех: снова запись.
    for (entity, body, feet, facing, health, resident) in &residents {
        // Убит на этом тике (тело ещё не убрано): уже не запись.
        if !population.awake.contains_key(&body.id) {
            continue;
        }
        let near = places.iter().any(|p| p.distance_squared(feet.0.xz()) <= SLEEP_RADIUS * SLEEP_RADIUS);
        if near {
            continue;
        }
        commands.entity(entity).despawn();
        population.awake.remove(&body.id);
        population.insert(Record::new(
            body.id,
            resident.home,
            feet.0,
            zombie::yaw_of(facing.0),
            body.variant,
            health.0,
        ));
    }

    // Близко к игроку: тело.
    let reach = (WAKE_RADIUS / CELL).ceil() as i32;
    let mut woken: Vec<Record> = Vec::new();
    for place in &places {
        let home = cell_of(Vec3::new(place.x, 0.0, place.y));
        for dz in -reach..=reach {
            for dx in -reach..=reach {
                let cell = home + IVec2::new(dx, dz);
                let Some(records) = population.cells.get_mut(&cell) else { continue };
                let mut i = 0;
                while i < records.len() {
                    if records[i].feet.xz().distance_squared(*place) <= WAKE_RADIUS * WAKE_RADIUS {
                        woken.push(records.swap_remove(i));
                    } else {
                        i += 1;
                    }
                }
                if records.is_empty() {
                    population.cells.remove(&cell);
                }
            }
        }
    }
    for r in woken {
        population.cell_of.remove(&r.id);
        population.awake.insert(r.id, r.home);
        commands.spawn((
            Name::new("Zombie"),
            ZombieBody {
                id: r.id,
                variant: r.variant,
            },
            Resident { home: r.home },
            SimPosition(r.feet),
            Facing(zombie::facing_of(r.yaw)),
            Health(r.health),
            Rest {
                asleep: true,
                fresh: false,
            },
            ZombieMind::default(),
        ));
    }
}

/// Своя игра вышла в меню: забыть зомби мира (записи и тела).
pub fn forget(world: &mut World) {
    world.remove_resource::<Population>();
    let residents: Vec<Entity> = world
        .query_filtered::<Entity, With<Resident>>()
        .iter(world)
        .collect();
    for entity in residents {
        world.despawn(entity);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn world() -> (shared::terrain::TerrainData, Arc<WorldPlan>) {
        let (terrain, plan) = worldgen::plan::build_world(42, 1024);
        (terrain, Arc::new(plan))
    }

    #[test]
    fn killed_stay_dead_after_reload() {
        let (terrain, plan) = world();
        let mut changes = WorldChanges::in_memory();
        let mut pop = Population::new(42, &terrain, plan.clone(), &mut changes);
        let total = pop.counts().0;
        assert!(total > 100, "мало зомби: {total}");
        let victim = pop.cells.values().next().unwrap()[0].id;
        assert!(!pop.wound(victim, 40.0));
        assert!(pop.wound(victim, 70.0));
        pop.kill(victim, &mut changes);
        assert!(pop.record(victim).is_none());
        assert_eq!(pop.counts().0, total - 1);
        // Тот же мир загружен заново: убитого нет, остальные на месте.
        let again = Population::new(42, &terrain, plan, &mut changes);
        assert_eq!(again.counts().0, total - 1);
        assert_eq!(again.killed, 1);
        assert!(again.record(victim).is_none());
    }
}
