//! Сервер: топливо, поломки и наезд машин на зомби (числа в
//! `shared::vehicle::wear`).
//!
//! - [`ram_zombies`]: зомби, в которого въехал кузов, на скорости получает
//!   урон (или погибает), а машина теряет скорость и прочность. Медленно
//!   машина зомби только отодвигает, сквозь него не проезжает.
//! - [`wear_vehicles`]: расход топлива по пройденному пути, урон от ударов.
//! - [`service_vehicles`]: канистра или ремнабор в руках + E у машины.

use avian3d::prelude::*;
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use lightyear::prelude::input::native::ActionState;
use shared::inventory::{Inventory, ItemCatalog};
use shared::movement::{
    BODY_RADIUS, MotionState, Rest, STANDING_HEIGHT, SimPosition, Velocity, body_filter, body_shape,
};
use shared::seat::Seated;
use shared::vehicle::wear::{self, JERRYCAN_KEY, REPAIR_KIT_KEY};
use shared::vehicle::{
    ENTER_DISTANCE, HandledUse, Vehicle, VehicleState, VehicleSystems, VehicleWear, distance_to_body,
};
use shared::zombie::ZombieBody;
use shared::{Facing, Player, PlayerInput};

use crate::zombie_damage::DamageZombie;
use shared::tick::Tick;

pub struct VehicleWearPlugin;

impl Plugin for VehicleWearPlugin {
    fn build(&self, app: &mut App) {
        app.add_observer(add_wear).add_systems(
            FixedUpdate,
            (
                service_vehicles.in_set(Tick::Input).before(VehicleSystems::Seats),
                (wear_vehicles, ram_zombies)
                    .chain()
                    .in_set(Tick::Move)
                    .after(VehicleSystems::Drive)
                    .before(shared::MoveSet::Prepare),
            ),
        );
    }
}

/// Новая машина: полный бак и целая, если тот, кто её поставил, не решил иначе.
fn add_wear(trigger: On<Add<Vehicle>>, vehicles: Query<&Vehicle>, mut commands: Commands) {
    if let Ok(vehicle) = vehicles.get(trigger.entity) {
        commands
            .entity(trigger.entity)
            .try_insert_if_new(VehicleWear::full(vehicle.spec()));
    }
}

/// Скорость и место машины на прошлом тике (для ударов и расхода).
#[derive(Component, Clone, Copy)]
pub struct WearTracker {
    linear: Vec3,
    position: Vec3,
}

/// Удары и расход топлива.
pub fn wear_vehicles(
    mut vehicles: Query<(Entity, &Vehicle, &VehicleState, &mut VehicleWear, Option<&mut WearTracker>)>,
    drivers: Query<(&Seated, &ActionState<PlayerInput>)>,
    mut commands: Commands,
) {
    let throttle: HashMap<Entity, f32> = drivers
        .iter()
        .filter(|(s, _)| s.is_driver())
        .map(|(s, input)| (s.vehicle, input.0.drive.y))
        .collect();
    for (entity, vehicle, state, mut wear, tracker) in &mut vehicles {
        let now = WearTracker {
            linear: state.linear,
            position: state.position,
        };
        let Some(mut tracker) = tracker else {
            commands.entity(entity).insert(now);
            continue;
        };
        let before = *tracker;
        *tracker = now;
        if state.asleep {
            continue;
        }
        let spec = vehicle.spec();
        let hit = wear::crash_damage((state.linear - before.linear).length());
        if hit > 0.0 && !wear.broken() {
            wear.damage(hit);
            debug!("Машина {entity:?} ударилась: -{hit:.0}, осталось {:.0}", wear.condition);
        }
        let gas = throttle.get(&entity).copied().unwrap_or(0.0);
        if gas.abs() > 0.05 && wear.engine_works() {
            let km = (state.position - before.position).length() / 1000.0;
            wear.fuel = (wear.fuel - km * spec.fuel_per_km).max(0.0);
        }
    }
}

