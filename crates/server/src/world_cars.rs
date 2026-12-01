//! Машины, расставленные по миру: у домов и на дорогах.
//!
//! Где стоят машины, считается из плана мира ([`car_spots`]): у части домов
//! машина во дворе перед фасадом, вдоль дорог и улиц машины брошены у края.
//! Вид машины выбирается по таблице места ([`HOUSE_CARS`], [`STREET_CARS`],
//! [`ROAD_CARS`], [`TRACK_CARS`]). Всё считается одинаково каждый раз из
//! плана, номер места ([`CarSpot::id`]) от зерна дома или от точки на дороге.
//!
//! Живых машин мало: машина места появляется, когда игрок подходит ближе
//! [`LOAD_RADIUS`], и убирается, когда все дальше [`UNLOAD_RADIUS`]. Пока её
//! никто не трогал, на ней висит [`WorldCar`] и в файл машин она не пишется.
//! Сел в неё кто-то или её сдвинули: [`WorldCar`] снимается, в изменения мира
//! пишется, что место пустое ([`Thing::ParkedCar`]), и дальше это обычная
//! машина, она сохраняется вместе с первой (`vehicles.ron`).

use bevy::platform::collections::{HashMap, HashSet};
use bevy::prelude::*;
use lightyear::connection::client::Connected;
use lightyear::connection::host::HostClient;
use lightyear::prelude::server::*;
use lightyear::prelude::*;
use shared::seat::Seated;
use shared::tick::Tick;
use shared::terrain::{BuiltFor, Plan, Terrain, TerrainData};
use shared::stream::LoadsWorld;
use shared::vehicle::{Vehicle, VehicleKind, VehicleState};
use shared::{Player, SimPosition};
use worldgen::building::{Edge, CELL};
use worldgen::plan::{PlanHouse, RoadKind, WorldPlan};
use worldgen::terrain::GRID_STEP;

use crate::changes::{Change, Thing, WorldChanges};

// ------------------------------------------------------------ сколько и где

/// Доля домов, у которых во дворе стоит машина.
pub const HOUSE_CAR_CHANCE: f32 = 0.4;

/// Вдоль дороги вида: через сколько метров место под машину и с какой
/// вероятностью там машина.
pub fn road_density(kind: RoadKind) -> (f32, f32) {
    match kind {
        RoadKind::Highway => (120.0, 0.25),
        RoadKind::Road => (150.0, 0.2),
        RoadKind::Track => (250.0, 0.1),
        RoadKind::MainStreet => (30.0, 0.3),
        RoadKind::Street => (30.0, 0.2),
    }
}

/// Какие машины где стоят: вид и вес (чем больше, тем чаще).
/// Во дворах легковые и пикапы; длинные (автодом, грузовики) во двор не влезают.
pub const HOUSE_CARS: &[(VehicleKind, u32)] = &[
    (VehicleKind::CarMedium, 45),
    (VehicleKind::Ute, 25),
    (VehicleKind::Muscle, 8),
    (VehicleKind::HotRod, 4),
    (VehicleKind::Buggy, 3),
    (VehicleKind::GolfCart, 4),
    (VehicleKind::NewsVan, 3),
    (VehicleKind::IceCream, 3),
];

/// На улицах поселений: легковые, фургоны, иногда скорая и автобус.
pub const STREET_CARS: &[(VehicleKind, u32)] = &[
    (VehicleKind::CarMedium, 40),
    (VehicleKind::Ute, 18),
    (VehicleKind::Muscle, 8),
    (VehicleKind::HotRod, 4),
    (VehicleKind::NewsVan, 6),
    (VehicleKind::IceCream, 5),
    (VehicleKind::Ambulance, 6),
    (VehicleKind::Camper, 4),
    (VehicleKind::PrisonBus, 2),
    (VehicleKind::ArmyTruck, 3),
    (VehicleKind::BigRig, 2),
];

