use super::*;


#[test]
fn local_dir_works() {
    let f = Vec2::new(0.0, -1.0); // смотрит в -Z
    assert_eq!(local_dir(f, Vec2::new(0.0, -1.0)), MoveDir::Forward);
    assert_eq!(local_dir(f, Vec2::new(0.0, 1.0)), MoveDir::Backward);
    assert_eq!(local_dir(f, Vec2::new(1.0, 0.0)), MoveDir::Right);
    assert_eq!(local_dir(f, Vec2::new(-1.0, 0.0)), MoveDir::Left);
}

use crate::physics::WorldPhysicsPlugin;
use crate::terrain::{TerrainSettings, generate};
use bevy::time::TimeUpdateStrategy;

/// Приложение с физикой и рельефом, один `update` = один тик.
fn test_app() -> App {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, WorldPhysicsPlugin))
        .insert_resource(Time::<Fixed>::from_hz(crate::TICK_HZ))
        .insert_resource(TimeUpdateStrategy::ManualDuration(crate::TICK_DURATION))
        .insert_resource(Terrain::new(generate(&TerrainSettings::new(31337, 512))))
        .add_systems(FixedUpdate, simulate_characters);
    // Avian доделывает настройку в `finish`, без `run` его надо вызвать самим.
    app.finish();
    app.cleanup();
    app
}

fn spawn(app: &mut App, x: f32, z: f32, lift: f32, input: PlayerInput) -> Entity {
    let y = app.world().resource::<Terrain>().height(x, z) + lift;
    app.world_mut()
        .spawn((Player, SimPosition(Vec3::new(x, y, z)), ActionState(input)))
        .id()
}

fn ground_under(app: &App, p: Vec3) -> f32 {
    app.world().resource::<Terrain>().height(p.x, p.z)
}

fn pos(app: &App, e: Entity) -> Vec3 {
    app.world().get::<SimPosition>(e).unwrap().0
}

/// Бежит по холмам и всё время стоит на земле.
#[test]
fn runs_on_the_ground() {
    let mut app = test_app();
    let input = PlayerInput {
        move_dir: Vec2::new(0.0, -1.0),
        aim: Some(Vec2::new(0.0, -1.0)),
        ..default()
    };
    let e = spawn(&mut app, 10.0, 100.0, 0.0, input);
    app.update();
    let start = pos(&app, e);
    for tick in 0..300 {
        app.update();
        let p = pos(&app, e);
        let gap = p.y - ground_under(&app, p);
        assert!(gap.abs() < 0.05, "тик {tick}: над землёй {gap} м в {p}");
    }
    let state = app.world().get::<MotionState>(e).unwrap();
    assert_eq!(state.moving, Some((Gait::Run, MoveDir::Forward)));
    assert_eq!(state.air_time, 0.0);
    let p = pos(&app, e);
    assert!(start.z - p.z > 25.0, "пробежал мало: {start} -> {p}");
}

/// Прыжок отрывает тело от земли на высоту, как в анимации, и приземляет.
#[test]
fn jump_leaves_ground_and_lands() {
    let mut app = test_app();
    let e = spawn(&mut app, -20.0, 30.0, 0.0, PlayerInput::default());
    for _ in 0..5 {
        app.update();
    }
    let mut input = PlayerInput::default();
    input.presses.press_action(Action::Jump);
    app.world_mut().get_mut::<ActionState<PlayerInput>>(e).unwrap().0 = input;
    let mut highest = 0.0f32;
    for _ in 0..(2.5 * crate::TICK_HZ) as usize {
        app.update();
        let p = pos(&app, e);
        highest = highest.max(p.y - ground_under(&app, p));
    }
    assert!((0.5..0.65).contains(&highest), "высота прыжка {highest}");
    let p = pos(&app, e);
    assert!((p.y - ground_under(&app, p)).abs() < 0.05, "не приземлился: {p}");
    let state = app.world().get::<MotionState>(e).unwrap();
    assert_eq!(state.air_time, 0.0);
    assert!(state.action.is_none());
}

