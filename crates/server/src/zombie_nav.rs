//! Дорога для зомби вокруг домов и что зомби видит (только на сервере).
//!
//! Вокруг каждого игрока раз в [`REBUILD_EVERY`] тиков строится квадрат
//! клеток по [`NAV_CELL`] м со стороной 2 × [`FIELD_HALF`] ([`NavField`]):
//! - какие клетки заняты стенами и мебелью домов (по плану мира, как для пуль
//!   в `shared::obstacle`, только сверху, без высоты);
//! - если за игроком кто-то идёт, ещё и «поле пути»: сколько шагов от каждой
//!   клетки до игрока в обход стен (волна от игрока, как разлитая вода).
//!
//! Зомби по полю пути не считает путь сам: смотрит на свою клетку и идёт
//! вниз по полю (к соседу с меньшим числом). Поэтому сколько бы зомби ни шло
//! к игроку, путь считается один раз на игрока, а зомби платит за шаг
//! несколько чтений из массива.
//!
//! Видит ли зомби игрока: прямая между ними не проходит через клетку, где
//! стена на высоте глаз. Сквозь двери и окна видно.
//!
//! Полы, фундаменты, пандусы и крыши в клетках не занимают: по ним ходят.
//! Что выше пола, чем [`LOW_FURNITURE`], мешает (через низкое перешагивают).

use std::sync::Arc;

use bevy::platform::collections::{HashMap, HashSet};
use bevy::prelude::*;
use shared::houses::{BlockKind, HouseBodies, house_blocks, house_transform};
use shared::player_health::PlayerHealth;
use shared::seat::Seated;
use shared::terrain::{Plan, Terrain};
use shared::{Player, SimPosition};

/// Сторона клетки, м. Дверь 1 м шириной: в проём всегда попадает клетка.
pub const NAV_CELL: f32 = 0.4;
/// Поле от игрока во все стороны, м (дальше, чем зомби теряет игрока).
pub const FIELD_HALF: f32 = 36.0;
/// Клеток по стороне поля.
const SIZE: usize = (2.0 * FIELD_HALF / NAV_CELL) as usize;
/// Стены и мебель раздуваем на столько, м: стена 0,2 м становится толще
/// клетки, так что сплошная, а дверь 1 м остаётся шире клетки.
const INFLATE: f32 = 0.15;
/// Что ниже этого (над полом) не мешает: перешагивают, м.
const LOW_FURNITURE: f32 = 0.4;
/// Что начинается выше этого (над полом), проходят под ним, м (рост 1,8).
const BODY_TOP: f32 = 1.8;
/// Высота глаз над полом: что на этой высоте, закрывает вид, м.
const EYES: f32 = 1.6;
/// Раз в сколько тиков поле перестраивается (по очереди по игрокам).
pub const REBUILD_EVERY: u32 = 15;
/// На сколько клеток вперёд по полю пути смотрит зомби (сглаживает углы).
const LOOK_AHEAD: usize = 4;
/// Цена шага по полю пути: прямо и по диагонали (≈ 1 : √2).
const STRAIGHT: u16 = 5;
const DIAGONAL: u16 = 7;
/// Вёдер в очереди волны: больше самой дорогой ступени.
const BUCKETS: usize = 8;
/// «Не дойти» в поле пути.
const FAR: u16 = u16::MAX;

/// Стена или мебель сверху: повёрнутый прямоугольник в мире (X, Z).
#[derive(Clone, Copy, Debug)]
struct Footprint {
    center: Vec2,
    half: Vec2,
    /// Ось X прямоугольника в мире (единичная).
    axis: Vec2,
    /// Мешает ходить (есть на высоте ног и тела).
    walk: bool,
    /// Закрывает вид (есть на высоте глаз).
    sight: bool,
}

/// Что в доме мешает ходить, по номеру дома в плане. Считается один раз на
/// дом (дома не меняются).
#[derive(Resource, Default)]
pub struct HouseFootprints(HashMap<u32, Arc<[Footprint]>>);

/// Поля вокруг игроков.
#[derive(Resource, Default)]
pub struct NavFields(pub HashMap<Entity, NavField>);

/// За какими игроками сейчас идут зомби (пишет мозг): только им нужно поле
/// пути.
#[derive(Resource, Default)]
pub struct Chased(pub HashSet<Entity>);

