//! Толкание тел: персонажи (игроки и зомби) не проходят друг сквозь друга.
//!
//! После шага движения ([`crate::simulate_characters`]) тела, которые залезли
//! друг в друга, раздвигаются: каждое на половину пересечения. Так игрок
//! может расталкивать толпу, но не пройти сквозь неё: каждый зомби, которого
//! он толкнул, упирается в соседей. Раздвигание идёт тем же MoveAndSlide, что
//! и движение, поэтому толпа не выдавит никого сквозь стену.
//!
//! Соседей ищем по сетке клеток в 1 м: каждое тело смотрит только свою и
//! соседние клетки.
//!
//! У клиента считается только свой персонаж. Он упирается в зомби и чужих
//! игроков там, где они нарисованы ([`Obstacle`]), но сдвинуть их не может:
//! их двигает сервер, а сервер толкает всех по-настоящему и при расхождении
//! поправляет.
//!
//! Сидящие в машине ([`Seated`]) в толкании не участвуют.

use avian3d::prelude::*;
use bevy::ecs::entity::EntityHashMap;
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use bevy::tasks::{ComputeTaskPool, ParallelSlice};
use lightyear::prelude::Interpolated;

use crate::movement::{
    BODY_RADIUS, CROUCHING_HEIGHT, Character, Facing, MotionState, Rest, STANDING_HEIGHT,
    SimPosition, Stance, Velocity, body_filter, body_shape, BotInput, MoveSet,
};
use crate::seat::Seated;

/// Толкание сразу после шага движения.
pub fn plugin(app: &mut App) {
    app.add_systems(
        FixedUpdate,
        push_bodies.in_set(MoveSet::Step).after(crate::movement::simulate_characters),
    );
}

/// Нарисованное у клиента тело, в которое свой персонаж упирается: копия
/// тела, которым правит сервер (зомби). Место = `Transform`, высота как у
/// стоящего.
#[derive(Component, Default, Debug, Clone, Copy)]
pub struct Obstacle;

/// Ближе этого центры двух тел быть не могут, м.
pub const BODY_GAP: f32 = 2.0 * BODY_RADIUS;
/// Больше этого за один тик тело не сдвигается, м (если в толпе его зажали
/// со всех сторон, сдвиги складываются).
const MAX_PUSH: f32 = 0.25;
/// Сторона клетки сетки, м.
const CELL: f32 = 1.0;
/// Высота тела лёжа, м.
const PRONE_HEIGHT: f32 = 0.5;

fn height(stance: Stance) -> f32 {
    match stance {
        Stance::Standing => STANDING_HEIGHT,
        Stance::Crouching => CROUCHING_HEIGHT,
        Stance::Prone => PRONE_HEIGHT,
    }
}

fn cell_of(p: Vec3) -> IVec2 {
    IVec2::new((p.x / CELL).floor() as i32, (p.z / CELL).floor() as i32)
}

/// Тело в толпе: где стоит (ступни) и какой высоты.
#[derive(Clone, Copy)]
struct Body {
    feet: Vec3,
    height: f32,
    /// Двигаем ли его здесь (или только упираемся).
    movable: bool,
    /// Спит (стоит и никого не трогает сам).
    asleep: bool,
}