/// Поставленный над землёй падает и встаёт на землю.
#[test]
fn falls_to_the_ground() {
    let mut app = test_app();
    let e = spawn(&mut app, 50.0, -40.0, 3.0, PlayerInput::default());
    let mut fell = false;
    for _ in 0..60 {
        app.update();
        fell |= app.world().get::<MotionState>(e).unwrap().air_time > 0.3;
    }
    assert!(fell, "не было падения");
    let p = pos(&app, e);
    assert!((p.y - ground_under(&app, p)).abs() < 0.05, "не на земле: {p}");
    assert_eq!(app.world().get::<MotionState>(e).unwrap().air_time, 0.0);
}

/// Один и тот же снимок ввода на многих тиках запускает действие один раз.
#[test]
fn repeated_input_acts_once() {
    let mut app = test_app();
    let e = spawn(&mut app, 0.0, 0.0, 0.0, PlayerInput::default());
    for _ in 0..3 {
        app.update();
    }
    let mut input = PlayerInput::default();
    input.presses.press_action(Action::Wave);
    app.world_mut().get_mut::<ActionState<PlayerInput>>(e).unwrap().0 = input;
    let mut seqs = Vec::new();
    for _ in 0..20 {
        app.update();
        let state = app.world().get::<MotionState>(e).unwrap();
        seqs.push(state.action.map(|a| a.seq));
    }
    assert!(seqs.iter().all(|s| *s == Some(1)), "{seqs:?}");
}

/// Встать во весь рост и лечь можно на склоне.
#[test]
fn stance_changes_on_slope() {
    let mut app = test_app();
    let e = spawn(&mut app, 80.0, 80.0, 0.0, PlayerInput::default());
    for _ in 0..3 {
        app.update();
    }
    let mut input = PlayerInput::default();
    for expected in [Stance::Crouching, Stance::Standing, Stance::Prone, Stance::Standing] {
        match expected {
            Stance::Prone => input.presses.press_prone(),
            Stance::Standing if app.world().get::<MotionState>(e).unwrap().stance == Stance::Prone => {
                input.presses.press_prone()
            }
            _ => input.presses.press_crouch(),
        }
        app.world_mut().get_mut::<ActionState<PlayerInput>>(e).unwrap().0 = input.clone();
        for _ in 0..5 {
            app.update();
        }
        assert_eq!(app.world().get::<MotionState>(e).unwrap().stance, expected);
    }
}

fn spawn_zombie(app: &mut App, x: f32, z: f32, lift: f32) -> Entity {
    let y = app.world().resource::<Terrain>().height(x, z) + lift;
    app.world_mut()
        .spawn((
            crate::zombie::ZombieBody { id: crate::zombie::ZombieId(0), variant: 0 },
            SimPosition(Vec3::new(x, y, z)),
        ))
        .id()
}

/// Самое крутое место (но не круче 40°) на квадрате карты и его уклон.
fn steep_spot(app: &App) -> (Vec2, f32) {
    let terrain = app.world().resource::<Terrain>();
    let mut best = (Vec2::ZERO, 0.0f32);
    for ix in -40..40 {
        for iz in -40..40 {
            let p = Vec2::new(ix as f32 * 5.0 + 0.3, iz as f32 * 5.0 + 0.7);
            let d = 0.5;
            let gx = (terrain.height(p.x + d, p.y) - terrain.height(p.x - d, p.y)) / (2.0 * d);
            let gz = (terrain.height(p.x, p.y + d) - terrain.height(p.x, p.y - d)) / (2.0 * d);
            let angle = Vec2::new(gx, gz).length().atan().to_degrees();
            if angle < 40.0 && angle > best.1 {
                best = (p, angle);
            }
        }
    }
    best
}

/// Зомби ходит тем же кодом, что игрок: поставленный над землёй падает,
/// встаёт на землю и засыпает.
#[test]
fn zombie_falls_and_sleeps() {
    let mut app = test_app();
    let e = spawn_zombie(&mut app, 50.0, -40.0, 3.0);
    let mut fell = false;
    for _ in 0..60 {
        app.update();
        fell |= app.world().get::<MotionState>(e).unwrap().air_time > 0.3;
    }
    assert!(fell, "не было падения");
    let p = pos(&app, e);
    assert!((p.y - ground_under(&app, p)).abs() < 0.05, "не на земле: {p}");
    assert!(app.world().get::<Rest>(e).unwrap().asleep, "не уснул");
    assert_eq!(app.world().get::<Velocity>(e).unwrap().0, Vec3::ZERO);
}

