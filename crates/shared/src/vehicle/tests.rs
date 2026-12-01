use super::*;
use crate::physics::WorldPhysicsPlugin;
use crate::terrain::{TerrainSettings, generate};
use crate::{Player, Presses};
use bevy::time::TimeUpdateStrategy;

fn test_app() -> App {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, WorldPhysicsPlugin, VehiclePlugin))
        .insert_resource(Time::<Fixed>::from_hz(crate::TICK_HZ))
        .insert_resource(TimeUpdateStrategy::ManualDuration(crate::TICK_DURATION))
        .insert_resource(Terrain::new(generate(&TerrainSettings::new(31337, 512))))
        .add_systems(
            FixedUpdate,
            (
                seat_requests.in_set(VehicleSystems::Seats),
                (crate::simulate_characters, crate::crowd::push_bodies)
                    .chain()
                    .after(VehicleSystems::Drive),
            ),
        );
    app.finish();
    app.cleanup();
    app
}

fn ground(app: &App, x: f32, z: f32) -> f32 {
    app.world().resource::<Terrain>().height(x, z)
}

fn spawn_car(app: &mut App, x: f32, z: f32, yaw: f32) -> Entity {
    spawn_kind(app, VehicleKind::CarMedium, x, z, yaw)
}

fn spawn_kind(app: &mut App, kind: VehicleKind, x: f32, z: f32, yaw: f32) -> Entity {
    let y = ground(app, x, z) + kind.spec().ride_height() + 0.1;
    let state = VehicleState::parked(Vec3::new(x, y, z), Quat::from_rotation_y(yaw));
    app.world_mut().spawn((Vehicle::new(kind), state)).id()
}

fn spawn_player(app: &mut App, x: f32, z: f32) -> Entity {
    let y = ground(app, x, z);
    app.world_mut()
        .spawn((
            Player,
            SimPosition(Vec3::new(x, y, z)),
            ActionState(PlayerInput::default()),
            HandledUse::default(),
        ))
        .id()
}

fn state(app: &App, car: Entity) -> VehicleState {
    *app.world().get::<VehicleState>(car).unwrap()
}

fn set_input(app: &mut App, player: Entity, f: impl FnOnce(&mut PlayerInput)) {
    let mut input = app.world_mut().get_mut::<ActionState<PlayerInput>>(player).unwrap();
    f(&mut input.0);
}

fn press_use(app: &mut App, player: Entity) {
    set_input(app, player, |i| i.presses.press_use_vehicle());
    app.update();
}

fn run(app: &mut App, seconds: f32) {
    for _ in 0..(seconds * crate::TICK_HZ as f32) as usize {
        app.update();
    }
}

/// Поставленная машина падает на колёса, встаёт на подвеску ровно,
/// никуда не катится и засыпает.
#[test]
fn parked_car_settles_and_sleeps() {
    let mut app = test_app();
    let car = spawn_car(&mut app, 20.0, 20.0, 0.3);
    run(&mut app, 4.0);
    let s = state(&app, car);
    let floor = ground(&app, s.position.x, s.position.z);
    let clearance = s.position.y - VehicleKind::CarMedium.spec().body.y / 2.0 - floor;
    assert!(clearance > 0.25 && clearance < 0.8, "клиренс {clearance}");
    assert!((s.rotation * Vec3::Y).y > 0.95, "кузов перекошен");
    assert!(s.position.xz().distance(Vec2::new(20.0, 20.0)) < 0.3, "укатилась: {}", s.position);
    assert!(s.asleep, "не уснула: {:?} {:?}", s.linear, s.angular);
    for l in &s.suspension[..4] {
        assert!(*l > 0.2 && *l < SUSPENSION_REST, "подвеска {l}");
    }
}

