//! Шаг машины по тикам: мотор, колёса и подвеска, касания кузова.

use super::*;

/// Как вращение откликается на момент силы (в мире): I⁻¹ · v.
pub(super) fn apply_inv_inertia(spec: &VehicleSpec, rotation: Quat, v: Vec3) -> Vec3 {
    let local = rotation.inverse() * v;
    rotation * (local / spec.inertia())
}

/// Точки кузова, которыми он упирается в землю: углы и середины длинных рёбер.
pub(super) fn contact_points(spec: &VehicleSpec) -> impl Iterator<Item = Vec3> {
    let h = spec.body / 2.0;
    let corners = (0..8).map(move |i| {
        Vec3::new(
            if i & 1 == 0 { -h.x } else { h.x },
            if i & 2 == 0 { -h.y } else { h.y },
            if i & 4 == 0 { -h.z } else { h.z },
        )
    });
    let middles = (0..4).map(move |i| {
        Vec3::new(
            if i & 1 == 0 { -h.x } else { h.x },
            if i & 2 == 0 { -h.y } else { h.y },
            0.0,
        )
    });
    corners.chain(middles)
}

/// Что жмёт водитель: руль (-1 влево .. 1 вправо), газ (1 вперёд, -1 назад), ручник.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DriveInput {
    pub steer: f32,
    pub throttle: f32,
    pub handbrake: bool,
    /// Мотор не тянет (пустой бак или машина сломана): газ не разгоняет,
    /// тормоз работает.
    pub stalled: bool,
}

impl DriveInput {
    pub fn from_player(input: &PlayerInput) -> Self {
        Self {
            steer: input.drive.x.clamp(-1.0, 1.0),
            throttle: input.drive.y.clamp(-1.0, 1.0),
            handbrake: input.handbrake,
            stalled: false,
        }
    }

    /// Водителя нет: машина стоит на ручнике.
    pub fn parked() -> Self {
        Self {
            handbrake: true,
            ..default()
        }
    }
}

/// Один тик для всех машин, которые считает этот процесс: на сервере для всех,
/// у клиента для той, которой он сам рулит (предсказание).
pub fn simulate_vehicles(
    time: Res<Time>,
    terrain: Option<Res<Terrain>>,
    plan: Option<Res<crate::terrain::Plan>>,
    spatial: SpatialQuery,
    mut vehicles: Query<
        (Entity, &Vehicle, &mut VehicleState, &mut PreviousVehicle, Option<&VehicleWear>),
        Without<Interpolated>,
    >,
    drivers: Query<(&Seated, &ActionState<PlayerInput>)>,
) {
    let dt = time.delta_secs();
    if dt <= 0.0 {
        return;
    }
    for (entity, vehicle, mut state, mut previous, wear) in &mut vehicles {
        let stalled = wear.is_some_and(|w| !w.engine_works());
        let input = drivers
            .iter()
            .find(|(seated, _)| seated.vehicle == entity && seated.is_driver())
            .map(|(_, input)| DriveInput {
                stalled,
                ..DriveInput::from_player(&input.0)
            });
        if state.asleep && input.is_none() {
            let now = PreviousVehicle::of(&state);
            if *previous != now {
                *previous = now;
            }
            continue;
        }
        *previous = PreviousVehicle::of(&state);
        let filter = SpatialQueryFilter::from_mask(GameLayer::World).with_excluded_entities([entity]);
        // Вода (см. `crate::water`): мотор захлёбывается, вода вязкая.
        let bottom = state.to_world(vehicle.spec().center_of_mass());
        let water = plan
            .as_deref()
            .and_then(|p| p.water_level(bottom.x, bottom.z))
            .filter(|&level| level > bottom.y - 1.0);
        let mut drive = input.unwrap_or_else(DriveInput::parked);
        if let Some(level) = water {
            drive.throttle *= crate::water::vehicle_throttle(level, bottom.y);
        }
        step_vehicle(
            vehicle.spec(),
            &mut state,
            drive,
            dt,
            &spatial,
            terrain.as_deref(),
            &filter,
        );
        if let Some(level) = water {
            let keep = (-crate::water::vehicle_drag(level, bottom.y) * dt).exp();
            state.linear.x *= keep;
            state.linear.z *= keep;
            state.angular *= keep;
        }
        state.asleep = input.is_none()
            && state.linear.length() < SLEEP_SPEED
            && state.angular.length() < SLEEP_SPEED;
        if state.asleep {
            state.linear = Vec3::ZERO;
            state.angular = Vec3::ZERO;
        }
    }
}

