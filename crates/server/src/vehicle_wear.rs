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
use shared::vehicle::wear::{self, JERRYCAN_KEY, JERRYCAN_LITERS, REPAIR_KIT_KEY, REPAIR_KIT_SHARE};
use shared::vehicle::{
    ENTER_DISTANCE, HandledUse, Vehicle, VehicleState, VehicleSystems, VehicleWear, distance_to_body,
};
use shared::zombie::{Health, ZombieBody};
use shared::{Facing, Player, PlayerInput};

use crate::zombie_net::ZombieKills;

pub struct VehicleWearPlugin;

impl Plugin for VehicleWearPlugin {
    fn build(&self, app: &mut App) {
        app.add_observer(add_wear).add_systems(
            FixedUpdate,
            (
                service_vehicles.before(VehicleSystems::Seats),
                (wear_vehicles, ram_zombies)
                    .chain()
                    .after(VehicleSystems::Drive)
                    .before(shared::simulate_characters),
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
        (Entity, &ZombieBody, &mut SimPosition, &mut Velocity, &mut Health, &mut Rest, &MotionState, &Facing),
        Without<Seated>,
    >,
    mut kills: ResMut<ZombieKills>,
    mut commands: Commands,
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
        for (zombie, body, mut feet, mut velocity, mut health, mut rest, motion, facing) in &mut zombies {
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
            if speed >= wear::RAM_MIN_SPEED {
                health.0 -= wear::ram_damage_to_zombie(spec, speed);
                wear.damage(wear::ram_wear(speed));
                // Отдача: машина теряет скорость в сторону зомби.
                let loss = (wear::ZOMBIE_MASS * speed / spec.mass).min(speed);
                state.linear -= out * loss;
                if health.0 <= 0.0 {
                    kills.0.push(body.id);
                    commands.entity(zombie).despawn();
                    continue;
                }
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
            wear.fuel = (wear.fuel + JERRYCAN_LITERS).min(spec.fuel_tank);
            true
        } else if is_kit && wear.condition < spec.durability - 0.5 {
            wear.condition = (wear.condition + spec.durability * REPAIR_KIT_SHARE).min(spec.durability);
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