/// На трассах и дорогах между поселениями: больше грузовиков, автодомов,
/// армейские машины и автобусы.
pub const ROAD_CARS: &[(VehicleKind, u32)] = &[
    (VehicleKind::CarMedium, 35),
    (VehicleKind::Ute, 18),
    (VehicleKind::Muscle, 5),
    (VehicleKind::HotRod, 3),
    (VehicleKind::Camper, 8),
    (VehicleKind::BigRig, 12),
    (VehicleKind::ArmyTruck, 6),
    (VehicleKind::Ambulance, 4),
    (VehicleKind::PrisonBus, 3),
    (VehicleKind::NewsVan, 4),
    (VehicleKind::IceCream, 2),
];

/// На грунтовках: пикапы, багги, армейские грузовики.
pub const TRACK_CARS: &[(VehicleKind, u32)] = &[
    (VehicleKind::Ute, 50),
    (VehicleKind::CarMedium, 25),
    (VehicleKind::Buggy, 15),
    (VehicleKind::ArmyTruck, 10),
];

fn table_for(road: RoadKind) -> &'static [(VehicleKind, u32)] {
    match road {
        RoadKind::Highway | RoadKind::Road => ROAD_CARS,
        RoadKind::Track => TRACK_CARS,
        RoadKind::MainStreet | RoadKind::Street => STREET_CARS,
    }
}

/// Машина ближе этого к игроку появляется, м.
pub const LOAD_RADIUS: f32 = 250.0;
/// Машина дальше этого от всех игроков убирается, м.
pub const UNLOAD_RADIUS: f32 = 320.0;
/// Как часто проверять, какие машины появляются и убираются, с.
const STREAM_INTERVAL: f32 = 0.5;
/// Сдвинули дальше этого от места: машину тронули, м.
const TOUCH_DISTANCE: f32 = 1.0;

/// Машина во дворе: центр от фасада к улице, м.
const YARD_FROM_FACADE: f32 = 1.6;
/// Машина во дворе не ближе этого к входной двери (вдоль фасада), м:
/// место под пандус и проход.
const YARD_FROM_DOOR: f32 = 1.5;
/// Между краем машины и краем улицы, у которой она стоит, м.
const CURB_GAP: f32 = 0.2;
/// Машина на дороге не ближе этого к концу отрезка улицы (перекрёсток), м.
const STREET_END_GAP: f32 = 12.0;
/// Машина не ближе этого к дому, м.
const HOUSE_GAP: f32 = 0.5;
/// Машина не ближе этого к реке (к краю воды), м.
const RIVER_GAP: f32 = 4.0;
/// Наибольший перепад земли под машиной, м.
const MAX_GROUND_SPREAD: f32 = 0.8;
/// Между машинами не меньше этого, м.
const CAR_GAP: f32 = 1.0;
/// У места появления игроков и у первой машины машин нет, м.
const SPAWN_CLEAR: f32 = 20.0;
/// Где первая машина от места появления (см. `spawn_car`).
pub const FIRST_CAR_SPOT: Vec2 = Vec2::new(0.0, -8.0);

// ------------------------------------------------------------ места

/// Место, где стоит машина мира.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CarSpot {
    /// Постоянный номер места (от зерна дома или точки на дороге).
    pub id: u64,
    pub kind: VehicleKind,
    /// Центр машины на земле (X, Z), м.
    pub at: Vec2,
    /// Поворот вокруг вертикали (0 = перёд смотрит в −Z).
    pub yaw: f32,
}

