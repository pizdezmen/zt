//! Места в машине: где сидит ездок, сесть и выйти.

use super::*;

/// Где игрок на самом деле: сидящий там, где его место в машине, остальные
/// там, где стоят. Пока игрок сидит, его [`SimPosition`] не меняется.
pub fn occupant_place(
    position: &SimPosition,
    seated: Option<&Seated>,
    vehicles: &Query<(&Vehicle, &VehicleState)>,
) -> Vec3 {
    seated
        .and_then(|s| {
            let (vehicle, state) = vehicles.get(s.vehicle).ok()?;
            Some(state.to_world(vehicle.spec().seat_offset(s.seat)))
        })
        .unwrap_or(position.0)
}

/// Расстояние от точки до кузова (0 = внутри).
pub fn distance_to_body(spec: &VehicleSpec, state: &VehicleState, point: Vec3) -> f32 {
    let local = state.rotation.inverse() * (point - state.position);
    let h = spec.body / 2.0;
    (local.abs() - h).max(Vec3::ZERO).length()
}

/// Сервер: игрок нажал «сесть / выйти». Сидит = выходит рядом с машиной.
/// Стоит рядом с машиной = садится на свободное место, сначала за руль.
pub fn seat_requests(
    mut players: Query<
        (
            Entity,
            &ActionState<PlayerInput>,
            &mut HandledUse,
            Option<&Seated>,
            &mut SimPosition,
            &mut PreviousSim,
            &mut Velocity,
            &mut MotionState,
            &mut Facing,
        ),
        With<crate::Player>,
    >,
    mut vehicles: Query<(Entity, &Vehicle, &mut VehicleState)>,
    terrain: Option<Res<Terrain>>,
    spatial: SpatialQuery,
    mut commands: Commands,
) {
    // Кто где сидит (до нажатий этого тика).
    let mut taken: Vec<(Entity, u8)> = players
        .iter()
        .filter_map(|p| p.3.map(|s| (s.vehicle, s.seat)))
        .collect();

    for (player, input, mut handled, seated, mut position, mut previous, mut velocity, mut motion, mut facing) in
        &mut players
    {
        let counter = input.0.presses.use_vehicle;
        let Some(before) = handled.0.replace(counter) else {
            continue;
        };
        if before == counter {
            continue;
        }

        if let Some(seated) = seated {
            // --- Выйти ---
            let Ok((_, vehicle, state)) = vehicles.get(seated.vehicle) else {
                commands.entity(player).remove::<Seated>();
                continue;
            };
            let feet = exit_spot(vehicle.spec(), &state, seated.seat, &spatial, terrain.as_deref());
            position.0 = feet;
            *previous = PreviousSim {
                position: feet,
                facing: facing.0,
            };
            let f = state.forward();
            facing.0 = Vec2::new(f.x, f.z).normalize_or(facing.0);
            velocity.0 = Vec3::ZERO;
            *motion = MotionState {
                ground_up: Vec3::Y,
                ..default()
            };
            taken.retain(|&(v, s)| !(v == seated.vehicle && s == seated.seat));
            commands.entity(player).remove::<Seated>();
            continue;
        }

        // --- Сесть в ближайшую машину рядом ---
        let feet = position.0;
        let chest = feet + Vec3::Y * 1.0;
        let nearest = vehicles
            .iter()
            .map(|(e, v, s)| (e, v.spec().seats(), distance_to_body(v.spec(), &s, chest)))
            .filter(|(.., d)| *d <= ENTER_DISTANCE)
            .min_by(|a, b| a.2.total_cmp(&b.2));
        let Some((vehicle, seats, _)) = nearest else { continue };
        let Some(seat) = (0..seats as u8).find(|s| !taken.contains(&(vehicle, *s))) else {
            continue;
        };
        taken.push((vehicle, seat));
        velocity.0 = Vec3::ZERO;
        *motion = MotionState {
            ground_up: Vec3::Y,
            ..default()
        };
        if seat == 0
            && let Ok((_, _, mut state)) = vehicles.get_mut(vehicle)
        {
            state.asleep = false;
        }
        commands.entity(player).insert(Seated { vehicle, seat });
    }
}

/// Куда встаёт вышедший: у своей двери, если там свободно, иначе с другой
/// стороны, спереди, сзади; если всё занято, на крышу.
pub fn exit_spot(
    spec: &VehicleSpec,
    state: &VehicleState,
    seat: u8,
    spatial: &SpatialQuery,
    terrain: Option<&Terrain>,
) -> Vec3 {
    let side = if seat % 2 == 0 { -1.0 } else { 1.0 };
    let z = spec.seat_offset(seat).z;
    let out = spec.body.x / 2.0 + 0.6;
    let candidates = [
        Vec3::new(side * out, 0.0, z),
        Vec3::new(-side * out, 0.0, z),
        Vec3::new(0.0, 0.0, -spec.body.z / 2.0 - 0.7),
        Vec3::new(0.0, 0.0, spec.body.z / 2.0 + 0.7),
    ];
    // Только поворот вокруг вертикали: перевёрнутая машина высаживает рядом, а не в землю.
    let f = state.forward();
    let yaw = Quat::from_rotation_arc(Vec3::NEG_Z, Vec3::new(f.x, 0.0, f.z).normalize_or(Vec3::NEG_Z));
    let (shape, offset, rotation) = body_shape(Stance::Standing, None, Vec2::Y, Vec3::Y);
    let filter = body_filter();
    for local in candidates {
        let mut p = state.position + yaw * local;
        // Земля под точкой (луч с 3 м выше), и не ниже самого рельефа.
        let ground = ground_below(spatial, terrain, p, 3.0, 10.0, &filter).map(|(h, _)| h);
        let height = match (ground, terrain) {
            (Some(g), Some(t)) => g.max(t.height(p.x, p.z)),
            (Some(g), None) => g,
            (None, _) => p.y - 0.5,
        };
        p.y = height;
        if let Some(t) = terrain {
            let c = t.clamp_to_map(p.xz());
            if c != p.xz() {
                continue;
            }
        }
        let center = p + offset + Vec3::Y * 0.15;
        let blocked = !spatial.shape_intersections(&shape, center, rotation, &filter).is_empty();
        if !blocked {
            return p;
        }
    }
    state.position + Vec3::Y * (spec.body.y / 2.0 + 0.05)
}
