//! Пули в полёте: ведём каждую пулю по кадрам, что она задела.

use super::*;

/// Пуля в полёте.
pub(super) struct Flight {
    origin: Vec3,
    velocity: Vec3,
    drag: f32,
    /// Сколько уже летит, с.
    t: f32,
    /// Свой выстрел: номер (о попаданиях пишем серверу). Чужой: `None`.
    shot: Option<u16>,
    /// Сколько тел ещё пробьёт.
    pierce: u8,
    /// В кого уже попала.
    hit: Vec<u32>,
    /// Светящийся след.
    tracer: Option<Entity>,
}

impl Flight {
    pub(super) fn new(origin: Vec3, dir: Vec3, gun: &GunDef, shot: Option<u16>) -> Self {
        Self {
            origin,
            velocity: dir * gun.speed,
            drag: gun.drag,
            t: 0.0,
            shot,
            pierce: gun.pierce,
            hit: Vec::new(),
            tracer: None,
        }
    }

    pub(super) fn at(&self, t: f32) -> Vec3 {
        bullet_at(self.origin, self.velocity, self.drag, t)
    }
}

#[derive(Resource, Default)]
pub(super) struct Flights(pub(super) Vec<Flight>);

/// Зомби по клеткам [`CELL`] м: где стоят (как нарисованы).
pub(super) struct ZombieGrid(HashMap<IVec2, Vec<(u32, Vec3)>>);

impl ZombieGrid {
    pub(super) fn build(zombies: &Query<(&ZombieId, &GlobalTransform)>) -> Self {
        let mut map: HashMap<IVec2, Vec<(u32, Vec3)>> = HashMap::default();
        for (id, tf) in zombies {
            let p = tf.translation();
            map.entry(cell_of(p)).or_default().push((id.0, p));
        }
        Self(map)
    }

    /// Первый зомби на отрезке (кроме `skip`): доля пути, номер, ступни.
    pub(super) fn first_hit(&self, a: Vec3, b: Vec3, skip: &[u32]) -> Option<(f32, u32, Vec3)> {
        if self.0.is_empty() {
            return None;
        }
        let mut best: Option<(f32, u32, Vec3)> = None;
        // Клетки вдоль отрезка шагами в полклетки, с соседями.
        let steps = ((b - a).xz().length() / (CELL * 0.5)).ceil().max(1.0) as i32;
        let mut seen: Vec<IVec2> = Vec::new();
        for i in 0..=steps {
            let p = a.lerp(b, i as f32 / steps as f32);
            let c = cell_of(p);
            for dz in -1..=1 {
                for dx in -1..=1 {
                    let cell = c + IVec2::new(dx, dz);
                    if seen.contains(&cell) {
                        continue;
                    }
                    seen.push(cell);
                    for &(id, feet) in self.0.get(&cell).into_iter().flatten() {
                        if skip.contains(&id) {
                            continue;
                        }
                        if let Some(t) = segment_hits_body(a, b, feet)
                            && best.is_none_or(|(bt, _, _)| t < bt)
                        {
                            best = Some((t, id, feet));
                        }
                    }
                }
            }
        }
        best
    }
}

pub(super) fn cell_of(p: Vec3) -> IVec2 {
    IVec2::new((p.x / CELL).floor() as i32, (p.z / CELL).floor() as i32)
}

