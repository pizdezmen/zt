//! Игроки: подключился = получил персонажа там, где ушёл в прошлый раз.

use bevy::prelude::*;
use lightyear::connection::client::Connected;
use lightyear::connection::host::HostClient;
use lightyear::prelude::server::*;
use lightyear::prelude::*;
use shared::needs::Stamina;
use shared::terrain::{Plan, Terrain};
use shared::vehicle::HandledUse;
use shared::{Facing, Player, SimPosition};

pub fn plugin(app: &mut App) {
    app.add_observer(on_connected);
}

/// Персонаж игрока этого подключения. Висит на сущности подключения
/// (`ClientOf`), чтобы по просьбе клиента сразу найти его персонажа, а не
/// перебирать всех игроков.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlayerEntity(pub Entity);

/// Персонаж игрока на сервере. Собирается только здесь. `state`: с чем
/// игрок пришёл (инвентарь, здоровье, сытость, травмы; см.
/// [`crate::saves::PlayerSave::state`]). Сеть (кому слать, кто управляет)
/// добавляет [`on_connected`].
pub fn player_body(position: Vec3, facing: Facing, state: impl Bundle) -> impl Bundle {
    (
        Name::new("Player"),
        Player,
        SimPosition(position),
        facing,
        HandledUse::default(),
        Stamina::default(),
        state,
    )
}

/// Клиент подключился: создаём ему персонажа (рельеф и зомби ему шлют
/// `terrain_upload` и `zombie_net`).
/// Свой персонаж у клиента предсказывается, чужие интерполируются.
/// Когда клиент отключается, его персонаж удаляется.
fn on_connected(
    trigger: On<Add<Connected>>,
    clients: Query<(&RemoteId, Has<HostClient>), With<ClientOf>>,
    players: Query<(), With<Player>>,
    terrain: Option<Res<Terrain>>,
    plan: Option<Res<Plan>>,
    saves: Option<Res<crate::saves::SaveDir>>,
    mut commands: Commands,
) {
    let Ok((client_id, is_host)) = clients.get(trigger.entity) else {
        return;
    };
    let client_id = client_id.0;
    let save_key = crate::saves::SaveKey::of(client_id, is_host);
    let saved = crate::saves::starting_player(saves.as_deref(), &save_key);
    let (position, facing) = match saved.place {
        // Был здесь раньше: туда же, где ушёл (не ниже земли и не за краем).
        Some(place) => {
            let mut p = place.position;
            if let Some(t) = terrain.as_ref() {
                let xz = t.clamp_to_map(p.xz());
                p = Vec3::new(xz.x, p.y.max(t.height(xz.x, xz.y)), xz.y);
            }
            (p, Facing(place.facing.normalize_or(Facing::default().0)))
        }
        None => {
            // Ставим рядом друг с другом, а не в одну точку.
            let index = players.iter().count() as f32;
            let spawn = plan.as_ref().map_or((0.0, 0.0), |p| p.spawn);
            let (x, z) = (spawn.0 + index * 1.5, spawn.1);
            // Ставим на землю.
            let y = terrain.as_ref().map_or(0.0, |t| t.height(x, z));
            (Vec3::new(x, y, z), Facing::default())
        }
    };
    // Интерполировать персонажа у всех, кроме его хозяина и кроме хозяина
    // своей игры: тот живёт в одном процессе с сервером, и lightyear пометил
    // бы персонажа `Interpolated` прямо на сервере. Тогда сервер перестал бы
    // его считать (друг по Steam стоял на месте, хотя машина ездила).
    let mut skip = vec![client_id];
    skip.extend(clients.iter().filter(|(_, host)| *host).map(|(id, _)| id.0));
    let interpolate = NetworkTarget::AllExcept(skip.into_iter().collect());
    let entity = commands
        .spawn((
            player_body(position, facing, saved.state()),
            save_key,
            Replicate::to_clients(NetworkTarget::All),
            PredictionTarget::to_clients(NetworkTarget::Single(client_id)),
            InterpolationTarget::to_clients(interpolate),
            ControlledBy {
                owner: trigger.entity,
                lifetime: default(),
            },
        ))
        .id();
    commands.entity(trigger.entity).insert(PlayerEntity(entity));
    info!("Игрок {client_id:?} подключился, персонаж {entity:?}");
}