/// Сесть за руль, разогнаться, повернуть вправо, затормозить, выйти.
#[test]
fn drive_turn_brake_and_exit() {
    let mut app = test_app();
    let car = spawn_car(&mut app, 0.0, 0.0, 0.0);
    let player = spawn_player(&mut app, -2.0, 0.0);
    run(&mut app, 2.0);
    press_use(&mut app, player);
    app.update();
    let seated = *app.world().get::<Seated>(player).expect("не сел");
    assert_eq!(seated, Seated { vehicle: car, seat: 0 });

    // Газ: за 5 с больше 10 м/с, вперёд (в -Z), колёсами на земле.
    set_input(&mut app, player, |i| i.drive = Vec2::new(0.0, 1.0));
    run(&mut app, 5.0);
    let s = state(&app, car);
    let speed = s.forward_speed();
    assert!(speed > 10.0, "скорость {speed}");
    assert!(s.position.z < -20.0, "уехала не туда: {}", s.position);
    assert!((s.rotation * Vec3::Y).y > 0.8, "перевернулась");

    // Руль вправо: перёд поворачивает к +X.
    let before = s.forward();
    set_input(&mut app, player, |i| i.drive = Vec2::new(1.0, 0.5));
    run(&mut app, 1.5);
    let after = state(&app, car).forward();
    let turned = before.xz().angle_to(after.xz());
    assert!(turned > 0.3, "не повернула вправо: {turned}");

    // Тормоз (назад на ходу) до остановки.
    set_input(&mut app, player, |i| i.drive = Vec2::new(0.0, -1.0));
    let mut ticks = 0;
    while state(&app, car).forward_speed() > 0.5 && ticks < 300 {
        app.update();
        ticks += 1;
    }
    assert!(ticks < 150, "тормозила {ticks} тиков");
    set_input(&mut app, player, |i| i.drive = Vec2::ZERO);
    run(&mut app, 1.0);

    // Выйти: игрок рядом с машиной, не в ней, на земле.
    press_use(&mut app, player);
    app.update();
    assert!(app.world().get::<Seated>(player).is_none(), "не вышел");
    let s = state(&app, car);
    let p = app.world().get::<SimPosition>(player).unwrap().0;
    let d = distance_to_body(VehicleKind::CarMedium.spec(), &s, p + Vec3::Y);
    assert!(d > 0.2 && d < 2.0, "вышел на {d} м от кузова");
    assert!((p.y - ground(&app, p.x, p.z)).abs() < 0.1, "не на земле: {p}");
    // Без водителя стоит на ручнике и засыпает.
    run(&mut app, 3.0);
    let s = state(&app, car);
    assert!(s.asleep, "не уснула: {:?} {:?} {:?}", s.linear, s.angular, s.rotation * Vec3::Y);
}

/// Полный руль на скорости и долгая езда по холмам: машина не
/// переворачивается и не теряет землю под колёсами.
#[test]
fn stays_upright_in_turns_and_on_hills() {
    let mut app = test_app();
    let car = spawn_car(&mut app, 0.0, 0.0, 0.0);
    let player = spawn_player(&mut app, -2.0, 0.0);
    run(&mut app, 1.0);
    press_use(&mut app, player);
    set_input(&mut app, player, |i| i.drive = Vec2::new(0.0, 1.0));
    run(&mut app, 6.0);
    let fast = state(&app, car).forward_speed();
    assert!(fast > 15.0, "скорость {fast}");
    let mut lowest: f32 = 1.0;
    for steer in [1.0, -1.0, 1.0] {
        set_input(&mut app, player, |i| i.drive = Vec2::new(steer, 1.0));
        for _ in 0..90 {
            app.update();
            lowest = lowest.min((state(&app, car).rotation * Vec3::Y).y);
        }
    }
    assert!(lowest > 0.85, "сильный крен: {lowest}");
    // Прямо по холмам 15 с: всё время колёсами вниз, кузов над землёй.
    set_input(&mut app, player, |i| i.drive = Vec2::new(0.0, 1.0));
    for _ in 0..(15.0 * crate::TICK_HZ) as usize {
        app.update();
        let s = state(&app, car);
        assert!((s.rotation * Vec3::Y).y > 0.6, "перевернулась в {}", s.position);
        let floor = ground(&app, s.position.x, s.position.z);
        assert!(s.position.y > floor, "кузов под землёй в {}", s.position);
    }
}

/// Второй садится пассажиром, третий-пятый: мест четыре.
#[test]
fn passengers_take_free_seats() {
    let mut app = test_app();
    let car = spawn_car(&mut app, 0.0, 0.0, 0.0);
    let players: Vec<Entity> = (0..5)
        .map(|i| spawn_player(&mut app, -2.2, -1.5 + i as f32 * 0.7))
        .collect();
    run(&mut app, 1.0);
    let mut seats = Vec::new();
    for &p in &players {
        press_use(&mut app, p);
        app.update();
        seats.push(app.world().get::<Seated>(p).map(|s| (s.vehicle, s.seat)));
    }
    assert_eq!(
        seats,
        vec![Some((car, 0)), Some((car, 1)), Some((car, 2)), Some((car, 3)), None]
    );
    // Пассажир не рулит: машина стоит.
    set_input(&mut app, players[1], |i| i.drive = Vec2::new(0.0, 1.0));
    run(&mut app, 2.0);
    assert!(state(&app, car).linear.length() < 0.2);
}

/// Далеко от машины сесть нельзя.
#[test]
fn cannot_enter_from_far() {
    let mut app = test_app();
    spawn_car(&mut app, 0.0, 0.0, 0.0);
    let player = spawn_player(&mut app, -6.0, 0.0);
    run(&mut app, 1.0);
    press_use(&mut app, player);
    app.update();
    assert!(app.world().get::<Seated>(player).is_none());
}