/// Зомби на склоне стоит на месте и не съезжает.
#[test]
fn zombie_stands_on_slope() {
    let mut app = test_app();
    let (spot, angle) = steep_spot(&app);
    assert!(angle > 5.0, "на карте нет склона: {angle}°");
    let e = spawn_zombie(&mut app, spot.x, spot.y, 0.0);
    app.update();
    let start = pos(&app, e);
    for _ in 0..90 {
        app.update();
    }
    let p = pos(&app, e);
    assert!(p.xz().distance(start.xz()) < 0.05, "съехал на склоне {angle}°: {start} -> {p}");
    assert!((p.y - ground_under(&app, p)).abs() < 0.05, "не на земле: {p}");
    assert!(app.world().get::<Rest>(e).unwrap().asleep, "не уснул");
}

/// Уснувший зомби просыпается от ввода и идёт, как игрок.
#[test]
fn zombie_wakes_on_input() {
    let mut app = test_app();
    let e = spawn_zombie(&mut app, 10.0, 100.0, 0.0);
    for _ in 0..10 {
        app.update();
    }
    assert!(app.world().get::<Rest>(e).unwrap().asleep);
    let start = pos(&app, e);
    app.world_mut().get_mut::<BotInput>(e).unwrap().0 = PlayerInput {
        move_dir: Vec2::new(0.0, -1.0),
        aim: Some(Vec2::new(0.0, -1.0)),
        ..default()
    };
    for _ in 0..60 {
        app.update();
        let p = pos(&app, e);
        assert!((p.y - ground_under(&app, p)).abs() < 0.05, "над землёй: {p}");
    }
    assert!(!app.world().get::<Rest>(e).unwrap().asleep);
    let state = app.world().get::<MotionState>(e).unwrap();
    assert_eq!(state.moving, Some((Gait::Run, MoveDir::Forward)));
    assert!(start.z - pos(&app, e).z > 4.0, "прошёл мало");
}

/// Пока зомби бежит, по сети уходит, что он бежит и с какой скоростью;
/// встал, уходит, что стоит.
#[test]
fn zombie_state_follows_body() {
    use crate::zombie_net::ZombieState;
    let mut app = test_app();
    let e = spawn_zombie(&mut app, 10.0, 100.0, 0.0);
    let state_of = |app: &App| {
        let w = app.world();
        ZombieState::from_body(
            w.get::<SimPosition>(e).unwrap().0,
            w.get::<Facing>(e).unwrap().0,
            w.get::<MotionState>(e).unwrap(),
            3,
        )
    };
    for _ in 0..5 {
        app.update();
    }
    app.world_mut().get_mut::<BotInput>(e).unwrap().0 = PlayerInput {
        move_dir: Vec2::new(0.0, -1.0),
        aim: Some(Vec2::new(0.0, -1.0)),
        ..default()
    };
    for _ in 0..30 {
        app.update();
    }
    let z = state_of(&app);
    assert_eq!(z.gait(), Some(Gait::Run));
    assert!(!z.airborne());
    assert!((z.speed() - 3.6).abs() < 0.2, "скорость {}", z.speed());
    assert!(z.position().distance(pos(&app, e)) < 0.03);

    app.world_mut().get_mut::<BotInput>(e).unwrap().0 = PlayerInput::default();
    for _ in 0..30 {
        app.update();
    }
    let z = state_of(&app);
    assert_eq!(z.gait(), None);
    assert!(z.speed() < 0.1, "скорость {}", z.speed());
}

/// Зомби бежит на `obstacle` (поставлен поперёк пути на z = -6) из
/// (x, 0): возвращает, где он был за все тики.
fn run_into(app: &mut App, x: f32, obstacle: impl Bundle) -> Vec<Vec3> {
    app.world_mut().spawn(obstacle);
    let e = spawn_zombie(app, x, 0.0, 0.0);
    app.world_mut().get_mut::<BotInput>(e).unwrap().0 = PlayerInput {
        move_dir: Vec2::new(0.0, -1.0),
        aim: Some(Vec2::new(0.0, -1.0)),
        ..default()
    };
    (0..90)
        .map(|_| {
            app.update();
            pos(app, e)
        })
        .collect()
}