/// Машина въехала в зомби.
pub fn ram_zombies(
    move_and_slide: MoveAndSlide,
    mut vehicles: Query<(Entity, &Vehicle, &mut VehicleState, &mut VehicleWear)>,
    mut zombies: Query<
        (&ZombieBody, &mut SimPosition, &mut Velocity, &mut Rest, &MotionState, &Facing),
        Without<Seated>,
    >,
    mut damage: MessageWriter<DamageZombie>,
    time: Res<Time>,
) {
    let dt = time.delta_secs();
    if dt <= 0.0 {
        return;
    }
    for (car, vehicle, mut state, mut wear) in &mut vehicles {
        if state.asleep || state.linear.length_squared() < 0.04 {
            continue;
        }
        let spec = vehicle.spec();
        let half = spec.body / 2.0;
        // Дальше этого от центра кузова зомби точно не задет.
        let reach = half.length() + BODY_RADIUS;
        let filter = body_filter().with_excluded_entities([car]);
        let inverse = state.rotation.inverse();
        for (body, mut feet, mut velocity, mut rest, motion, facing) in &mut zombies {
            let middle = feet.0 + Vec3::Y * (STANDING_HEIGHT / 2.0);
            if middle.distance_squared(state.position) > reach * reach {
                continue;
            }
            let local = inverse * (middle - state.position);
            let gap_x = half.x + BODY_RADIUS - local.x.abs();
            let gap_z = half.z + BODY_RADIUS - local.z.abs();
            let gap_y = half.y + STANDING_HEIGHT / 2.0 - local.y.abs();
            if gap_x <= 0.0 || gap_z <= 0.0 || gap_y <= 0.0 {
                continue;
            }
            // Наружу из кузова по ближнему боку (вбок или перёд/зад).
            let (out_local, depth) = if gap_x < gap_z {
                (Vec3::X * local.x.signum(), gap_x)
            } else {
                (Vec3::Z * local.z.signum(), gap_z)
            };
            let out = state.rotation * out_local;
            let out = Vec3::new(out.x, 0.0, out.z).normalize_or_zero();
            if out == Vec3::ZERO {
                continue;
            }
            // Скорость, с которой кузов в этом месте наезжает на зомби.
            let r = middle - state.position;
            let speed = (state.linear + state.angular.cross(r)).dot(out).max(0.0);

            if rest.asleep {
                rest.asleep = false;
            }
            if speed >= wear::stats().ram_min_speed {
                // Умрёт ли, решит `zombie_damage` в этом же тике.
                damage.write(DamageZombie {
                    id: body.id,
                    amount: wear::ram_damage_to_zombie(spec, speed),
                });
                wear.damage(wear::ram_wear(speed));
                // Отдача: машина теряет скорость в сторону зомби.
                let loss = (wear::stats().zombie_mass * speed / spec.mass).min(speed);
                state.linear -= out * loss;
                velocity.0 = out * speed;
            }
            // Живого зомби выталкиваем из кузова (не сквозь стену).
            let (shape, offset, rotation) =
                body_shape(motion.stance, motion.action.map(|a| a.action), facing.0, motion.ground_up);
            let push = out * (depth + 0.05);
            let result = move_and_slide.move_and_slide(
                &shape,
                feet.0 + offset,
                rotation,
                push / dt,
                time.delta(),
                &MoveAndSlideConfig::default(),
                &filter,
                |_| MoveAndSlideHitResponse::Accept,
            );
            let moved = result.position - offset;
            feet.0 = Vec3::new(moved.x, feet.0.y, moved.z);
        }
    }
}