/// Один тик одной машины.
pub fn step_vehicle(
    spec: &VehicleSpec,
    state: &mut VehicleState,
    input: DriveInput,
    dt: f32,
    spatial: &SpatialQuery,
    terrain: Option<&Terrain>,
    filter: &SpatialQueryFilter,
) {
    // --- Руль: на скорости поворачивается меньше ---
    let speed = state.forward_speed();
    let fast = (speed.abs() / STEER_FAST_SPEED).min(1.0);
    let mut max_steer = MAX_STEER + (MAX_STEER_FAST - MAX_STEER) * fast;
    if spec.is_two_wheeler() {
        // Мотоцикл на скорости поворачивает не круче, чем позволяет наклон
        // (иначе его сносит): радиус не меньше v² / (g · tg MAX_LEAN).
        let lateral = crate::movement::GRAVITY * MAX_LEAN.tan();
        let grip_steer = (spec.wheelbase() * lateral / (speed * speed).max(0.01)).atan();
        max_steer = max_steer.min(grip_steer);
    }
    let target = -input.steer * max_steer;
    let turn = (target - state.steer).clamp(-STEER_RATE * dt, STEER_RATE * dt);
    state.steer += turn;

    // --- Газ, тормоз, задний ход ---
    // Жмём против хода (вперёд, пока катимся назад, и наоборот) = тормоз.
    let (drive, brake) = if input.throttle > 0.05 {
        if speed < -1.0 {
            (0.0, input.throttle)
        } else {
            let falloff = (1.0 - speed / spec.max_speed).clamp(0.0, 1.0);
            (input.throttle * spec.engine_force() * falloff, 0.0)
        }
    } else if input.throttle < -0.05 {
        if speed > 1.0 {
            (0.0, -input.throttle)
        } else {
            let falloff = (1.0 - (-speed) / spec.max_reverse_speed()).clamp(0.0, 1.0);
            (input.throttle * spec.engine_force() * 0.6 * falloff, 0.0)
        }
    } else {
        (0.0, 0.0)
    };
    let drive = if input.stalled { 0.0 } else { drive };

    let h = dt / SUBSTEPS as f32;
    let wheels = spec.wheel_count();
    let mass = spec.mass;
    let wheel_mass = mass / wheels as f32;
    let rear_wheels = (wheels - spec.front_wheels()) as f32;
    let center_of_mass = spec.center_of_mass();
    let (spring_k, damper, anti_roll_k) = (spec.spring(), spec.damper(), spec.anti_roll());
    for _ in 0..SUBSTEPS {
        let mut force = Vec3::NEG_Y * crate::movement::GRAVITY * mass;
        let mut torque = Vec3::ZERO;
        let up = state.rotation * Vec3::Y;
        let Ok(down) = Dir3::new(-up) else { return };

        let com = state.to_world(center_of_mass);

        // Сначала все лучи: стабилизатору нужно сжатие обоих колёс оси.
        let mut hits = [None; MAX_WHEELS];
        let mut compression = [0.0; MAX_WHEELS];
        for wheel in 0..wheels {
            let anchor = state.to_world(spec.wheel_anchor(wheel));
            let radius = spec.wheel_radius(wheel);
            let reach = SUSPENSION_REST + radius;
            hits[wheel] = ground_on_ray(spatial, terrain, anchor, down, reach, filter)
                .map(|(distance, normal)| (anchor, distance, normal));
            if let Some((_, distance, _)) = hits[wheel] {
                compression[wheel] = SUSPENSION_REST - (distance - radius).max(0.0);
            }
        }

        for wheel in 0..wheels {
            let Some((anchor, distance, normal)) = hits[wheel] else {
                state.suspension[wheel] = SUSPENSION_REST;
                continue;
            };
            let length = (distance - spec.wheel_radius(wheel)).max(0.0);
            let rate = (state.suspension[wheel] - length) / h;
            state.suspension[wheel] = length;
            // Стабилизатор: колесо, сжатое сильнее соседа по оси, давит сильнее.
            // У двухколёсных соседа по оси нет.
            let anti_roll = if spec.is_two_wheeler() {
                0.0
            } else {
                anti_roll_k * (compression[wheel] - compression[wheel ^ 1])
            };
            let spring = (spring_k * compression[wheel] + damper * rate + anti_roll).max(0.0);

            let contact = anchor + *down * distance;
            let r = contact - com;
            let point_velocity = state.linear + state.angular.cross(r);

            // Оси шины по земле: куда катится колесо и вбок.
            let mut heading = state.rotation * Vec3::NEG_Z;
            if spec.is_front(wheel) {
                heading = Quat::from_axis_angle(up, state.steer) * heading;
            }
            let along = (heading - normal * heading.dot(normal)).normalize_or_zero();
            let side = normal.cross(along).normalize_or_zero();
            let v_along = point_velocity.dot(along);
            let v_side = point_velocity.dot(side);

            let rear = !spec.is_front(wheel);
            let mut side_grip = 1.0;
            let mut long = 0.0;
            // Мотор на задние колёса.
            if rear {
                long += drive / rear_wheels;
            }
            // Тормоз: не сильнее, чем нужно, чтобы встать (иначе дёргается).
            let mut brake_force = brake * spec.brake_force() / wheels as f32;
            if rear && input.handbrake {
                brake_force += spec.handbrake_force() / rear_wheels;
                side_grip = HANDBRAKE_GRIP;
            }
            let stop = v_along.abs() * wheel_mass / h;
            long -= v_along.signum() * brake_force.min(stop);
            long -= v_along * spec.rolling_resistance();
            // Вбок шина гасит часть скольжения за подшаг.
            let lateral = -v_side * wheel_mass / h * SIDE_STIFFNESS;

            let load = spring;
            let mut tyre = along * long + side * lateral;
            let limit = GRIP * load * side_grip;
            if tyre.length() > limit {
                tyre = tyre.normalize_or_zero() * limit;
            }

            let total = up * spring + tyre;
            force += total;
            torque += r.cross(total);
        }

        // Сопротивление воздуха.
        force -= state.linear * state.linear.length() * spec.air_drag();

        state.linear += force / mass * h;
        state.angular += apply_inv_inertia(spec, state.rotation, torque) * h;
        if spec.is_two_wheeler() {
            balance(state, h);
        }
        // Тело движется и вращается вокруг центра масс.
        let com = com + state.linear * h;
        let turn = state.angular * h;
        if turn.length_squared() > 0.0 {
            state.rotation = (Quat::from_scaled_axis(turn) * state.rotation).normalize();
        }
        state.position = com - state.rotation * center_of_mass;

        body_contacts(spec, state, spatial, terrain, filter);
    }

    // За краем мира ничего нет: дальше края не пускаем.
    if let Some(terrain) = terrain {
        let clamped = terrain.clamp_to_map(state.position.xz());
        if clamped != state.position.xz() {
            state.position.x = clamped.x;
            state.position.z = clamped.y;
            state.linear.x = 0.0;
            state.linear.z = 0.0;
        }
    }
}

