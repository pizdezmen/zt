//! Машины на сервере: сесть и выйти, первая машина у места появления, как
//! поставить машину. Топливо, поломки и наезд на зомби в [`wear`] (часть той
//! же механики, поэтому порядок с `VehicleSystems` задаётся там прямо).

pub mod wear;

use bevy::prelude::*;
use lightyear::connection::client::Connected;
use lightyear::connection::host::HostClient;
use lightyear::prelude::server::*;
use lightyear::prelude::*;
use shared::terrain::{Plan, Terrain};
use shared::tick::Tick;
use shared::vehicle::{self, Vehicle, VehicleKind, VehicleState};

pub fn plugin(app: &mut App) {
    app.add_plugins(wear::plugin).add_systems(
        FixedUpdate,
        (
            vehicle::seat_requests.in_set(vehicle::VehicleSystems::Seats),
            spawn_car.in_set(Tick::Effects),
        ),
    );
}

/// Где стоит первая машина: перед местом появления игроков, боком к ним.
const CAR_SPOT: Vec2 = crate::world_cars::FIRST_CAR_SPOT;

/// Первая машина. Ставится, когда подключился первый игрок (в одиночной игре
/// свой игрок подключён к серверу напрямую и получает её как есть, без сети).
fn spawn_car(
    vehicles: Query<(), (With<Vehicle>, Without<crate::world_cars::WorldCar>)>,
    saved: Option<Res<crate::saves::Vehicles>>,
    clients: Query<(&RemoteId, Has<HostClient>), (With<ClientOf>, With<Connected>)>,
    terrain: Option<Res<Terrain>>,
    plan: Option<Res<Plan>>,
    mut commands: Commands,
) {
    if !vehicles.is_empty() || clients.is_empty() {
        return;
    }
    let Some(terrain) = terrain else { return };
    // Своему игроку в одиночной игре интерполяция не нужна: он видит машину
    // сервера напрямую.
    let interpolate = match clients.iter().find(|(_, host)| *host) {
        Some((host, _)) => NetworkTarget::AllExceptSingle(host.0),
        None => NetworkTarget::All,
    };
    // Мир уже сохранялся: машины там, где их оставили.
    if let Some(saved) = saved.filter(|s| !s.0.is_empty()) {
        for car in &saved.0 {
            let entity = place_vehicle_at(&mut commands, interpolate.clone(), car.kind, car.position, car.rotation);
            if let Some(wear) = car.wear {
                commands.entity(entity).insert(wear);
            }
        }
        return;
    }
    let spawn = plan.as_ref().map_or(Vec2::ZERO, |p| Vec2::new(p.spawn.0, p.spawn.1));
    // Перёд машины смотрит в +X.
    place_vehicle(
        &mut commands,
        &terrain,
        interpolate,
        VehicleKind::CarMedium,
        spawn + CAR_SPOT,
        -core::f32::consts::FRAC_PI_2,
    );
}

/// Поставить машину вида `kind` в точку (X, Z) на земле, повернув на `yaw` вокруг
/// вертикали (при `yaw` = 0 перёд машины смотрит в −Z). `interpolate`: кому машину интерполировать (всем, кроме хозяина
/// одиночной игры, который видит машину сервера напрямую).
pub fn place_vehicle(
    commands: &mut Commands,
    terrain: &Terrain,
    interpolate: NetworkTarget,
    kind: VehicleKind,
    spot: Vec2,
    yaw: f32,
) -> Entity {
    let spot = terrain.clamp_to_map(spot);
    // Чуть выше, чем стоит на колёсах: падает на подвеску.
    let lift = kind.spec().ride_height() + 0.2;
    let position = Vec3::new(spot.x, terrain.height(spot.x, spot.y) + lift, spot.y);
    place_vehicle_at(commands, interpolate, kind, position, Quat::from_rotation_y(yaw))
}

/// Поставить машину вида `kind` ровно сюда (центр кузова) и так повёрнутой.
/// Например, там, где её оставили в прошлый раз.
pub fn place_vehicle_at(
    commands: &mut Commands,
    interpolate: NetworkTarget,
    kind: VehicleKind,
    position: Vec3,
    rotation: Quat,
) -> Entity {
    let entity = commands
        .spawn((
            Name::new("Vehicle"),
            Vehicle::new(kind),
            VehicleState::parked(position, rotation),
            Replicate::to_clients(NetworkTarget::All),
            InterpolationTarget::to_clients(interpolate),
        ))
        .id();
    info!("Машина {entity:?} ({}) стоит в {position}", kind.spec().name);
    entity
}