/// Канистра или ремнабор в руках, E рядом с машиной: долить бак или
/// починить. Одна вещь тратится целиком. Если машине это не нужно (полный
/// бак, целая), E работает как обычно: сесть.
pub fn service_vehicles(
    catalog: Res<ItemCatalog>,
    mut players: Query<
        (&ActionState<PlayerInput>, &mut HandledUse, &SimPosition, &mut Inventory),
        (With<Player>, Without<Seated>),
    >,
    mut vehicles: Query<(&Vehicle, &VehicleState, &mut VehicleWear)>,
) {
    let jerrycan = catalog.by_key(JERRYCAN_KEY).map(|d| d.id);
    let repair_kit = catalog.by_key(REPAIR_KIT_KEY).map(|d| d.id);
    for (input, mut handled, feet, mut inventory) in &mut players {
        let counter = input.0.presses.use_vehicle;
        if handled.0.is_none_or(|before| before == counter) {
            continue;
        }
        let Some(item) = inventory.in_hands().map(|s| s.item) else { continue };
        let is_can = Some(item) == jerrycan;
        let is_kit = Some(item) == repair_kit;
        if !is_can && !is_kit {
            continue;
        }
        let chest = feet.0 + Vec3::Y;
        let nearest = vehicles
            .iter_mut()
            .map(|(v, s, w)| (v.spec(), distance_to_body(v.spec(), s, chest), w))
            .filter(|(_, d, _)| *d <= ENTER_DISTANCE)
            .min_by(|a, b| a.1.total_cmp(&b.1));
        let Some((spec, _, mut wear)) = nearest else { continue };
        let used = if is_can && wear.fuel < spec.fuel_tank - 0.1 {
            wear.fuel = (wear.fuel + wear::stats().jerrycan_liters).min(spec.fuel_tank);
            true
        } else if is_kit && wear.condition < spec.durability - 0.5 {
            wear.condition = (wear.condition + spec.durability * wear::stats().repair_kit_share).min(spec.durability);
            true
        } else {
            false
        };
        if !used {
            continue;
        }
        if let Some(stack) = inventory.in_hands_mut() {
            stack.count -= 1;
            if stack.count == 0 {
                let selected = inventory.selected as usize;
                inventory.hotbar[selected] = None;
            }
        }
        // Нажатие потрачено: сесть в машину это же нажатие уже не сажает.
        handled.0 = Some(counter);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::time::TimeUpdateStrategy;
    use shared::physics::WorldPhysicsPlugin;
    use shared::terrain::{Terrain, TerrainSettings, generate};
    use shared::vehicle::{VehicleKind, VehiclePlugin};
    use shared::zombie::Health;

    fn app() -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, shared::tick::plugin, WorldPhysicsPlugin, VehiclePlugin))
            .add_plugins(crate::zombie_damage::plugin)
            .insert_resource(Time::<Fixed>::from_hz(shared::TICK_HZ))
            .insert_resource(TimeUpdateStrategy::ManualDuration(shared::TICK_DURATION))
            .insert_resource(Terrain::new(generate(&TerrainSettings::new(31337, 512))))
            .init_resource::<ItemCatalog>()
            .init_resource::<Killed>()
            .add_observer(add_wear)
            .add_systems(
                FixedUpdate,
                (
                    service_vehicles.before(VehicleSystems::Seats),
                    shared::vehicle::seat_requests.in_set(VehicleSystems::Seats),
                    (wear_vehicles, ram_zombies, shared::simulate_characters, shared::crowd::push_bodies)
                        .chain()
                        .in_set(Tick::Move)
                        .after(VehicleSystems::Drive),
                    (|mut r: MessageReader<crate::zombie_damage::ZombieKilled>, mut k: ResMut<Killed>| {
                        k.0 += r.read().count();
                    })
                    .in_set(Tick::Effects),
                ),
            );
        app.finish();
        app.cleanup();
        app
    }

    /// Сколько зомби убито.
    #[derive(Resource, Default)]
    struct Killed(usize);

    fn height(app: &App, x: f32, z: f32) -> f32 {
        app.world().resource::<Terrain>().height(x, z)
    }

    /// Машина едет по −Z со скоростью `speed`, зомби стоят впереди.
    fn car_and_zombies(app: &mut App, speed: f32, count: u32) -> (Entity, Vec<Entity>) {
        let spec = VehicleKind::CarMedium.spec();
        let y = height(app, 0.0, 0.0) + spec.ride_height() + 0.05;
        let mut state = VehicleState::parked(Vec3::new(0.0, y, 0.0), Quat::IDENTITY);
        state.linear = Vec3::NEG_Z * speed;
        let car = app.world_mut().spawn((Vehicle::new(VehicleKind::CarMedium), state)).id();
        let zombies = (0..count)
            .map(|i| {
                let z = -5.0 - i as f32 * 1.5;
                let feet = Vec3::new(0.3, height(app, 0.3, z), z);
                app.world_mut().spawn((ZombieBody { id: shared::zombie::ZombieId(i + 1), variant: 0 }, SimPosition(feet))).id()
            })
            .collect();
        (car, zombies)
    }

    fn run(app: &mut App, ticks: usize) {
        for _ in 0..ticks {
            app.update();
        }
    }

    #[test]
    fn fast_car_kills_and_gets_hurt() {
        let mut app = app();
        let (car, zombies) = car_and_zombies(&mut app, 14.0, 3);
        run(&mut app, 25);
        for z in zombies {
            assert!(app.world().get_entity(z).is_err(), "зомби {z:?} жив");
        }
        assert_eq!(app.world().resource::<Killed>().0, 3);
        let wear = *app.world().get::<VehicleWear>(car).unwrap();
        let spec = VehicleKind::CarMedium.spec();
        assert!(wear.condition < spec.durability, "машина не пострадала");
        assert!(!wear.broken());
    }

    #[test]
    fn slow_car_pushes_without_killing() {
        let mut app = app();
        let (car, zombies) = car_and_zombies(&mut app, 2.0, 1);
        run(&mut app, 60);
        let z = zombies[0];
        assert!(app.world().get_entity(z).is_ok(), "медленная машина убила");
        assert_eq!(app.world().get::<Health>(z).unwrap().0, shared::zombie::stats().health);
        // Зомби не внутри кузова.
        let s = *app.world().get::<VehicleState>(car).unwrap();
        let feet = app.world().get::<SimPosition>(z).unwrap().0;
        let d = distance_to_body(VehicleKind::CarMedium.spec(), &s, feet + Vec3::Y);
        assert!(d >= BODY_RADIUS * 0.9, "зомби в кузове: {d}");
    }

    #[test]
    fn stalled_car_does_not_accelerate() {
        let mut app = app();
        let spec = VehicleKind::CarMedium.spec();
        let y = height(&app, 0.0, 0.0) + spec.ride_height() + 0.05;
        let car = app
            .world_mut()
            .spawn((
                Vehicle::new(VehicleKind::CarMedium),
                VehicleState::parked(Vec3::new(0.0, y, 0.0), Quat::IDENTITY),
                VehicleWear { fuel: 0.0, condition: spec.durability },
            ))
            .id();
        let driver = app
            .world_mut()
            .spawn((
                Player,
                SimPosition(Vec3::new(0.0, y, 0.0)),
                ActionState(PlayerInput::default()),
                HandledUse::default(),
                Seated { vehicle: car, seat: 0 },
            ))
            .id();
        app.world_mut().get_mut::<ActionState<PlayerInput>>(driver).unwrap().0.drive = Vec2::Y;
        run(&mut app, 90);
        let s = *app.world().get::<VehicleState>(car).unwrap();
        assert!(s.forward_speed() < 0.3, "пустой бак, а едет {}", s.forward_speed());
        // Долили: едет и тратит.
        app.world_mut().get_mut::<VehicleWear>(car).unwrap().fuel = 5.0;
        run(&mut app, 120);
        let s = *app.world().get::<VehicleState>(car).unwrap();
        assert!(s.forward_speed() > 5.0, "с бензином не едет {}", s.forward_speed());
        assert!(app.world().get::<VehicleWear>(car).unwrap().fuel < 5.0);
    }

    #[test]
    fn jerrycan_refuels_instead_of_entering() {
        let mut app = app();
        let spec = VehicleKind::CarMedium.spec();
        let y = height(&app, 0.0, 0.0) + spec.ride_height() + 0.05;
        let car = app
            .world_mut()
            .spawn((
                Vehicle::new(VehicleKind::CarMedium),
                VehicleState::parked(Vec3::new(0.0, y, 0.0), Quat::IDENTITY),
                VehicleWear { fuel: 3.0, condition: spec.durability },
            ))
            .id();
        let catalog = ItemCatalog::builtin();
        let can = catalog.by_key(JERRYCAN_KEY).unwrap();
        let mut inv = Inventory::default();
        inv.hotbar[0] = Some(shared::inventory::ItemStack::new(can, 1));
        let feet = Vec3::new(-2.0, height(&app, -2.0, 0.0), 0.0);
        let player = app
            .world_mut()
            .spawn((Player, SimPosition(feet), ActionState(PlayerInput::default()), HandledUse::default(), inv))
            .id();
        run(&mut app, 2);
        app.world_mut()
            .get_mut::<ActionState<PlayerInput>>(player)
            .unwrap()
            .0
            .presses
            .press_use_vehicle();
        run(&mut app, 2);
        assert_eq!(app.world().get::<VehicleWear>(car).unwrap().fuel, 3.0 + wear::stats().jerrycan_liters);
        assert!(app.world().get::<Inventory>(player).unwrap().hotbar[0].is_none(), "канистра не потрачена");
        assert!(app.world().get::<Seated>(player).is_none(), "сел вместо заправки");
        // Второй раз (канистры нет): садится.
        app.world_mut()
            .get_mut::<ActionState<PlayerInput>>(player)
            .unwrap()
            .0
            .presses
            .press_use_vehicle();
        run(&mut app, 2);
        assert!(app.world().get::<Seated>(player).is_some());
    }
}