/// Мопед и мотоцикл держит равновесие ездок: в повороте он наклоняется
/// внутрь так, чтобы вес и центробежная сила вместе давили вдоль машины (как
/// у настоящего мотоцикла), на месте и без ездока стоит ровно (подножка).
/// Ездок здесь это сила, которая доводит крен до нужного, плавно, без
/// раскачки; тангаж и рысканье не трогает.
pub(super) fn balance(state: &mut VehicleState, h: f32) {
    let forward = state.forward();
    // Куда тянет к центру поворота: ω × v (только вращение вокруг вертикали).
    let turning = Vec3::Y * state.angular.y;
    let toward_center = turning.cross(state.linear);
    let mut wanted = Vec3::Y * crate::movement::GRAVITY + toward_center;
    // Не круче MAX_LEAN.
    let side = wanted - Vec3::Y * wanted.y;
    let max_side = wanted.y.abs() * MAX_LEAN.tan();
    if side.length() > max_side {
        wanted = Vec3::Y * wanted.y + side.normalize_or_zero() * max_side;
    }
    let wanted = wanted.normalize_or(Vec3::Y);
    let up = state.rotation * Vec3::Y;
    // Насколько и в какую сторону крен отличается от нужного (вокруг оси вперёд).
    let error = up.cross(wanted).dot(forward);
    let roll_rate = state.angular.dot(forward);
    state.angular += forward
        * (BALANCE_STIFFNESS * error - BALANCE_DAMPING * roll_rate)
        * h;
}

/// Углы и рёбра кузова не уходят в землю: выталкиваем и гасим скорость в землю.
pub(super) fn body_contacts(
    spec: &VehicleSpec,
    state: &mut VehicleState,
    spatial: &SpatialQuery,
    terrain: Option<&Terrain>,
    filter: &SpatialQueryFilter,
) {
    let mass = spec.mass;
    for local in contact_points(spec) {
        let point = state.to_world(local);
        let offset = point - state.position;
        let length = offset.length();
        let Ok(dir) = Dir3::new(offset) else { continue };
        let Some((distance, normal)) = ground_on_ray(spatial, terrain, state.position, dir, length, filter)
        else {
            continue;
        };
        let depth = (length - distance) * (-dir.dot(normal)).max(0.0);
        if depth <= 0.0 {
            continue;
        }
        state.position += normal * depth;
        let r = state.position + *dir * distance - state.to_world(spec.center_of_mass());
        let v = state.linear + state.angular.cross(r);
        let vn = v.dot(normal);
        if vn >= 0.0 {
            continue;
        }
        let rn = r.cross(normal);
        let k = 1.0 / mass + normal.dot(apply_inv_inertia(spec, state.rotation, rn).cross(r));
        let j = -(1.0 + BODY_BOUNCE) * vn / k;
        let tangent = v - normal * vn;
        let mut impulse = normal * j;
        if let Ok(t) = Dir3::new(tangent) {
            let rt = r.cross(*t);
            let kt = 1.0 / mass + t.dot(apply_inv_inertia(spec, state.rotation, rt).cross(r));
            let jt = (tangent.length() / kt).min(BODY_FRICTION * j);
            impulse -= *t * jt;
        }
        state.linear += impulse / mass;
        state.angular += apply_inv_inertia(spec, state.rotation, r.cross(impulse));
    }
}