/// Поле вокруг одного игрока.
pub struct NavField {
    /// Угол клетки (0, 0) в мире (X, Z).
    origin: Vec2,
    blocked: Vec<bool>,
    /// Клетки, сквозь которые не видно.
    opaque: Vec<bool>,
    /// Поле пути: шагов до игрока (цена, см. [`STRAIGHT`]). `None` = не
    /// строили (за игроком никто не идёт).
    dist: Option<Vec<u16>>,
}

impl NavField {
    fn index(x: usize, z: usize) -> usize {
        z * SIZE + x
    }

    /// Клетка точки (X, Z), если внутри поля.
    fn cell(&self, p: Vec2) -> Option<(usize, usize)> {
        let c = ((p - self.origin) / NAV_CELL).floor();
        (c.x >= 0.0 && c.y >= 0.0 && (c.x as usize) < SIZE && (c.y as usize) < SIZE)
            .then_some((c.x as usize, c.y as usize))
    }

    fn center(&self, x: usize, z: usize) -> Vec2 {
        self.origin + (Vec2::new(x as f32, z as f32) + 0.5) * NAV_CELL
    }

    fn is_blocked(&self, x: usize, z: usize) -> bool {
        self.blocked[Self::index(x, z)]
    }

    /// Поле вокруг `center` по стенам `houses`. `with_path`: строить и поле
    /// пути до `center`.
    fn build(center: Vec2, houses: &[Arc<[Footprint]>], with_path: bool) -> Self {
        let origin = center - Vec2::splat(FIELD_HALF);
        let mut field = Self {
            origin,
            blocked: vec![false; SIZE * SIZE],
            opaque: vec![false; SIZE * SIZE],
            dist: None,
        };
        for f in houses.iter().flat_map(|h| h.iter()) {
            field.mark(f);
        }
        if with_path {
            field.dist = Some(field.flood(center));
        }
        field
    }

    /// Занять клетки, центр которых внутри прямоугольника (раздутого).
    fn mark(&mut self, f: &Footprint) {
        let side = Vec2::new(-f.axis.y, f.axis.x);
        let half = f.half + INFLATE;
        let reach = Vec2::new(
            (f.axis.x * half.x).abs() + (side.x * half.y).abs(),
            (f.axis.y * half.x).abs() + (side.y * half.y).abs(),
        );
        let lo = ((f.center - reach - self.origin) / NAV_CELL).floor().max(Vec2::ZERO);
        let hi = ((f.center + reach - self.origin) / NAV_CELL).ceil().min(Vec2::splat(SIZE as f32));
        for z in lo.y as usize..hi.y as usize {
            for x in lo.x as usize..hi.x as usize {
                let d = self.center(x, z) - f.center;
                if d.dot(f.axis).abs() <= half.x && d.dot(side).abs() <= half.y {
                    let i = Self::index(x, z);
                    self.blocked[i] |= f.walk;
                    self.opaque[i] |= f.sight;
                }
            }
        }
    }

    /// Волна от `target`: цена пути от каждой клетки до него в обход занятых.
    /// По диагонали только если оба соседа по сторонам свободны (не срезать
    /// угол стены).
    fn flood(&self, target: Vec2) -> Vec<u16> {
        let mut dist = vec![FAR; SIZE * SIZE];
        let Some((tx, tz)) = self.cell(target) else {
            return dist;
        };
        // Очередь по ведрам цены (цены маленькие целые, так быстрее кучи).
        let mut buckets: Vec<Vec<u32>> = vec![Vec::new(); BUCKETS];
        dist[Self::index(tx, tz)] = 0;
        buckets[0].push(Self::index(tx, tz) as u32);
        let mut cost = 0usize;
        let mut left = 1usize;
        while left > 0 {
            let slot = cost % BUCKETS;
            while let Some(i) = buckets[slot].pop() {
                left -= 1;
                let i = i as usize;
                if dist[i] as usize != cost {
                    continue;
                }
                let (x, z) = ((i % SIZE) as i32, (i / SIZE) as i32);
                for (dx, dz) in NEIGHBOURS {
                    let (nx, nz) = (x + dx, z + dz);
                    if nx < 0 || nz < 0 || nx >= SIZE as i32 || nz >= SIZE as i32 {
                        continue;
                    }
                    let (nx, nz) = (nx as usize, nz as usize);
                    if self.is_blocked(nx, nz) {
                        continue;
                    }
                    let step = if dx != 0 && dz != 0 {
                        if self.is_blocked(x as usize, nz) || self.is_blocked(nx, z as usize) {
                            continue;
                        }
                        DIAGONAL
                    } else {
                        STRAIGHT
                    };
                    let n = Self::index(nx, nz);
                    let d = cost as u16 + step;
                    if d < dist[n] {
                        dist[n] = d;
                        buckets[d as usize % BUCKETS].push(n as u32);
                        left += 1;
                    }
                }
            }
            cost += 1;
        }
        dist
    }