/// Все места машин мира, по порядку: сначала у домов, потом на дорогах.
pub fn car_spots(plan: &WorldPlan, terrain: &TerrainData) -> Vec<CarSpot> {
    let checks = Checks::new(plan, terrain);
    let mut candidates = Vec::new();
    for house in &plan.houses {
        if let Some(spot) = house_spot(house, &checks) {
            candidates.push(spot);
        }
    }
    for (index, road) in plan.roads.iter().enumerate() {
        road_spots(index, road.kind, &road.points, &checks, &mut candidates);
    }

    // Машины не стоят друг на друге: первая (дом раньше дороги) остаётся.
    let mut out: Vec<CarSpot> = Vec::with_capacity(candidates.len());
    let mut grid: HashMap<IVec2, Vec<usize>> = HashMap::default();
    let reach = |s: &CarSpot| s.kind.spec().body.xz().length() / 2.0;
    for spot in candidates {
        let cell = grid_cell(spot.at);
        let r = reach(&spot);
        let clash = (-1..=1).any(|dz| {
            (-1..=1).any(|dx| {
                grid.get(&(cell + IVec2::new(dx, dz))).is_some_and(|list| {
                    list.iter().any(|&j| {
                        let other = &out[j];
                        other.at.distance(spot.at) < r + reach(other) + CAR_GAP
                    })
                })
            })
        });
        if clash {
            continue;
        }
        grid.entry(cell).or_default().push(out.len());
        out.push(spot);
    }
    out
}

/// Машина во дворе дома: вдоль фасада, сбоку от входной двери.
fn house_spot(house: &PlanHouse, checks: &Checks) -> Option<CarSpot> {
    let id = mix(1, house.seed);
    let mut rng = Rng(id);
    if rng.unit() >= HOUSE_CAR_CHANCE {
        return None;
    }
    let kind = pick(HOUSE_CARS, &mut rng);
    let length = kind.spec().body.z;
    let plan = house.building().floors.swap_remove(0);
    let door = (0..plan.width)
        .find(|&x| plan.edge_z(x, 0) == Edge::FrontDoor)
        .map_or(house.width / 2.0, |x| (x as f32 + 0.5) * CELL);
    // Слева или справа от двери; не влезло с одной стороны, пробуем другую.
    let first = rng.unit() < 0.5;
    let back_out = rng.unit() < 0.5;
    for left in [first, !first] {
        let off = YARD_FROM_DOOR + length / 2.0;
        let u = if left { door - off } else { door + off };
        let (x, z) = house.to_world(u, -YARD_FROM_FACADE);
        // Вдоль фасада, в любую сторону.
        let (ax, az) = house.axis_x();
        let dir = if back_out { Vec2::new(-ax, -az) } else { Vec2::new(ax, az) };
        let spot = CarSpot {
            id,
            kind,
            at: Vec2::new(x, z),
            yaw: yaw_of(dir),
        };
        if checks.fits(&spot, None) {
            return Some(spot);
        }
    }
    None
}

/// Машины вдоль одной дороги: у правого или левого края, по ходу движения.
fn road_spots(
    index: usize,
    road: RoadKind,
    points: &[(f32, f32)],
    checks: &Checks,
    out: &mut Vec<CarSpot>,
) {
    let (step, chance) = road_density(road);
    let street = matches!(road, RoadKind::MainStreet | RoadKind::Street);
    let total: f32 = points
        .windows(2)
        .map(|w| Vec2::from(w[0]).distance(Vec2::from(w[1])))
        .sum();
    let mut along = step / 2.0;
    while along < total {
        let here = along;
        along += step;
        if street && (here < STREET_END_GAP || here > total - STREET_END_GAP) {
            continue;
        }
        let Some((p, dir)) = point_along(points, here) else { break };
        let id = mix(2, ((p.x * 10.0).round() as i64 as u64) << 32 ^ ((p.y * 10.0).round() as i64 as u64 & 0xFFFF_FFFF));
        let mut rng = Rng(id);
        if rng.unit() >= chance {
            continue;
        }
        let kind = pick(table_for(road), &mut rng);
        let width = kind.spec().body.x;
        // +1 = правый край по ходу дороги, −1 = левый (машина смотрит назад).
        let side = if rng.unit() < 0.5 { 1.0 } else { -1.0 };
        let right = Vec2::new(-dir.y, dir.x);
        let off = (road.width() / 2.0 - width / 2.0 - CURB_GAP).max(0.0);
        let spot = CarSpot {
            id,
            kind,
            at: p + right * side * off,
            yaw: yaw_of(dir * side),
        };
        if checks.fits(&spot, Some(index)) {
            out.push(spot);
        }
    }
}