/// Ведём пули: каждый кадр отрезок пути, что он задел.
#[allow(clippy::too_many_arguments)]
pub(super) fn fly_bullets(
    time: Res<Time>,
    obstacles: Obstacles,
    zombies: Query<(&ZombieId, &GlobalTransform)>,
    assets: Option<Res<WeaponAssets>>,
    mut flights: ResMut<Flights>,
    mut tracers: Query<&mut Transform>,
    mut senders: Query<&mut MessageSender<HitClaim>, With<Client>>,
    mut commands: Commands,
) {
    let Some(assets) = assets else { return };
    if flights.0.is_empty() {
        return;
    }
    let dt = time.delta_secs();
    let grid = ZombieGrid::build(&zombies);
    let mut seed = Rng(time.elapsed().as_nanos() as u64);
    flights.0.retain_mut(|f| {
        let t0 = f.t;
        let t1 = (f.t + dt).min(BULLET_MAX_TIME);
        let (a, b) = (f.at(t0), f.at(t1));
        f.t = t1;
        // Где пуля остановится на этом отрезке.
        let mut stop = obstacles.first_hit(a, b);
        let mut end = 1.0f32;
        // Зомби по очереди вдоль отрезка, пока пробивает.
        let mut from = 0.0f32;
        while f.pierce > 0 {
            let limit = stop.unwrap_or(1.0);
            let start = a.lerp(b, from);
            let Some((k, id, feet)) = grid.first_hit(start, a.lerp(b, limit), &f.hit) else {
                break;
            };
            let k = from + k * (limit - from);
            let point = a.lerp(b, k);
            f.hit.push(id);
            f.pierce -= 1;
            spawn_burst(
                &mut commands,
                &assets.blood,
                point,
                -f.velocity.normalize_or_zero(),
                8,
                &mut seed,
            );
            commands.write_message(PlaySfx::at(Sfx::HitFlesh, point));
            if let Some(shot) = f.shot {
                let zone = HitZone::at_height((point.y - feet.y).clamp(0.0, STANDING_HEIGHT));
                for mut sender in &mut senders {
                    sender.send::<WeaponChannel>(HitClaim {
                        shot,
                        zombie: ZombieId(id),
                        point,
                        zone,
                    });
                }
            }
            if f.pierce == 0 {
                stop = Some(k);
            }
            from = k;
        }
        let done = match stop {
            Some(k) => {
                end = k;
                // В землю или машину: пыль. (В зомби кровь уже есть.)
                if f.pierce > 0 || k < 1.0 {
                    let point = a.lerp(b, k);
                    if f.pierce > 0 {
                        spawn_burst(&mut commands, &assets.dust, point, Vec3::Y, 6, &mut seed);
                        commands.write_message(PlaySfx::at(Sfx::HitGround, point));
                    }
                }
                true
            }
            None => t1 >= BULLET_MAX_TIME,
        };
        // След: от точки пули назад вдоль полёта.
        let head = a.lerp(b, end);
        let dir = bullet_velocity(f.velocity, f.drag, t1).normalize_or(Vec3::NEG_Z);
        let travelled = f.origin.distance(head);
        let length = TRACER_LENGTH.min(travelled);
        let center = head - dir * (length * 0.5);
        let transform = Transform::from_translation(center)
            .looking_to(dir, Vec3::Y)
            .with_scale(Vec3::new(1.0, 1.0, length / TRACER_LENGTH));
        match f.tracer.and_then(|e| tracers.get_mut(e).ok()) {
            Some(mut tf) => *tf = transform,
            None => {
                f.tracer = Some(
                    commands
                        .spawn((
                            Name::new("Tracer"),
                            Mesh3d(assets.tracer.0.clone()),
                            MeshMaterial3d(assets.tracer.1.clone()),
                            transform,
                        ))
                        .id(),
                );
            }
        }
        if done && let Some(e) = f.tracer.take() {
            commands.entity(e).despawn();
        }
        !done
    });
}

pub(super) fn clear_flights(mut flights: ResMut<Flights>, mut commands: Commands) {
    for f in flights.0.drain(..) {
        if let Some(e) = f.tracer {
            commands.entity(e).despawn();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_finds_nearest_zombie_on_path() {
        let mut map: HashMap<IVec2, Vec<(u32, Vec3)>> = HashMap::default();
        for (id, p) in [
            (1, Vec3::new(0.0, 0.0, -10.0)),
            (2, Vec3::new(0.0, 0.0, -5.0)),
            (3, Vec3::new(3.0, 0.0, -7.0)),
        ] {
            map.entry(cell_of(p)).or_default().push((id, p));
        }
        let grid = ZombieGrid(map);
        let (a, b) = (Vec3::new(0.0, 1.4, 0.0), Vec3::new(0.0, 1.4, -20.0));
        let (t, id, _) = grid.first_hit(a, b, &[]).unwrap();
        assert_eq!(id, 2);
        assert!((a.lerp(b, t).z - (-5.0 + 0.3)).abs() < 1e-3);
        // Первого уже пробили: следующий.
        assert_eq!(grid.first_hit(a, b, &[2]).unwrap().1, 1);
        // Отрезок до них не доходит.
        assert!(grid.first_hit(a, Vec3::new(0.0, 1.4, -3.0), &[]).is_none());
    }
}