    /// Не закрыта ли прямая `a`–`b` стеной (окна не закрывают). Клетки самих `a` и `b` не
    /// проверяются (стоящий вплотную к стене всё равно видит). Вне поля
    /// стен не знаем: считаем, что видно.
    pub fn sees(&self, a: Vec2, b: Vec2) -> bool {
        self.line_clear(a, b, &self.opaque)
    }

    /// Можно ли пройти по прямой `a`–`b` (не мешают ни стены, ни подоконники,
    /// ни мебель).
    pub fn walkable(&self, a: Vec2, b: Vec2) -> bool {
        self.line_clear(a, b, &self.blocked)
    }

    /// Прямая `a`–`b` не проходит через занятую в `cells` клетку.
    fn line_clear(&self, a: Vec2, b: Vec2, cells: &[bool]) -> bool {
        let (Some(ca), Some(cb)) = (self.cell(a), self.cell(b)) else {
            return true;
        };
        // Шаги по клеткам вдоль прямой (Амантидес–Ву).
        let d = b - a;
        let (mut x, mut z) = (ca.0 as i32, ca.1 as i32);
        let (step_x, step_z) = (d.x.signum() as i32, d.y.signum() as i32);
        let next = |c: i32, s: i32| (c + (s > 0) as i32) as f32;
        let start = (a - self.origin) / NAV_CELL;
        let mut t_max = Vec2::new(
            if d.x != 0.0 { (next(x, step_x) - start.x) / (d.x / NAV_CELL) } else { f32::INFINITY },
            if d.y != 0.0 { (next(z, step_z) - start.y) / (d.y / NAV_CELL) } else { f32::INFINITY },
        );
        let t_delta = Vec2::new(
            if d.x != 0.0 { (NAV_CELL / d.x).abs() } else { f32::INFINITY },
            if d.y != 0.0 { (NAV_CELL / d.y).abs() } else { f32::INFINITY },
        );
        let steps = ca.0.abs_diff(cb.0) + ca.1.abs_diff(cb.1);
        for _ in 0..steps {
            if t_max.x < t_max.y {
                x += step_x;
                t_max.x += t_delta.x;
            } else {
                z += step_z;
                t_max.y += t_delta.y;
            }
            if x < 0 || z < 0 || x >= SIZE as i32 || z >= SIZE as i32 {
                return true;
            }
            let (ux, uz) = (x as usize, z as usize);
            if (ux, uz) == cb {
                return true;
            }
            if cells[Self::index(ux, uz)] {
                return false;
            }
        }
        true
    }

    /// Куда идти от `from` к игроку в обход стен (единичный вектор). `None`:
    /// поля пути нет, точка вне поля или отсюда до игрока не дойти.
    pub fn way(&self, from: Vec2) -> Option<Vec2> {
        let dist = self.dist.as_ref()?;
        let (mut x, mut z) = self.cell(from)?;
        // Идём вниз по полю и берём самую дальнюю клетку, до которой от
        // `from` прямая не задевает стен (первую берём в любом случае).
        let mut aim = None;
        for _ in 0..LOOK_AHEAD {
            let here = dist[Self::index(x, z)];
            let mut best = (here, x, z);
            for (dx, dz) in NEIGHBOURS {
                let (nx, nz) = (x as i32 + dx, z as i32 + dz);
                if nx < 0 || nz < 0 || nx >= SIZE as i32 || nz >= SIZE as i32 {
                    continue;
                }
                let n = dist[Self::index(nx as usize, nz as usize)];
                if n < best.0 {
                    best = (n, nx as usize, nz as usize);
                }
            }
            if best.0 >= here {
                break;
            }
            (x, z) = (best.1, best.2);
            let point = self.center(x, z);
            if aim.is_none() || self.walkable(from, point) {
                aim = Some(point);
            } else {
                break;
            }
            if best.0 == 0 {
                break;
            }
        }
        (aim? - from).try_normalize()
    }
}

const NEIGHBOURS: [(i32, i32); 8] = [
    (1, 0),
    (-1, 0),
    (0, 1),
    (0, -1),
    (1, 1),
    (1, -1),
    (-1, 1),
    (-1, -1),
];