/// Точка и направление на ломаной через `along` метров от начала.
fn point_along(points: &[(f32, f32)], mut along: f32) -> Option<(Vec2, Vec2)> {
    for w in points.windows(2) {
        let (a, b) = (Vec2::from(w[0]), Vec2::from(w[1]));
        let l = a.distance(b);
        if l <= 1e-3 {
            continue;
        }
        if along <= l {
            let dir = (b - a) / l;
            return Some((a + dir * along, dir));
        }
        along -= l;
    }
    None
}

/// Поворот, при котором перёд машины смотрит вдоль `dir` (X, Z).
fn yaw_of(dir: Vec2) -> f32 {
    (-dir.x).atan2(-dir.y)
}

/// Проверки места: не на дороге, не в доме, не в воде, не на круче.
struct Checks<'a> {
    plan: &'a WorldPlan,
    terrain: &'a TerrainData,
    /// Отрезки дорог по клеткам: (номер дороги, начало, конец, полуширина).
    roads: HashMap<IVec2, Vec<(usize, Vec2, Vec2, f32)>>,
    houses: HashMap<IVec2, Vec<usize>>,
    /// Точки рек: место и полуширина воды.
    rivers: HashMap<IVec2, Vec<(Vec2, f32)>>,
    lakes: HashSet<u32>,
    /// Где пусто: место появления и первая машина.
    clear: [Vec2; 2],
}

/// Клетка сетки поиска, м.
const GRID: f32 = 64.0;

fn grid_cell(p: Vec2) -> IVec2 {
    (p / GRID).floor().as_ivec2()
}

impl<'a> Checks<'a> {
    fn new(plan: &'a WorldPlan, terrain: &'a TerrainData) -> Self {
        let mut roads: HashMap<IVec2, Vec<_>> = HashMap::default();
        for (i, r) in plan.roads.iter().enumerate() {
            let half = r.kind.width() / 2.0;
            for w in r.points.windows(2) {
                let (a, b) = (Vec2::from(w[0]), Vec2::from(w[1]));
                let (lo, hi) = (grid_cell(a.min(b) - half), grid_cell(a.max(b) + half));
                for z in lo.y..=hi.y {
                    for x in lo.x..=hi.x {
                        roads.entry(IVec2::new(x, z)).or_default().push((i, a, b, half));
                    }
                }
            }
        }
        let mut houses: HashMap<IVec2, Vec<usize>> = HashMap::default();
        for (i, h) in plan.houses.iter().enumerate() {
            let (cx, cz) = h.center();
            let r = h.radius();
            let (lo, hi) = (
                grid_cell(Vec2::new(cx - r, cz - r)),
                grid_cell(Vec2::new(cx + r, cz + r)),
            );
            for z in lo.y..=hi.y {
                for x in lo.x..=hi.x {
                    houses.entry(IVec2::new(x, z)).or_default().push(i);
                }
            }
        }
        let mut rivers: HashMap<IVec2, Vec<_>> = HashMap::default();
        for river in &plan.rivers {
            for p in river {
                let at = Vec2::new(p.x, p.z);
                rivers.entry(grid_cell(at)).or_default().push((at, p.width / 2.0));
            }
        }
        let lakes = plan.lakes.iter().flat_map(|l| l.cells.iter().copied()).collect();
        let spawn = Vec2::new(plan.spawn.0, plan.spawn.1);
        Self {
            plan,
            terrain,
            roads,
            houses,
            rivers,
            lakes,
            clear: [spawn, spawn + FIRST_CAR_SPOT],
        }
    }