pub fn push_bodies(
    time: Res<Time>,
    move_and_slide: MoveAndSlide,
    mut characters: Query<
        (Entity, &mut SimPosition, &MotionState, &Facing, &mut Velocity, Option<&mut Rest>),
        (With<Character>, Without<Interpolated>, Without<Seated>),
    >,
    interpolated: Query<
        (&SimPosition, &MotionState),
        (With<Character>, With<Interpolated>, Without<Seated>),
    >,
    obstacles: Query<&Transform, (With<Obstacle>, Without<Character>)>,
    bots: Query<(), (With<Character>, With<BotInput>, Without<Interpolated>)>,
) {
    let dt = time.delta_secs();
    if dt <= 0.0 {
        return;
    }
    // Номер тела в списке для каждого двигаемого персонажа.
    let mut index: EntityHashMap<usize> = EntityHashMap::default();
    let mut bodies: Vec<Body> = characters
        .iter()
        .enumerate()
        .map(|(i, (entity, p, state, _, _, rest))| {
            index.insert(entity, i);
            Body {
            feet: p.0,
            height: height(state.stance),
            movable: true,
            asleep: rest.is_some_and(|r| r.asleep && !r.fresh),
            }
        })
        .collect();
    let movers = bodies.len();
    if movers == 0 {
        return;
    }
    // Чужие игроки у клиента: упираемся в них.
    bodies.extend(interpolated.iter().map(|(p, state)| Body {
        feet: p.0,
        height: height(state.stance),
        movable: false,
        asleep: false,
    }));
    // Нарисованные тела. Берём, только если настоящих тел, которыми правит
    // сервер, в этом процессе нет (у клиента сетевой игры). У хозяина своей
    // игры они есть, и нарисованные копии лишние.
    let real_bots = !bots.is_empty();
    bodies.extend(
        obstacles
            .iter()
            .filter(|_| !real_bots)
            .map(|t| Body {
                feet: t.translation,
                height: STANDING_HEIGHT,
                movable: false,
                asleep: false,
            }),
    );
    if bodies.len() < 2 {
        return;
    }

    let mut grid: HashMap<IVec2, Vec<usize>> = HashMap::default();
    for (i, body) in bodies.iter().enumerate() {
        grid.entry(cell_of(body.feet)).or_default().push(i);
    }

    // Сдвиг каждого двигаемого тела. Спящие друг в друга не залезают (их
    // уже развели, пока они не уснули), поэтому пары считаем от неспящих:
    // неспящий сдвигает себя, а спящего соседа будит и сдвигает сам.
    //
    // Тела считаются кусками по всем ядрам. Своё тело кусок сдвигает сразу,
    // а сдвиги спящих соседей откладывает списком и складывает потом по
    // порядку, как будто тела считались одно за другим: так сумма та же
    // до последнего бита.
    let pool = ComputeTaskPool::get();
    let chunk = movers.div_ceil(pool.thread_num().max(1) * 4).max(64);
    let parts = (&bodies[..movers]).par_chunk_map(pool, chunk, |part, slice| {
        let first = part * chunk;
        let mut own = vec![Vec2::ZERO; slice.len()];
        let mut sleepers: Vec<(usize, Vec2)> = Vec::new();
        for (k, a) in slice.iter().enumerate() {
            let i = first + k;
            if a.asleep {
                continue;
            }
            let home = cell_of(a.feet);
            for dz in -1..=1 {
                for dx in -1..=1 {
                    let Some(cell) = grid.get(&(home + IVec2::new(dx, dz))) else {
                        continue;
                    };
                    for &j in cell {
                        if j == i {
                            continue;
                        }
                        let b = bodies[j];
                        // По высоте не пересекаются (один над другим).
                        if a.feet.y >= b.feet.y + b.height || b.feet.y >= a.feet.y + a.height {
                            continue;
                        }
                        let d = a.feet.xz() - b.feet.xz();
                        let dist = d.length();
                        if dist >= BODY_GAP {
                            continue;
                        }
                        // Стоят в одной точке: расходимся в разные стороны по
                        // номеру, одинаково при каждом пересчёте.
                        let dir = if dist > 1e-4 {
                            d / dist
                        } else {
                            let k = if i < j { 1.0 } else { -1.0 };
                            Vec2::from_angle((i.min(j) as f32) * 2.399) * k
                        };
                        let share = if b.movable { 0.5 } else { 1.0 };
                        own[k] += dir * (BODY_GAP - dist) * share;
                        if b.movable && b.asleep {
                            sleepers.push((j, -dir * (BODY_GAP - dist) * 0.5));
                        }
                    }
                }
            }
        }
        (own, sleepers)
    });
    let mut pushes = Vec::with_capacity(movers);
    for (own, _) in &parts {
        pushes.extend_from_slice(own);
    }
    // Спящих сосед только толкает, сам спящий себе ничего не прибавляет.
    for (_, sleepers) in &parts {
        for &(j, push) in sleepers {
            pushes[j] += push;
        }
    }

    let config = MoveAndSlideConfig::default();
    let filter = body_filter();
    // Сдвигаем тоже по всем ядрам: каждое тело трогает только себя.
    characters.par_iter_mut().for_each(|(entity, mut position, state, facing, mut velocity, rest)| {
        let push = pushes[index[&entity]].clamp_length_max(MAX_PUSH);
        let pushed = push.length_squared() >= 1e-8;
        if let Some(mut rest) = rest {
            if rest.fresh {
                rest.fresh = false;
            }
            // Тело сдвинули: зомби просыпается и в следующий тик встанет как надо.
            if pushed && rest.asleep {
                rest.asleep = false;
            }
        }
        if !pushed {
            return;
        }
        let (shape, offset, rotation) =
            body_shape(state.stance, state.action.map(|a| a.action), facing.0, state.ground_up);
        let out = move_and_slide.move_and_slide(
            &shape,
            position.0 + offset,
            rotation,
            Vec3::new(push.x, 0.0, push.y) / dt,
            time.delta(),
            &config,
            &filter,
            |_| MoveAndSlideHitResponse::Accept,
        );
        let moved = out.position - offset;
        position.0 = Vec3::new(moved.x, position.0.y, moved.z);
        // Скорость в сторону толкнувшего гасим, чтобы не лезть в него снова.
        let into = Vec3::new(-push.x, 0.0, -push.y).normalize_or_zero();
        let along = velocity.0.dot(into);
        if along > 0.0 {
            velocity.0 -= into * along;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::PlayerInput;
    use crate::zombie::{Zombie, ZombieBody};
    use crate::movement::{Player, simulate_characters};
    use crate::physics::WorldPhysicsPlugin;
    use crate::terrain::{Terrain, TerrainSettings, generate};
    use bevy::time::TimeUpdateStrategy;
    use lightyear::prelude::input::native::ActionState;

    fn test_app() -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, WorldPhysicsPlugin))
            .insert_resource(Time::<Fixed>::from_hz(crate::TICK_HZ))
            .insert_resource(TimeUpdateStrategy::ManualDuration(crate::TICK_DURATION))
            .insert_resource(Terrain::new(generate(&TerrainSettings::new(31337, 512))))
            .add_systems(FixedUpdate, (simulate_characters, push_bodies).chain());
        app.finish();
        app.cleanup();
        app
    }

    fn ground(app: &App, x: f32, z: f32) -> Vec3 {
        Vec3::new(x, app.world().resource::<Terrain>().height(x, z), z)
    }

    fn zombie(app: &mut App, x: f32, z: f32) -> Entity {
        let p = ground(app, x, z);
        app.world_mut()
            .spawn((ZombieBody { id: crate::zombie::ZombieId(0), variant: 0 }, SimPosition(p)))
            .id()
    }

    fn runner(app: &mut App, x: f32, z: f32) -> Entity {
        let p = ground(app, x, z);
        let input = PlayerInput {
            move_dir: Vec2::new(0.0, -1.0),
            aim: Some(Vec2::new(0.0, -1.0)),
            ..default()
        };
        app.world_mut()
            .spawn((Player, SimPosition(p), ActionState(input)))
            .id()
    }

    fn pos(app: &App, e: Entity) -> Vec3 {
        app.world().get::<SimPosition>(e).unwrap().0
    }

    /// Два зомби, поставленные друг в друга, расходятся, встают на землю и
    /// засыпают.
    #[test]
    fn overlapping_zombies_separate() {
        let mut app = test_app();
        let a = zombie(&mut app, 20.0, 20.0);
        let b = zombie(&mut app, 20.2, 20.1);
        let c = zombie(&mut app, 20.0, 20.0);
        for _ in 0..60 {
            app.update();
        }
        for (x, y) in [(a, b), (a, c), (b, c)] {
            let d = pos(&app, x).xz().distance(pos(&app, y).xz());
            assert!(d > BODY_GAP - 0.01, "стоят друг в друге: {d}");
        }
        for e in [a, b, c] {
            let p = pos(&app, e);
            assert!((p.y - ground(&app, p.x, p.z).y).abs() < 0.05, "не на земле: {p}");
            assert!(app.world().get::<Rest>(e).unwrap().asleep, "не уснул");
        }
    }

    /// Игрок бежит в толпу: сквозь зомби не проходит, толпу расталкивает и
    /// идёт медленнее, чем по пустому месту.
    #[test]
    fn player_cannot_walk_through_crowd() {
        let mut app = test_app();
        let player = runner(&mut app, 0.0, 0.0);
        let mut crowd = Vec::new();
        for row in 0..10 {
            for col in -5..=5 {
                crowd.push(zombie(&mut app, col as f32 * 0.62, -2.0 - row as f32 * 0.62));
            }
        }
        let ticks = (3.0 * crate::TICK_HZ) as usize;
        for tick in 0..ticks {
            app.update();
            let p = pos(&app, player);
            for z in &crowd {
                let d = p.xz().distance(pos(&app, *z).xz());
                assert!(d > BODY_GAP - 0.15, "тик {tick}: игрок в зомби, {d} м");
            }
        }
        let run = -pos(&app, player).z;
        let free = 3.6 * 3.0;
        assert!(run < 0.7 * free, "прошёл толпу как пустое место: {run} м");
        println!("в толпе за 3 с: {run:.1} м");
    }

    /// У клиента настоящих тел зомби нет: свой игрок упирается в нарисованного
    /// зомби, а сам зомби не двигается (его двигает сервер).
    #[test]
    fn client_player_bumps_into_shown_zombie() {
        let mut app = test_app();
        let player = runner(&mut app, 0.0, 0.0);
        let shown = ground(&app, 0.0, -2.0);
        let z = app
            .world_mut()
            .spawn((
                Zombie::standing(shown, 0.0, 0),
                Obstacle,
                Transform::from_translation(shown),
            ))
            .id();
        for _ in 0..60 {
            app.update();
            let p = pos(&app, player);
            assert!(p.xz().distance(shown.xz()) > BODY_GAP - 0.1, "прошёл сквозь: {p}");
        }
        assert_eq!(app.world().get::<Transform>(z).unwrap().translation, shown);
    }
}