/// Самое первое значение счётчика только запоминается.
#[test]
fn first_counter_is_remembered() {
    let mut app = test_app();
    spawn_car(&mut app, 0.0, 0.0, 0.0);
    let player = spawn_player(&mut app, -2.0, 0.0);
    let mut presses = Presses::default();
    presses.press_use_vehicle();
    set_input(&mut app, player, |i| i.presses = presses);
    run(&mut app, 0.5);
    assert!(app.world().get::<Seated>(player).is_none());
}

/// Каждый вид машины встаёт на колёса ровно и засыпает, едет вперёд,
/// поворачивает и не переворачивается.
#[test]
fn every_kind_settles_and_drives() {
    for kind in VehicleKind::ALL {
        let spec = kind.spec();
        let mut app = test_app();
        let car = spawn_kind(&mut app, kind, 0.0, 0.0, 0.0);
        run(&mut app, 4.0);
        let s = state(&app, car);
        let floor = ground(&app, s.position.x, s.position.z);
        let lift = s.position.y - floor - spec.ride_height();
        assert!(lift.abs() < 0.25, "{}: стоит не на колёсах, {lift}", spec.id);
        assert!((s.rotation * Vec3::Y).y > 0.95, "{}: кузов перекошен", spec.id);
        assert!(s.asleep, "{}: не уснула", spec.id);
        for (i, l) in s.suspension[..spec.wheel_count()].iter().enumerate() {
            assert!(*l > 0.2 && *l < SUSPENSION_REST, "{}: подвеска {i} {l}", spec.id);
        }

        let player = spawn_player(&mut app, -spec.body.x / 2.0 - 0.8, spec.seat_offset(0).z);
        run(&mut app, 0.5);
        press_use(&mut app, player);
        app.update();
        let seated = app.world().get::<Seated>(player).copied();
        assert_eq!(seated, Some(Seated { vehicle: car, seat: 0 }), "{}: не сел", spec.id);
        set_input(&mut app, player, |i| i.drive = Vec2::new(0.0, 1.0));
        run(&mut app, 6.0);
        let s = state(&app, car);
        let speed = s.forward_speed();
        assert!(speed > spec.max_speed.min(12.0) * 0.5, "{}: скорость {speed}", spec.id);
        let mut lowest: f32 = 1.0;
        for steer in [1.0, -1.0] {
            set_input(&mut app, player, |i| i.drive = Vec2::new(steer, 1.0));
            for _ in 0..60 {
                app.update();
                lowest = lowest.min((state(&app, car).rotation * Vec3::Y).y);
            }
        }
        assert!(lowest > 0.8, "{}: сильный крен {lowest}", spec.id);
    }
}

/// Мотоцикл стоит ровно сам, а в повороте наклоняется внутрь поворота.
#[test]
fn motorbike_balances_and_leans_into_turns() {
    for kind in [VehicleKind::Moped, VehicleKind::Motorbike, VehicleKind::MotorbikeApoco] {
        let spec = kind.spec();
        let mut app = test_app();
        let bike = spawn_kind(&mut app, kind, 0.0, 0.0, 0.0);
        run(&mut app, 3.0);
        assert!((state(&app, bike).rotation * Vec3::Y).y > 0.98, "{}: упал на месте", spec.id);

        let player = spawn_player(&mut app, -1.2, 0.0);
        run(&mut app, 0.5);
        press_use(&mut app, player);
        app.update();
        assert!(app.world().get::<Seated>(player).is_some(), "{}: не сел", spec.id);
        set_input(&mut app, player, |i| i.drive = Vec2::new(0.0, 1.0));
        run(&mut app, 4.0);
        // Руль влево: наклон влево (верх уходит к левому боку, -X машины).
        set_input(&mut app, player, |i| i.drive = Vec2::new(-1.0, 1.0));
        run(&mut app, 1.0);
        let s = state(&app, bike);
        let lean = -(s.rotation * Vec3::NEG_X).y;
        assert!(lean > 0.1, "{}: не наклонился в поворот: {lean}", spec.id);
        assert!((s.rotation * Vec3::Y).y > 0.75, "{}: упал в повороте", spec.id);
        // Отпустил руль: выпрямился.
        set_input(&mut app, player, |i| i.drive = Vec2::new(0.0, 1.0));
        run(&mut app, 2.0);
        assert!((state(&app, bike).rotation * Vec3::Y).y > 0.97, "{}: не выпрямился", spec.id);
    }
}

/// Места: водитель за рулём, все места внутри кузова и не совпадают.
#[test]
fn seats_are_inside_body() {
    for kind in VehicleKind::ALL {
        let spec = kind.spec();
        let h = spec.body / 2.0;
        for seat in 0..spec.seats() as u8 {
            let p = spec.seat_offset(seat);
            assert!(p.x.abs() < h.x && p.y.abs() < h.y && p.z.abs() < h.z, "{}: место {seat} {p}", spec.id);
        }
        if !spec.is_two_wheeler() {
            assert!(spec.seat_offset(0).x < 0.0, "{}: водитель не слева", spec.id);
        }
    }
}