    /// Машина здесь никому не мешает. `own_road`: дорога, на которой она
    /// стоит (её край не считается).
    fn fits(&self, spot: &CarSpot, own_road: Option<usize>) -> bool {
        let body = spot.kind.spec().body;
        let half = Vec2::new(body.x, body.z) / 2.0;
        let reach = half.length();
        if self.clear.iter().any(|c| c.distance(spot.at) < SPAWN_CLEAR + reach) {
            return false;
        }
        if self.terrain.clamp_to_map(spot.at) != spot.at {
            return false;
        }
        // Точки по контуру и внутри машины, через метр.
        let rot = Mat2::from_angle(-spot.yaw);
        let (nx, nz) = ((body.x).ceil() as i32, (body.z).ceil() as i32);
        let mut samples = Vec::with_capacity(((nx + 1) * (nz + 1)) as usize);
        for j in 0..=nz {
            for i in 0..=nx {
                let local = Vec2::new(
                    -half.x + body.x * i as f32 / nx as f32,
                    -half.y + body.z * j as f32 / nz as f32,
                );
                samples.push(spot.at + rot * local);
            }
        }
        let near = |map_cells: IVec2| {
            (-1..=1).flat_map(move |dz| (-1..=1).map(move |dx| map_cells + IVec2::new(dx, dz)))
        };
        let cell = grid_cell(spot.at);

        // Земля под машиной ровная и не в воде.
        let (mut lo, mut hi) = (f32::MAX, f32::MIN);
        for p in &samples {
            let h = self.terrain.height(p.x, p.y);
            lo = lo.min(h);
            hi = hi.max(h);
            if self.lakes.contains(&self.grid_index(*p)) {
                return false;
            }
        }
        if hi - lo > MAX_GROUND_SPREAD {
            return false;
        }
        for c in near(cell) {
            if let Some(list) = self.rivers.get(&c)
                && list.iter().any(|(at, w)| at.distance(spot.at) < w + reach + RIVER_GAP)
            {
                return false;
            }
        }

        // Не на чужой дороге.
        for c in near(cell) {
            let Some(list) = self.roads.get(&c) else { continue };
            for &(road, a, b, half_road) in list {
                if Some(road) == own_road {
                    continue;
                }
                if samples.iter().any(|&p| segment_distance(p, a, b) < half_road) {
                    return false;
                }
            }
        }

        // Не в доме.
        for c in near(cell) {
            let Some(list) = self.houses.get(&c) else { continue };
            for &i in list {
                let h = &self.plan.houses[i];
                if samples.iter().any(|p| h.distance(p.x, p.y) < HOUSE_GAP) {
                    return false;
                }
            }
        }
        true
    }

    /// Номер точки сетки высот рядом с местом (как в озёрах плана).
    fn grid_index(&self, p: Vec2) -> u32 {
        let n = self.terrain.points as i64;
        let origin = -((n - 1) as f32) * GRID_STEP / 2.0;
        let ix = (((p.x - origin) / GRID_STEP).round() as i64).clamp(0, n - 1);
        let iz = (((p.y - origin) / GRID_STEP).round() as i64).clamp(0, n - 1);
        (iz * n + ix) as u32
    }
}

fn segment_distance(p: Vec2, a: Vec2, b: Vec2) -> f32 {
    let ab = b - a;
    let t = ((p - a).dot(ab) / ab.length_squared().max(1e-6)).clamp(0.0, 1.0);
    p.distance(a + ab * t)
}

/// Вид машины из таблицы по весам.
fn pick(table: &[(VehicleKind, u32)], rng: &mut Rng) -> VehicleKind {
    let total: u32 = table.iter().map(|(_, w)| w).sum();
    let mut r = (rng.next() % total as u64) as u32;
    for &(kind, w) in table {
        if r < w {
            return kind;
        }
        r -= w;
    }
    table[0].0
}

/// Перемешать два числа в одно (splitmix64).
fn mix(a: u64, b: u64) -> u64 {
    let mut z = a.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ b;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        mix(self.0, 0)
    }

    fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }
}

// ------------------------------------------------------------ в игре

/// Машина мира, которую ещё никто не трогал: появляется и убирается сама.
/// Мир вокруг себя не грузит (их много, а стоят они там, где игроки и так
/// рядом); тронули: метка снимается, машина грузит мир как обычная.
#[derive(Component, Clone, Copy, Debug)]
pub struct WorldCar {
    pub id: u64,
    pub at: Vec2,
}

