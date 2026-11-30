//! Меню разработчика на сервере: выполняет просьбы [`DevRequest`].
//!
//! Слушает только хозяина игры (своя игра, в том числе с друзьями через
//! Steam). Выделенный сервер, запущенный с `--dev` ([`DevMode`]), слушает
//! всех. Остальным отказывает (в лог).

use bevy::prelude::*;
use lightyear::connection::host::HostClient;
use lightyear::prelude::server::ClientOf;
use lightyear::prelude::*;
use shared::dev::{DevMode, DevRequest};
use shared::inventory::{Bags, Inventory, ItemCatalog};
use shared::seat::Seated;
use shared::terrain::Terrain;
use shared::vehicle::{self, Vehicle, VehicleState};
use shared::zombie;
use shared::{Facing, Player, SimPosition};

use crate::{NextZombieId, place_vehicle, place_zombies};

/// Как далеко перед игроком ставить зомби и машину, м.
const ZOMBIES_AHEAD: f32 = 6.0;
const VEHICLE_AHEAD: f32 = 7.0;
/// Как далеко от другой машины должна стоять новая, м.
const VEHICLE_GAP: f32 = 6.0;

pub struct DevPlugin;

impl Plugin for DevPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, handle_requests.before(crate::inventory::SendInventory));
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_requests(
    mut receivers: Query<(Entity, &mut MessageReceiver<DevRequest>, Has<HostClient>), With<ClientOf>>,
    mut players: Query<
        (&SimPosition, &Facing, Option<&Seated>, &ControlledBy, &mut Inventory),
        With<Player>,
    >,
    vehicles: Query<&VehicleState, With<Vehicle>>,
    hosts: Query<&RemoteId, (With<ClientOf>, With<HostClient>)>,
    catalog: Res<ItemCatalog>,
    terrain: Option<Res<Terrain>>,
    dev_mode: Option<Res<DevMode>>,
    mut next_id: ResMut<NextZombieId>,
    mut seed: Local<u64>,
    mut commands: Commands,
) {
    for (client, mut receiver, is_host) in &mut receivers {
        let requests: Vec<DevRequest> = receiver.receive().collect();
        if requests.is_empty() {
            continue;
        }
        if !is_host && dev_mode.is_none() {
            warn!("Меню разработчика: отказ {client:?}, это не хозяин игры (выделенный сервер без --dev)");
            continue;
        }
        let Some((position, facing, seated, _, mut inv)) =
            players.iter_mut().find(|(_, _, _, owner, _)| owner.owner == client)
        else {
            continue;
        };
        let at = vehicle::occupant_place(position, seated, &vehicles).xz();
        let ahead = facing.0.normalize_or(Vec2::Y);
        for request in requests {
            match request {
                DevRequest::GiveItem { item, count } => {
                    let Some(def) = catalog.get(item) else { continue };
                    let left = give(&mut inv, &catalog, item, count);
                    info!("Меню разработчика: {} ×{} (не влезло {left})", def.name, count);
                }
                DevRequest::SpawnZombies { variant, count } => {
                    let Some(terrain) = terrain.as_deref() else { continue };
                    *seed += 1;
                    let count = count as usize;
                    let center = at + ahead * (ZOMBIES_AHEAD + zombie::crowd_radius(count as u32));
                    // Один зомби встаёт ровно перед игроком.
                    let radius = if count == 1 { 0.0 } else { zombie::crowd_radius(count as u32) };
                    place_zombies(
                        &mut commands,
                        &mut zombie::Rng(*seed ^ 0xDE7),
                        &mut next_id,
                        Some(terrain),
                        center,
                        radius,
                        count,
                        variant,
                    );
                    info!("Меню разработчика: зомби ×{count}, модель {variant:?}");
                }
                DevRequest::SpawnVehicle => {
                    let Some(terrain) = terrain.as_deref() else { continue };
                    // Как у первой машины: хозяин одиночной игры видит машину
                    // сервера напрямую, остальным она интерполируется.
                    let interpolate = match hosts.iter().next() {
                        Some(host) => NetworkTarget::AllExceptSingle(host.0),
                        None => NetworkTarget::All,
                    };
                    // Перёд машины туда же, куда смотрит игрок.
                    let yaw = (-ahead.x).atan2(-ahead.y);
                    // Не в другую машину: если место занято, ставим дальше.
                    let spot = (0..8)
                        .map(|i| at + ahead * (VEHICLE_AHEAD + i as f32 * VEHICLE_GAP))
                        .find(|p| vehicles.iter().all(|v| v.position.xz().distance(*p) > VEHICLE_GAP))
                        .unwrap_or(at + ahead * VEHICLE_AHEAD);
                    place_vehicle(&mut commands, terrain, interpolate, spot, yaw);
                }
            }
        }
    }
}

/// Положить вещь в инвентарь. Возвращает, сколько не влезло.
fn give(inv: &mut Inventory, catalog: &ItemCatalog, item: shared::inventory::ItemId, count: u16) -> u16 {
    let mut bags = Bags::new(inv, None);
    bags.add(catalog, item, count).unwrap_or(count)
}