/// Неподвижная преграда мира с центром на земле в (x, z).
fn world_body(app: &App, x: f32, z: f32, lift: f32, collider: Collider, body: RigidBody) -> impl Bundle {
    let y = app.world().resource::<Terrain>().height(x, z) + lift;
    let layers = if body == RigidBody::Dynamic {
        crate::layers::dynamic_layers()
    } else {
        crate::layers::world_layers()
    };
    (body, collider, layers, Transform::from_xyz(x, y, z))
}

/// По голой земле зомби идёт дешёвым шагом, но стену не проходит.
#[test]
fn zombie_stops_at_wall() {
    let mut app = test_app();
    let wall = world_body(&app, 0.0, -6.0, 1.0, Collider::cuboid(6.0, 4.0, 0.2), RigidBody::Static);
    let path = run_into(&mut app, 0.0, wall);
    for p in &path {
        assert!(p.z > -6.0 + 0.1 + BODY_RADIUS - 0.05, "прошёл сквозь стену: {p}");
    }
    assert!(path.last().unwrap().z < -5.0, "не дошёл до стены: {}", path.last().unwrap());
}

/// Ствол дерева на пути: сквозь него не проходит (обходит боком или упирается).
#[test]
fn zombie_does_not_pass_through_trunk() {
    let mut app = test_app();
    let trunk = world_body(&app, 0.0, -6.0, 1.0, Collider::cylinder(0.25, 4.0), RigidBody::Static);
    let path = run_into(&mut app, 0.05, trunk);
    for p in &path {
        let d = p.xz().distance(Vec2::new(0.0, -6.0));
        assert!(d > 0.25 + BODY_RADIUS - 0.05, "в стволе: {p}, {d} м от оси");
    }
}

/// Машина (тело, которое двигает физика) на пути: сквозь неё не проходит.
#[test]
fn zombie_does_not_pass_through_car() {
    let mut app = test_app();
    let car = world_body(&app, 0.0, -6.0, 0.9, Collider::cuboid(4.0, 1.4, 2.0), RigidBody::Dynamic);
    let path = run_into(&mut app, 0.0, car);
    for p in &path {
        assert!(p.z > -7.0 + BODY_RADIUS - 0.05, "прошёл сквозь машину: {p}");
    }
}

/// Зомби не заходит в глубокую воду, а до неё идёт дешёвым шагом.
#[test]
fn zombie_stops_at_deep_water() {
    use crate::water::water_at;
    use worldgen::terrain::GRID_STEP;
    let mut app = test_app();
    let terrain = app.world().resource::<Terrain>().clone();
    // Озеро к югу от z = -20: уровень на 1,5 м выше земли у берега.
    let n = terrain.points as i64;
    let origin = -((terrain.points - 1) as f32) * GRID_STEP / 2.0;
    let cells = (0..n * n)
        .filter(|i| {
            let (x, z) = (origin + (i % n) as f32 * GRID_STEP, origin + (i / n) as f32 * GRID_STEP);
            x.abs() <= 40.0 && z <= -24.0
        })
        .map(|i| i as u32)
        .collect();
    let level = terrain.height(0.0, -24.0) + 1.5;
    let plan = crate::terrain::Plan::new(
        worldgen::plan::WorldPlan {
            lakes: vec![worldgen::plan::LakeWater { level, cells }],
            ..default()
        },
        &terrain,
    );
    app.insert_resource(plan.clone());
    let e = spawn_zombie(&mut app, 0.0, 0.0, 0.0);
    app.world_mut().get_mut::<BotInput>(e).unwrap().0 = PlayerInput {
        move_dir: Vec2::new(0.0, -1.0),
        aim: Some(Vec2::new(0.0, -1.0)),
        ..default()
    };
    let mut reached_shore = false;
    for _ in 0..(12.0 * crate::TICK_HZ) as usize {
        app.update();
        let p = pos(&app, e);
        let depth = water_at(&terrain, &plan, p.x, p.z).map_or(0.0, |w| w.depth);
        assert!(depth <= ZOMBIE_MAX_DEPTH + 0.05, "зашёл в воду: {p}, глубина {depth}");
        reached_shore |= water_at(&terrain, &plan, p.x, p.z - 0.5).is_some();
    }
    assert!(reached_shore, "не дошёл до воды: {}", pos(&app, e));
}