/// Места машин текущего мира и какие из них сейчас стоят в игре.
#[derive(Resource, Default)]
pub struct WorldCars {
    built: BuiltFor,
    spots: Vec<CarSpot>,
    grid: HashMap<IVec2, Vec<u32>>,
    live: HashMap<u64, Entity>,
    clock: f32,
}

impl WorldCars {
    pub fn spots(&self) -> &[CarSpot] {
        &self.spots
    }
}

/// Клетка сетки мест, м: крупная, мест в ней немного.
const SPOT_CELL: f32 = 128.0;

pub struct WorldCarsPlugin;

impl Plugin for WorldCarsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<WorldCars>()
            .add_observer(quiet_world_car)
            .add_observer(touched_world_car)
            .add_systems(FixedUpdate, (claim_touched, stream_world_cars).chain().in_set(Tick::Effects));
    }
}

fn quiet_world_car(trigger: On<Add<WorldCar>>, mut commands: Commands) {
    commands.entity(trigger.entity).remove::<LoadsWorld>();
}

fn touched_world_car(trigger: On<Remove<WorldCar>>, mut commands: Commands) {
    // Машину могут и убрать совсем, тогда ставить некуда.
    commands.entity(trigger.entity).try_insert(LoadsWorld);
}

/// Машину тронули (в неё сели или её сдвинули): теперь она обычная машина,
/// а на её месте больше ничего не появится.
fn claim_touched(
    cars: Query<(Entity, &WorldCar, &VehicleState)>,
    seated: Query<&Seated>,
    mut world_cars: ResMut<WorldCars>,
    mut changes: Option<ResMut<WorldChanges>>,
    mut commands: Commands,
) {
    for (entity, car, state) in &cars {
        let sat = seated.iter().any(|s| s.vehicle == entity);
        let moved = state.position.xz().distance(car.at) > TOUCH_DISTANCE;
        if !sat && !moved {
            continue;
        }
        if let Some(changes) = changes.as_deref_mut() {
            changes.set(car.at, Thing::ParkedCar(car.id), Change::Gone);
        }
        world_cars.live.remove(&car.id);
        commands.entity(entity).remove::<WorldCar>();
    }
}