/// Стены и мебель дома сверху, в мире.
fn footprints(house: &worldgen::plan::PlanHouse, terrain: &shared::terrain::TerrainData) -> Arc<[Footprint]> {
    let tf = house_transform(house);
    house_blocks(house, terrain)
        .iter()
        .filter_map(|b| {
            let (bottom, top) = (b.center.y - b.half.y, b.center.y + b.half.y);
            let (walk, sight) = match b.kind {
                // Подоконник мешает ходить, но не видеть; перемычка над
                // дверью и окном не мешает ни тому, ни другому.
                BlockKind::Wall => (bottom < BODY_TOP && top > LOW_FURNITURE, bottom < EYES && top > EYES),
                BlockKind::Furniture(_) => (bottom < BODY_TOP && top > LOW_FURNITURE, false),
                _ => (false, false),
            };
            if !walk && !sight {
                return None;
            }
            let rotation = tf.rotation * b.rotation;
            let axis = (rotation * Vec3::X).xz().normalize_or(Vec2::X);
            Some(Footprint {
                center: (tf.transform_point(b.center)).xz(),
                half: Vec2::new(b.half.x, b.half.z),
                axis,
                walk,
                sight,
            })
        })
        .collect()
}

/// Строит поля вокруг игроков (по очереди, раз в [`REBUILD_EVERY`] тиков;
/// сразу, если поля нет или за игроком пошли, а поля пути ещё нет).
#[allow(clippy::type_complexity)]
pub fn build_fields(
    mut tick: Local<u32>,
    terrain: Option<Res<Terrain>>,
    plan: Option<Res<Plan>>,
    houses: Res<HouseBodies>,
    chased: Res<Chased>,
    mut cache: ResMut<HouseFootprints>,
    mut fields: ResMut<NavFields>,
    players: Query<(Entity, &SimPosition, &PlayerHealth), (With<Player>, Without<Seated>)>,
) {
    *tick = tick.wrapping_add(1);
    let (Some(terrain), Some(plan), Some(grid)) = (terrain.as_deref(), plan.as_deref(), houses.grid())
    else {
        return;
    };
    let alive: HashSet<Entity> = players.iter().filter(|(_, _, h)| !h.is_dead()).map(|(e, _, _)| e).collect();
    fields.0.retain(|e, _| alive.contains(e));
    let mut near = HashSet::new();
    for (i, (entity, position, _)) in players.iter().enumerate() {
        if !alive.contains(&entity) {
            continue;
        }
        let with_path = chased.0.contains(&entity);
        let due = match fields.0.get(&entity) {
            None => true,
            Some(f) => (with_path && f.dist.is_none()) || (*tick + i as u32) % REBUILD_EVERY == 0,
        };
        if !due {
            continue;
        }
        let center = position.0.xz();
        near.clear();
        grid.near(center.x, center.y, FIELD_HALF * 1.5, &mut near);
        let list: Vec<Arc<[Footprint]>> = near
            .iter()
            .map(|&id| {
                cache
                    .0
                    .entry(id)
                    .or_insert_with(|| footprints(&plan.houses[id as usize], terrain))
                    .clone()
            })
            .collect();
        fields.0.insert(entity, NavField::build(center, &list, with_path));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Стена поперёк от (-5, 2) до (5, 2), толщина 0,2.
    fn wall(center: Vec2, half: Vec2) -> Footprint {
        Footprint { center, half, axis: Vec2::X, walk: true, sight: true }
    }

    fn field_with(walls: &[Footprint], player: Vec2) -> NavField {
        let houses: Vec<Arc<[Footprint]>> = vec![walls.to_vec().into()];
        NavField::build(player, &houses, true)
    }

    #[test]
    fn wall_blocks_sight() {
        let f = field_with(&[wall(Vec2::new(0.0, 2.0), Vec2::new(5.0, 0.1))], Vec2::ZERO);
        assert!(!f.sees(Vec2::new(0.0, 6.0), Vec2::ZERO), "видит сквозь стену");
        assert!(f.sees(Vec2::new(20.0, 4.0), Vec2::ZERO), "не видит мимо стены");
        assert!(f.sees(Vec2::new(0.0, -6.0), Vec2::ZERO));
    }

    #[test]
    fn goes_around_wall() {
        let player = Vec2::ZERO;
        let f = field_with(&[wall(Vec2::new(0.0, 2.0), Vec2::new(5.0, 0.1))], player);
        // Зомби за стеной: идёт вбок, к краю стены, а не прямо в неё.
        let mut p = Vec2::new(1.0, 6.0);
        for _ in 0..400 {
            let dir = f.way(p).expect("нет пути");
            p += dir * 0.1;
            assert!(!(p.x.abs() <= 5.0 && (p.y - 2.0).abs() <= 0.1), "прошёл сквозь стену в {p}");
            if p.distance(player) < 0.5 {
                return;
            }
        }
        panic!("не дошёл: {p}");
    }

    #[test]
    fn walks_through_door() {
        // Комната 6×6 вокруг игрока, дверь 1 м в южной стене.
        let walls = [
            wall(Vec2::new(0.0, 3.0), Vec2::new(3.1, 0.1)),
            Footprint { center: Vec2::new(3.0, 0.0), half: Vec2::new(3.1, 0.1), axis: Vec2::Y, walk: true, sight: true },
            Footprint { center: Vec2::new(-3.0, 0.0), half: Vec2::new(3.1, 0.1), axis: Vec2::Y, walk: true, sight: true },
            wall(Vec2::new(-1.75, -3.0), Vec2::new(1.25, 0.1)),
            wall(Vec2::new(1.75, -3.0), Vec2::new(1.25, 0.1)),
        ];
        let f = field_with(&walls, Vec2::ZERO);
        let mut p = Vec2::new(0.0, 8.0);
        for _ in 0..600 {
            let Some(dir) = f.way(p) else { panic!("нет пути из {p}") };
            p += dir * 0.1;
            if p.distance(Vec2::ZERO) < 0.5 {
                return;
            }
        }
        panic!("не вошёл в дверь: {p}");
    }

    #[test]
    fn closed_room_has_no_way() {
        let walls = [
            wall(Vec2::new(0.0, 3.0), Vec2::new(3.1, 0.1)),
            wall(Vec2::new(0.0, -3.0), Vec2::new(3.1, 0.1)),
            Footprint { center: Vec2::new(3.0, 0.0), half: Vec2::new(3.1, 0.1), axis: Vec2::Y, walk: true, sight: true },
            Footprint { center: Vec2::new(-3.0, 0.0), half: Vec2::new(3.1, 0.1), axis: Vec2::Y, walk: true, sight: true },
        ];
        let f = field_with(&walls, Vec2::ZERO);
        assert!(f.way(Vec2::new(0.0, 8.0)).is_none());
    }

    /// На настоящих домах из плана: снаружи можно дойти до пола внутри дома
    /// (значит, дверь не заложена стеной и мебелью).
    #[test]
    fn houses_have_a_way_in() {
        let (terrain, plan) = worldgen::plan::build_world(42, 4096);
        let (mut open, mut total) = (0, 0);
        for house in plan.houses.iter().take(100) {
            let (cx, cz) = house.center();
            // Игрок снаружи: волна от него должна дойти до пола в доме.
            let outside = Vec2::new(cx, cz) + Vec2::new(house.radius() + 3.0, 0.0);
            let f = NavField::build(outside, &[footprints(house, &terrain)], true);
            let dist = f.dist.as_ref().unwrap();
            let tf = house_transform(house);
            let inside = house_blocks(house, &terrain).iter().any(|b| {
                matches!(b.kind, BlockKind::Floor(_))
                    && f.cell(tf.transform_point(b.center).xz())
                        .is_some_and(|(x, z)| dist[NavField::index(x, z)] < FAR)
            });
            total += 1;
            open += inside as u32;
        }
        assert!(open == total, "войти можно в {open} домов из {total}");
    }

    /// Замер: `cargo test --release -p server --lib nav_cost -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn nav_cost() {
        use std::time::Instant;
        let (terrain, plan) = worldgen::plan::build_world(42, 4096);
        let grid = shared::houses::HouseGrid::new(&plan);
        // Самое застроенное место: дом с наибольшим числом соседей.
        let mut best = (0, Vec2::ZERO);
        for h in plan.houses.iter().step_by(7) {
            let (x, z) = h.center();
            let mut near = HashSet::new();
            grid.near(x, z, FIELD_HALF, &mut near);
            if near.len() > best.0 {
                best = (near.len(), Vec2::new(x, z) + Vec2::new(0.0, 6.0));
            }
        }
        let (count, player) = best;
        let mut near = HashSet::new();
        grid.near(player.x, player.y, FIELD_HALF * 1.5, &mut near);
        let t = Instant::now();
        let houses: Vec<Arc<[Footprint]>> = near.iter().map(|&i| footprints(&plan.houses[i as usize], &terrain)).collect();
        let first = t.elapsed();
        let runs = 50;
        let t = Instant::now();
        let mut field = None;
        for _ in 0..runs {
            field = Some(NavField::build(player, &houses, true));
        }
        let build = t.elapsed() / runs;
        let t = Instant::now();
        for _ in 0..runs {
            std::hint::black_box(NavField::build(player, &houses, false));
        }
        let walls_only = t.elapsed() / runs;
        let field = field.unwrap();
        // 5000 зомби в круге 30 м: каждый смотрит, видит ли, и куда идти.
        let mut rng = shared::zombie::Rng(5);
        let zombies: Vec<Vec2> = (0..5000).map(|_| shared::zombie::random_in_circle(&mut rng, player, 30.0)).collect();
        let t = Instant::now();
        let mut seen = 0;
        let mut ways = 0;
        for &z in &zombies {
            if field.sees(z, player) {
                seen += 1;
            } else if field.way(z).is_some() {
                ways += 1;
            }
        }
        let per_tick = t.elapsed();
        println!(
            "домов рядом {count} (в поле {}), стены домов первый раз {first:?}; поле со путём {build:?}, без пути {walls_only:?}; 5000 зомби за тик {per_tick:?} (видят {seen}, в обход {ways})",
            houses.len()
        );
    }

    /// Целиком, с физикой: игрок в доме, зомби снаружи не напротив двери.
    /// Зомби обходит дом, входит в дверь и бьёт.
    #[test]
    fn zombie_finds_the_door() {
        use bevy::time::TimeUpdateStrategy;
        use shared::physics::WorldPhysicsPlugin;
        use shared::zombie::ZombieBody;

        let (terrain, plan) = worldgen::plan::build_world(42, 4096);
        // Дом, в котором есть пол, до которого дойти снаружи, а с той
        // стороны, где зомби, игрока не видно.
        let mut setup = None;
        'houses: for house in plan.houses.iter().take(40) {
            let (cx, cz) = house.center();
            let tf = house_transform(house);
            let blocks = house_blocks(house, &terrain);
            for angle in [0.0f32, 1.57, 3.14, 4.71] {
                let outside = Vec2::new(cx, cz) + Vec2::from_angle(angle) * (house.radius() + 4.0);
                let f = NavField::build(outside, &[footprints(house, &terrain)], true);
                let dist = f.dist.as_ref().unwrap();
                for b in &blocks {
                    if !matches!(b.kind, BlockKind::Floor(_)) {
                        continue;
                    }
                    let p = tf.transform_point(b.center).xz();
                    let Some((x, z)) = f.cell(p) else { continue };
                    if f.is_blocked(x, z) || dist[NavField::index(x, z)] == FAR || f.sees(outside, p) {
                        continue;
                    }
                    setup = Some((outside, Vec3::new(p.x, house.floor, p.y)));
                    break 'houses;
                }
            }
        }
        let (outside, inside) = setup.expect("нет подходящего дома");

        let terrain = Terrain::new(terrain);
        let y = terrain.height(outside.x, outside.y);
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, shared::tick::plugin, WorldPhysicsPlugin, crate::zombie_brain::ZombieBrainPlugin, crate::player_damage::plugin))
            .insert_resource(Time::<Fixed>::from_hz(shared::TICK_HZ))
            .insert_resource(TimeUpdateStrategy::ManualDuration(shared::TICK_DURATION))
            .insert_resource(Plan::new(plan, &terrain.0))
            .insert_resource(terrain)
            .add_systems(
                FixedUpdate,
                (shared::simulate_characters, shared::crowd::push_bodies)
                    .chain()
                    .in_set(shared::tick::Tick::Move),
            );
        app.finish();
        app.cleanup();
        let player = app
            .world_mut()
            .spawn((Player, SimPosition(inside), PlayerHealth::default()))
            .id();
        app.world_mut().spawn((
            ZombieBody { id: shared::zombie::ZombieId(1), variant: 0 },
            SimPosition(Vec3::new(outside.x, y, outside.y)),
            // Заметил игрока раньше: теперь не видит, но помнит.
            crate::zombie_brain::ZombieMind::chasing(player),
        ));
        for _ in 0..(shared::TICK_HZ as usize * 40) {
            app.update();
            if app.world().get::<PlayerHealth>(player).unwrap().current < 100.0 {
                return;
            }
        }
        let z = app
            .world_mut()
            .query_filtered::<&SimPosition, With<ZombieBody>>()
            .single(app.world())
            .unwrap()
            .0;
        panic!("зомби не дошёл: он в {z}, игрок в {inside}, начал с {outside}");
    }
}