/// Машины мест появляются рядом с игроками и убираются, когда все ушли.
#[allow(clippy::too_many_arguments)]
fn stream_world_cars(
    time: Res<Time>,
    terrain: Option<Res<Terrain>>,
    plan: Option<Res<Plan>>,
    mut world_cars: ResMut<WorldCars>,
    mut changes: Option<ResMut<WorldChanges>>,
    players: Query<(&SimPosition, Option<&Seated>), With<Player>>,
    vehicles: Query<(Entity, &VehicleState, Has<WorldCar>), With<Vehicle>>,
    clients: Query<(&RemoteId, Has<HostClient>), (With<ClientOf>, With<Connected>)>,
    mut commands: Commands,
) {
    let wc = &mut *world_cars;
    if wc.built.changed(terrain.as_deref(), plan.as_deref()) {
        wc.live.clear();
        wc.spots.clear();
        wc.grid.clear();
        if let (Some(terrain), Some(plan)) = (terrain.as_deref(), plan.as_deref()) {
            wc.spots = car_spots(plan, terrain);
            for (i, s) in wc.spots.iter().enumerate() {
                wc.grid
                    .entry((s.at / SPOT_CELL).floor().as_ivec2())
                    .or_default()
                    .push(i as u32);
            }
            info!("Машин по миру: {}", wc.spots.len());
        }
    }
    wc.clock += time.delta_secs();
    if wc.clock < STREAM_INTERVAL {
        return;
    }
    wc.clock = 0.0;
    let Some(terrain) = terrain else { return };
    // Первая (и сохранённые) машины ещё не поставлены: ждём, чтобы не
    // поставить машину места поверх сохранённой.
    if clients.is_empty() || !vehicles.iter().any(|(_, _, world)| !world) {
        return;
    }

    // Где игроки: сидящий там, где его машина.
    let points: Vec<Vec2> = players
        .iter()
        .map(|(p, seated)| {
            seated
                .and_then(|s| vehicles.get(s.vehicle).ok())
                .map_or(p.0.xz(), |(_, v, _)| v.position.xz())
        })
        .collect();

    // Ушли все: убрать.
    wc.live.retain(|_, entity| {
        let Ok((_, state, world)) = vehicles.get(*entity) else {
            return false;
        };
        if !world {
            return false;
        }
        let at = state.position.xz();
        let near = points.iter().any(|p| p.distance(at) < UNLOAD_RADIUS);
        if !near {
            commands.entity(*entity).despawn();
        }
        near
    });

    // Подошли: поставить.
    let interpolate = match clients.iter().find(|(_, host)| *host) {
        Some((host, _)) => NetworkTarget::AllExceptSingle(host.0),
        None => NetworkTarget::All,
    };
    let reach = (LOAD_RADIUS / SPOT_CELL).ceil() as i32;
    let mut seen = HashSet::new();
    for p in &points {
        let c = (*p / SPOT_CELL).floor().as_ivec2();
        for dz in -reach..=reach {
            for dx in -reach..=reach {
                let Some(list) = wc.grid.get(&(c + IVec2::new(dx, dz))) else { continue };
                for &i in list {
                    let spot = wc.spots[i as usize];
                    if spot.at.distance(*p) > LOAD_RADIUS
                        || wc.live.contains_key(&spot.id)
                        || !seen.insert(spot.id)
                    {
                        continue;
                    }
                    if let Some(changes) = changes.as_deref_mut()
                        && changes.get(spot.at, &Thing::ParkedCar(spot.id)).is_some()
                    {
                        continue;
                    }
                    // На месте стоит другая машина (её сюда пригнали): не сейчас.
                    let r = spot.kind.spec().body.xz().length() / 2.0;
                    let taken = vehicles.iter().any(|(_, v, _)| {
                        v.position.xz().distance(spot.at) < r + 5.0
                    });
                    if taken {
                        continue;
                    }
                    let entity = crate::place_vehicle(
                        &mut commands,
                        &terrain,
                        interpolate.clone(),
                        spot.kind,
                        spot.at,
                        spot.yaw,
                    );
                    commands.entity(entity).insert((
                        shared::vehicle::VehicleWear::found(spot.kind.spec(), spot.id),
                        WorldCar {
                            id: spot.id,
                            at: spot.at,
                        },
                    ));
                    wc.live.insert(spot.id, entity);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use worldgen::plan::build_world;

    #[test]
    fn spots_are_stable_and_spread() {
        let (terrain, plan) = build_world(42, 4096);
        let a = car_spots(&plan, &terrain);
        let b = car_spots(&plan, &terrain);
        assert_eq!(a, b);
        assert!(!a.is_empty());
        let ids: HashSet<u64> = a.iter().map(|s| s.id).collect();
        assert_eq!(ids.len(), a.len(), "номера мест не повторяются");
        let at_houses = a.iter().filter(|s| HOUSE_CARS.iter().any(|(k, _)| *k == s.kind)).count();
        assert!(at_houses > 0);
        // Ни одна машина не в доме и не на месте появления.
        let spawn = Vec2::new(plan.spawn.0, plan.spawn.1);
        for s in &a {
            assert!(s.at.distance(spawn) > SPAWN_CLEAR);
            for h in &plan.houses {
                assert!(h.distance(s.at.x, s.at.y) > HOUSE_GAP, "{s:?} в доме");
            }
        }
        // Машины не стоят друг на друге.
        for (i, s) in a.iter().enumerate() {
            for t in &a[i + 1..] {
                assert!(s.at.distance(t.at) > 2.0, "{s:?} и {t:?}");
            }
        }
    }

    #[test]
    fn tables_have_weight() {
        for table in [HOUSE_CARS, STREET_CARS, ROAD_CARS, TRACK_CARS] {
            assert!(table.iter().map(|(_, w)| w).sum::<u32>() > 0);
        }
        // Во двор влезают только машины не длиннее 6 м.
        for (kind, _) in HOUSE_CARS {
            assert!(kind.spec().body.z <= 6.0, "{kind:?} не влезет во двор");
        }
    }
}
